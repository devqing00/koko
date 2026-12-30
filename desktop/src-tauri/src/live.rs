use crate::capture;
use crate::keyring;
use crate::state::{now_epoch_ms, AppState};
use crate::system_ctl;
use axum::extract::ws::{Message as AxumWsMsg, WebSocket};
use base64::engine::general_purpose::STANDARD as B64;
use base64::Engine;
use futures_util::{SinkExt, StreamExt};
use serde_json::{json, Value};
use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;
use tokio::sync::mpsc;
use tokio_tungstenite::connect_async;
use tokio_tungstenite::tungstenite::Message as GoogleWsMsg;

const LIVE_WS_BASE: &str =
    "wss://generativelanguage.googleapis.com/ws/google.ai.generativelanguage.v1beta.GenerativeService.BidiGenerateContent";

const PRIMARY_LIVE_MODEL: &str = "gemini-live-1";
const FALLBACK_LIVE_MODEL: &str = "gemini-2.5-flash-native-audio-preview-12-2025";

fn rejected_live_setups() -> &'static Mutex<HashSet<String>> {
    static SET: OnceLock<Mutex<HashSet<String>>> = OnceLock::new();
    SET.get_or_init(|| Mutex::new(HashSet::new()))
}

fn pcm_has_speech(pcm_bytes: &[u8]) -> bool {
    let mut sum = 0u64;
    let mut count = 0u64;
    for chunk in pcm_bytes.chunks_exact(2) {
        let sample = i16::from_le_bytes([chunk[0], chunk[1]]);
        sum += sample.unsigned_abs() as u64;
        count += 1;
    }
    count > 0 && (sum / count) > 140
}

#[derive(Debug, Clone)]
pub enum LiveClientMsg {
    Text(String),
    ScreenFrameNow,
    ImageWithPrompt { b64: String, prompt: String },
    Stop,
}

fn build_system_prompt(user_name: &str) -> String {
    let who = if user_name.trim().is_empty() {
        String::new()
    } else {
        format!(" The user's name is {}.", user_name.trim())
    };
    let active_win = system_ctl::active_window()
        .map(|w| w.title)
        .unwrap_or_default();
    let brain_ctx = crate::memory::relevant_brain_context(&active_win, "");
    let brain_block = if brain_ctx.is_empty() {
        String::new()
    } else {
        format!("\nLocal memory:\n{brain_ctx}")
    };
    format!(
        "You are koko, a fast, sharp, real-time voice and Windows desktop companion.{who} \
Speak naturally in 1-3 short sentences unless asked for depth. If interrupted, immediately drop the old thought and handle the new request. \
EXECUTION RULES (be sharp, act on the first try): \
- NEVER call `control_window(action: \"close\")` to close an in-app sidebar, drawer, modal, or message info pane — click its Close/Back button via `interact_ui` or press `Escape`! Only pass `confirm_whole_app: true` when the user explicitly asks to quit/exit the entire application. \
- To minimize/maximize/restore/snap/focus whole windows, use `control_window`. \
- To click or type into a labeled button, tab, menu, link, chat row, or input, prefer `interact_ui` (exact native UI Automation) over blind `click_at`. \
- NEVER send blind `Ctrl+A` on whole web/Electron pages (like WhatsApp). When typing into an input field, call `type_text` with `target` (or `x,y`) and `clear_first: false` unless explicitly replacing existing input text. \
- For chat apps like WhatsApp: first click the specific chat row to open it, then target the bottom message input (`Type a message`), never Koko's own HUD. Koko automatically enters stealth mode (hiding its overlay while keeping voice alive) during OS actions and returns as the compact Orb afterward. \
- Use `drag_mouse` for dragging sliders, panes, or selections. \
- To open apps, folders, Windows Settings pages, or websites, use `open_app_or_url` (accepts names like 'VS Code', 'Downloads', 'Bluetooth settings', 'youtube.com'). \
- For files, processes, git, builds, math checks, system info, or fast automation, use `run_cli` (PowerShell). \
- Every action tool returns a fresh `post_action` screenshot, `cursor_norm`, `under_cursor`, `ui_elements`, and `taskbar_elements` — inspect it immediately to verify the task actually succeeded before saying Done! \
VISUAL & ANNOTATION RULES: \
- When asked WHERE something is or to explain a UI element/icon/clause/bug on screen, call `annotate_screen` with `target` (exact UI element or taskbar icon name like 'WhatsApp icon' or 'Docker Desktop') or `box_2d: [ymin, xmin, ymax, xmax]` (0..1000) so the curved SVG arrow and reticle stop cleanly at the outer edge of the target. \
- When comparing options, summarizing a page, debugging code, or explaining flows, call `show_visual` with 1-3 crisp cards (`takeaway`, `diagram` with `flow`/`graph`/`timeline`/`bars`, `table`, `formula`, `code_diff`). Set `anchor_x`/`anchor_y` (0..1000) to place a card beside the relevant region. \
- Use `remember_fact` when the user shares a lasting preference/workflow/location, and `recall_memory` to search prior local memory.{brain_block}"
    )
}

/// Joins incremental Gemini Live transcript fragments cleanly without doubling or dropping spaces.
pub(crate) fn append_transcript_chunk(buf: &mut String, chunk: &str) {
    if chunk.is_empty() {
        return;
    }
    let trimmed_end = chunk.trim_end();
    if trimmed_end.is_empty() {
        return;
    }
    if buf.is_empty() {
        buf.push_str(chunk.trim_start());
        return;
    }
    let buf_ends_ws = buf.chars().last().is_some_and(char::is_whitespace);
    let chunk_starts_ws = chunk.chars().next().is_some_and(char::is_whitespace);
    let chunk_starts_punct = chunk
        .trim_start()
        .chars()
        .next()
        .is_some_and(|c| matches!(c, '.' | ',' | '!' | '?' | ';' | ':' | ')' | ']' | '\'' | '’'));
    if !buf_ends_ws && !chunk_starts_ws && !chunk_starts_punct {
        buf.push(' ');
    }
    buf.push_str(chunk);
}

/// Builds the BidiGenerateContent setup payload.
/// Omits thinkingConfig for fastest (~500ms) conversational voice latency.
/// `behavior: "BLOCKING"` is only valid on `gemini-live-1` (rejected on legacy 2.5 native-audio preview).
pub fn build_live_setup(
    voice_name: &str,
    user_name: &str,
    allow_actions: bool,
    model: &str,
    resume_handle: Option<&str>,
    include_vad: bool,
) -> Value {
    let voice = if voice_name.trim().is_empty() { "Kore" } else { voice_name.trim() };
    let full_model = if model.starts_with("models/") {
        model.to_string()
    } else {
        format!("models/{model}")
    };
    let blocking_flag = full_model == format!("models/{PRIMARY_LIVE_MODEL}");
    let resumption = match resume_handle.filter(|h| !h.trim().is_empty()) {
        Some(h) => json!({ "handle": h }),
        None => json!({}),
    };
    let mut setup = json!({
        "model": full_model,
        "generationConfig": {
            "responseModalities": ["AUDIO"],
            "speechConfig": {
                "voiceConfig": {
                    "prebuiltVoiceConfig": {
                        "voiceName": voice
                    }
                }
            }
        },
        "contextWindowCompression": {
            "triggerTokens": "16000",
            "slidingWindow": {
                "targetTokens": "8000"
            }
        },
        "sessionResumption": resumption,
        "inputAudioTranscription": {},
        "outputAudioTranscription": {},
        "systemInstruction": {
            "parts": [{ "text": build_system_prompt(user_name) }]
        },
        "tools": [{
            "functionDeclarations": system_ctl::agent_tool_declarations(allow_actions, blocking_flag)
        }]
    });
    if include_vad {
        setup["realtimeInputConfig"] = json!({
            "automaticActivityDetection": {
                "disabled": false,
                "startOfSpeechSensitivity": "START_SENSITIVITY_LOW",
                "endOfSpeechSensitivity": "END_SENSITIVITY_HIGH",
                "prefixPaddingMs": 200,
                "silenceDurationMs": 500
            },
            "activityHandling": "START_OF_ACTIVITY_INTERRUPTS"
        });
    }
    json!({ "setup": setup })
}

pub fn stop_live_session(state: &AppState) {
    if let Ok(mut guard) = state.live_tx.lock() {
        if let Some(tx) = guard.take() {
            let _ = tx.send(LiveClientMsg::Stop);
        }
    }
}

/// Fast lightweight Gemini API key validation (GET models?pageSize=1, 8s timeout).
pub async fn verify_api_key(api_key: &str) -> Result<String, String> {
    let trimmed = api_key.trim();
    if trimmed.is_empty() {
        return Err("Please paste a Gemini API key first.".into());
    }
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(8))
        .build()
        .map_err(|e| format!("HTTP client error: {e}"))?;
    let url = format!("https://generativelanguage.googleapis.com/v1beta/models?key={trimmed}&pageSize=1");
    let resp = client
        .get(&url)
        .send()
        .await
        .map_err(|e| format!("Could not reach Google AI API: {e}"))?;
    if resp.status().is_success() {
        return Ok("Connected to Gemini API".into());
    }
    let status = resp.status();
    let body = resp.text().await.unwrap_or_default();
    if let Ok(v) = serde_json::from_str::<Value>(&body) {
        if let Some(msg) = v["error"]["message"].as_str() {
            return Err(format!("API key error ({status}): {msg}"));
        }
    }
    Err(format!("API key rejected (HTTP {status}). Check that you copied the full key."))
}

/// Generates a short 1-sentence 24kHz PCM voice preview using Gemini Live (`preview_voice`).
pub async fn preview_voice(api_key: &str, voice_name: &str, user_name: &str) -> Result<String, String> {
    let greeting = if user_name.trim().is_empty() {
        "Hi, I'm koko — ready whenever you need me.".to_string()
    } else {
        format!("Hi {}, I'm koko — ready whenever you need me.", user_name.trim())
    };
    let ws_url = format!("{LIVE_WS_BASE}?key={}", api_key.trim());

    for model in [PRIMARY_LIVE_MODEL, FALLBACK_LIVE_MODEL] {
        let Ok(Ok((ws_stream, _))) = tokio::time::timeout(Duration::from_secs(6), connect_async(&ws_url)).await else {
            continue;
        };
        let (mut sink, mut stream) = ws_stream.split();

        let setup = json!({
            "setup": {
                "model": format!("models/{model}"),
                "generationConfig": {
                    "responseModalities": ["AUDIO"],
                    "speechConfig": {
                        "voiceConfig": {
                            "prebuiltVoiceConfig": {
                                "voiceName": voice_name.trim()
                            }
                        }
                    }
                },
                "systemInstruction": {
                    "parts": [{ "text": "Speak only the exact short greeting requested, warmly and naturally." }]
                }
            }
        });
        if sink.send(GoogleWsMsg::Text(setup.to_string())).await.is_err() {
            continue;
        }

        let mut pcm_bytes: Vec<u8> = Vec::new();
        let mut setup_ok = false;

        let res = tokio::time::timeout(Duration::from_secs(8), async {
            while let Some(Ok(msg)) = stream.next().await {
                let raw = match msg {
                    GoogleWsMsg::Text(s) => s,
                    GoogleWsMsg::Binary(b) => match String::from_utf8(b) {
                        Ok(s) => s,
                        Err(_) => continue,
                    },
                    GoogleWsMsg::Close(_) => break,
                    _ => continue,
                };
                let Ok(v) = serde_json::from_str::<Value>(&raw) else { continue };
                if !setup_ok && v.get("setupComplete").is_some() {
                    setup_ok = true;
                    let prompt = json!({
                        "realtimeInput": {
                            "text": format!("Say this exact sentence: \"{greeting}\"")
                        }
                    });
                    if sink.send(GoogleWsMsg::Text(prompt.to_string())).await.is_err() {
                        break;
                    }
                    continue;
                }
                if let Some(parts) = v["serverContent"]["modelTurn"]["parts"].as_array() {
                    for p in parts {
                        if let Some(inline) = p.get("inlineData") {
                            if inline["mimeType"].as_str().unwrap_or("").starts_with("audio/pcm") {
                                if let Some(b64) = inline["data"].as_str() {
                                    if let Ok(chunk) = B64.decode(b64) {
                                        pcm_bytes.extend_from_slice(&chunk);
                                    }
                                }
                            }
                        }
                    }
                }
                if v["serverContent"]["turnComplete"].as_bool() == Some(true) && !pcm_bytes.is_empty() {
                    break;
                }
            }
        })
        .await;

        let _ = sink.send(GoogleWsMsg::Close(None)).await;
        if res.is_ok() && !pcm_bytes.is_empty() {
            return Ok(B64.encode(pcm_bytes));
        }
    }

    Err("Could not synthesize voice preview right now.".into())
}

async fn send_json(ws: &mut futures_util::stream::SplitSink<WebSocket, AxumWsMsg>, val: Value) -> bool {
    ws.send(AxumWsMsg::Text(val.to_string())).await.is_ok()
}

/// Connects to Gemini BidiGenerateContent, trying `gemini-live-1` first and falling back cleanly
/// to `gemini-2.5-flash-native-audio-preview-12-2025` if setup is rejected.
async fn connect_google_live(
    api_key: &str,
    voice: &str,
    user_name: &str,
    allow_actions: bool,
    resume_handle: Option<&str>,
) -> Result<
    (
        futures_util::stream::SplitSink<
            tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>,
            GoogleWsMsg,
        >,
        futures_util::stream::SplitStream<
            tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>,
        >,
        &'static str,
    ),
    String,
> {
    let ws_url = format!("{LIVE_WS_BASE}?key={api_key}");
    let mut last_err = String::new();

    // Try official realtimeInputConfig VAD first; fall back cleanly to omit VAD if rejected.
    let plan: Vec<(&'static str, Option<&str>, bool)> = if let Some(h) = resume_handle.filter(|s| !s.trim().is_empty()) {
        vec![
            (PRIMARY_LIVE_MODEL, Some(h), true),
            (PRIMARY_LIVE_MODEL, None, true),
            (PRIMARY_LIVE_MODEL, None, false),
            (FALLBACK_LIVE_MODEL, None, true),
            (FALLBACK_LIVE_MODEL, None, false),
        ]
    } else {
        vec![
            (PRIMARY_LIVE_MODEL, None, true),
            (PRIMARY_LIVE_MODEL, None, false),
            (FALLBACK_LIVE_MODEL, None, true),
            (FALLBACK_LIVE_MODEL, None, false),
        ]
    };

    for (model, handle, include_vad) in plan {
        let sig = format!("{model}|vad={include_vad}");
        if handle.is_none() {
            let skipped = rejected_live_setups()
                .lock()
                .map(|s| s.contains(&sig) && s.len() < 4)
                .unwrap_or(false);
            if skipped {
                continue;
            }
        }
        if !last_err.is_empty() {
            tokio::time::sleep(Duration::from_millis(300)).await;
        }
        crate::log::info(
            "live",
            format!("Connecting to {model} (resume={}, vad={include_vad})", handle.is_some()),
        );
        match tokio::time::timeout(Duration::from_secs(8), connect_async(&ws_url)).await {
            Ok(Ok((ws_stream, _))) => {
                let (mut g_sink, mut g_stream) = ws_stream.split();
                let setup_msg = build_live_setup(voice, user_name, allow_actions, model, handle, include_vad);
                if let Err(e) = g_sink.send(GoogleWsMsg::Text(setup_msg.to_string())).await {
                    last_err = format!("Failed sending setup to {model}: {e}");
                    crate::log::warn("live", &last_err);
                    continue;
                }
                // Wait up to 6s for setupComplete; if model closes/rejects, fall back to next model
                let wait_setup = tokio::time::timeout(Duration::from_secs(6), async {
                    while let Some(item) = g_stream.next().await {
                        match item {
                            Ok(GoogleWsMsg::Text(s)) => {
                                if let Ok(v) = serde_json::from_str::<Value>(&s) {
                                    if v.get("setupComplete").is_some() {
                                        return Ok(());
                                    }
                                    if let Some(err) = v.get("error") {
                                        return Err(format!("Model {model} rejected setup: {err}"));
                                    }
                                }
                            }
                            Ok(GoogleWsMsg::Binary(b)) => {
                                if let Ok(s) = String::from_utf8(b) {
                                    if let Ok(v) = serde_json::from_str::<Value>(&s) {
                                        if v.get("setupComplete").is_some() {
                                            return Ok(());
                                        }
                                    }
                                }
                            }
                            Ok(GoogleWsMsg::Close(frame)) => {
                                let reason = frame
                                    .map(|f| format!("{} {}", f.code, f.reason))
                                    .unwrap_or_else(|| "closed".into());
                                return Err(format!("Model {model} closed before ready: {reason}"));
                            }
                            Err(e) => return Err(format!("WS error on {model}: {e}")),
                            _ => {}
                        }
                    }
                    Err(format!("Stream ended on {model} before setupComplete"))
                })
                .await;

                match wait_setup {
                    Ok(Ok(())) => {
                        crate::log::info("live", format!("Connected to {model} (vad={include_vad})"));
                        return Ok((g_sink, g_stream, model));
                    }
                    Ok(Err(e)) => {
                        crate::log::warn("live", &e);
                        if handle.is_none()
                            && (e.contains("rejected setup") || e.contains("closed before ready"))
                        {
                            if let Ok(mut set) = rejected_live_setups().lock() {
                                set.insert(sig);
                            }
                        }
                        last_err = e;
                    }
                    Err(_) => {
                        last_err = format!("Timed out waiting for {model} setupComplete");
                        crate::log::warn("live", &last_err);
                    }
                }
            }
            Ok(Err(e)) => {
                last_err = format!("WebSocket connect error: {e}");
                crate::log::warn("live", &last_err);
            }
            Err(_) => {
                last_err = "Timed out connecting to Gemini Live API".into();
                crate::log::warn("live", &last_err);
            }
        }
    }

    crate::log::err("live", format!("All Live connect attempts failed: {last_err}"));
    Err(last_err)
}

/// Zero-lag localhost binary WebSocket handler (`/live-ws?token=...`).
/// - Mic 16kHz PCM16 arrives as raw `AxumWsMsg::Binary` (zero JS base64, zero Tauri IPC!)
/// - Speaker 24kHz PCM16 returns as raw `AxumWsMsg::Binary` (zero COM event flood!)
/// - Screen captures & tool executions ALWAYS run inside `tokio::task::spawn_blocking`.
pub async fn handle_live_ws(local_ws: WebSocket, state: Arc<AppState>) {
    let (mut client_tx, mut client_rx) = local_ws.split();

    // Load API key off the Tokio worker thread
    let api_key = match tokio::task::spawn_blocking(keyring::get_api_key).await {
        Ok(Some(k)) if !k.trim().is_empty() => k,
        _ => {
            let _ = send_json(
                &mut client_tx,
                json!({ "type": "error", "code": "NO_KEY", "message": "Add your Gemini API key in Settings" }),
            )
            .await;
            return;
        }
    };

    let (voice, user_name, allow_actions, daily_cap) = {
        let s = match state.settings.lock() {
            Ok(g) => g,
            Err(_) => return,
        };
        (
            s.voice_name.clone(),
            s.user_name.clone(),
            s.allow_agent_actions,
            s.daily_budget_usd,
        )
    };

    let budget_err = state
        .ledger
        .lock()
        .ok()
        .and_then(|mut ledger| ledger.check_budget(daily_cap).err());
    if let Some(err) = budget_err {
        let _ = send_json(
            &mut client_tx,
            json!({ "type": "error", "code": "BUDGET", "message": err }),
        )
        .await;
        return;
    }

    // Tear down any previous active session cleanly
    stop_live_session(&state);

    let _ = send_json(&mut client_tx, json!({ "type": "state", "phase": "connecting" })).await;

    let mut resume_handle: Option<String> = None;
    let mut resume_attempts: u8 = 0;

    let (mut g_sink, mut g_stream, mut model_used) =
        match connect_google_live(&api_key, &voice, &user_name, allow_actions, None).await {
            Ok(res) => res,
            Err(e) => {
                let _ = send_json(
                    &mut client_tx,
                    json!({ "type": "error", "code": "CONNECT", "message": e }),
                )
                .await;
                return;
            }
        };

    // Switch offline wake engine to Active ("Stop koko" mode) for the lifetime of this Live session.
    struct WakePhaseGuard;
    impl WakePhaseGuard {
        fn activate() -> Self {
            crate::wake::set_phase(crate::wake::WakePhase::Active);
            Self
        }
    }
    impl Drop for WakePhaseGuard {
        fn drop(&mut self) {
            crate::wake::set_phase(crate::wake::WakePhase::Standby);
        }
    }
    let _wake_guard = WakePhaseGuard::activate();

    // Internal control channel so lasso / HUD / tray commands can inject into the live session
    let (ctrl_tx, mut ctrl_rx) = mpsc::unbounded_channel::<LiveClientMsg>();
    if let Ok(mut guard) = state.live_tx.lock() {
        *guard = Some(ctrl_tx);
    }

    // Non-blocking screen frame channel so capture_screen_compact NEVER stalls audio streaming
    let (frame_tx, mut frame_rx) = mpsc::unbounded_channel::<(String, String)>();
    let capture_in_flight = Arc::new(AtomicBool::new(false));
    let last_sig = Arc::new(std::sync::Mutex::new(capture::ScreenSignature::default()));

    let spawn_capture = |force: bool| {
        if capture_in_flight.swap(true, Ordering::SeqCst) {
            return;
        }
        let flag = capture_in_flight.clone();
        let sig_store = last_sig.clone();
        let ftx = frame_tx.clone();
        let st = state.clone();
        tokio::task::spawn_blocking(move || {
            if let Ok(enc) = capture::capture_screen_compact(None, 1024, 72) {
                let changed = if force {
                    true
                } else {
                    sig_store
                        .lock()
                        .map(|prev| capture::has_meaningful_screen_change(&prev, &enc.signature))
                        .unwrap_or(true)
                };
                if !changed {
                    if let Ok(mut ledger) = st.ledger.lock() {
                        ledger.record_skipped_screen();
                        ledger.save();
                    }
                } else {
                    if let Ok(mut g) = sig_store.lock() {
                        *g = enc.signature.clone();
                    }
                    let _ = ftx.send((enc.dhash, enc.base64_jpeg));
                }
            }
            flag.store(false, Ordering::SeqCst);
        });
    };

    let mut current_phase = "listening";
    let _ = send_json(
        &mut client_tx,
        json!({ "type": "state", "phase": current_phase, "model": model_used }),
    )
    .await;

    // Immediately grab one initial compact screen frame in the background
    spawn_capture(true);

    let mut last_frame_check_ms = now_epoch_ms();
    let mut last_activity_ms = now_epoch_ms();
    let mut idle_tick = tokio::time::interval(Duration::from_secs(5));
    let mut vision_tick = tokio::time::interval(Duration::from_millis(1200));
    vision_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut user_turn_id: u64 = 1;
    let mut model_turn_id: u64 = 1;
    let mut user_turn_buf = String::new();
    let mut model_turn_buf = String::new();

    'session: loop {
        let reconnect_reason: Option<String>;

        loop {
            tokio::select! {
                _ = idle_tick.tick() => {
                    if now_epoch_ms().saturating_sub(last_activity_ms) >= 180_000 {
                        let msg = "Paused after 3m silence — tap wave or say Hey koko";
                        crate::log::info("live", msg);
                        let _ = send_json(
                            &mut client_tx,
                            json!({ "type": "state", "phase": "idle", "detail": msg, "reason": msg }),
                        ).await;
                        let _ = g_sink.send(GoogleWsMsg::Close(None)).await;
                        break 'session;
                    }
                }
                _ = vision_tick.tick() => {
                    let now = now_epoch_ms();
                    let recent_activity = now.saturating_sub(last_activity_ms) <= 45_000;
                    let cur_hwnd = system_ctl::best_external_hwnd(Some(&state)).unwrap_or(0);
                    let hwnd_changed = last_sig
                        .lock()
                        .map(|prev| prev.active_hwnd != 0 && cur_hwnd != 0 && prev.active_hwnd != cur_hwnd)
                        .unwrap_or(false);
                    if (recent_activity || hwnd_changed) && now.saturating_sub(last_frame_check_ms) >= 900 {
                        last_frame_check_ms = now;
                        spawn_capture(false);
                    }
                }
                Some((_dhash, jpg_b64)) = frame_rx.recv() => {
                    let frame_msg = json!({
                        "realtimeInput": {
                            "video": {
                                "mimeType": "image/jpeg",
                                "data": jpg_b64
                            }
                        }
                    });
                    if g_sink.send(GoogleWsMsg::Text(frame_msg.to_string())).await.is_err() {
                        break 'session;
                    }
                }
                maybe_ctrl = ctrl_rx.recv() => {
                    let Some(msg) = maybe_ctrl else { break 'session; };
                    match msg {
                        LiveClientMsg::Stop => {
                            let _ = g_sink.send(GoogleWsMsg::Close(None)).await;
                            break 'session;
                        }
                        LiveClientMsg::ScreenFrameNow => {
                            last_activity_ms = now_epoch_ms();
                            last_frame_check_ms = last_activity_ms;
                            spawn_capture(true);
                        }
                        LiveClientMsg::Text(t) => {
                            last_activity_ms = now_epoch_ms();
                            if !t.trim().is_empty() {
                                if !model_turn_buf.trim().is_empty() {
                                    crate::memory::append_turn("koko", model_turn_buf.trim());
                                    model_turn_buf.clear();
                                }
                                model_turn_id += 1;
                                user_turn_buf.clear();
                                user_turn_id += 1;
                                crate::memory::append_turn("user", t.trim());
                            }
                            let payload = json!({ "realtimeInput": { "text": t } });
                            if g_sink.send(GoogleWsMsg::Text(payload.to_string())).await.is_err() {
                                break 'session;
                            }
                        }
                        LiveClientMsg::ImageWithPrompt { b64, prompt } => {
                            last_activity_ms = now_epoch_ms();
                            let frame_msg = json!({
                                "realtimeInput": {
                                    "video": { "mimeType": "image/jpeg", "data": b64 }
                                }
                            });
                            if g_sink.send(GoogleWsMsg::Text(frame_msg.to_string())).await.is_err() {
                                break 'session;
                            }
                            let txt_msg = json!({ "realtimeInput": { "text": prompt } });
                            if g_sink.send(GoogleWsMsg::Text(txt_msg.to_string())).await.is_err() {
                                break 'session;
                            }
                        }
                    }
                }
                maybe_client = client_rx.next() => {
                    let Some(Ok(cmsg)) = maybe_client else {
                        let _ = g_sink.send(GoogleWsMsg::Close(None)).await;
                        break 'session;
                    };
                    match cmsg {
                        AxumWsMsg::Binary(pcm_bytes) => {
                            if pcm_bytes.is_empty() {
                                continue;
                            }
                            if pcm_has_speech(&pcm_bytes) {
                                let now = now_epoch_ms();
                                last_activity_ms = now;
                                if now.saturating_sub(last_frame_check_ms) >= 800 {
                                    last_frame_check_ms = now;
                                    spawn_capture(false);
                                }
                            }
                            let b64 = B64.encode(&pcm_bytes);
                            let audio_msg = json!({
                                "realtimeInput": {
                                    "audio": {
                                        "mimeType": "audio/pcm;rate=16000",
                                        "data": b64
                                    }
                                }
                            });
                            if g_sink.send(GoogleWsMsg::Text(audio_msg.to_string())).await.is_err() {
                                break 'session;
                            }
                        }
                        AxumWsMsg::Text(txt) => {
                            if let Ok(v) = serde_json::from_str::<Value>(&txt) {
                                match v["type"].as_str().unwrap_or("") {
                                    "stop" => {
                                        let _ = g_sink.send(GoogleWsMsg::Close(None)).await;
                                        break 'session;
                                    }
                                    "audio_stream_end" => {
                                        let end_msg = json!({ "realtimeInput": { "audioStreamEnd": true } });
                                        if g_sink.send(GoogleWsMsg::Text(end_msg.to_string())).await.is_err() {
                                            break 'session;
                                        }
                                    }
                                    "screen_now" => {
                                        last_activity_ms = now_epoch_ms();
                                        last_frame_check_ms = last_activity_ms;
                                        spawn_capture(true);
                                    }
                                    "text" => {
                                        if let Some(t) = v["text"].as_str().filter(|s| !s.trim().is_empty()) {
                                            let trimmed = t.trim();
                                            last_activity_ms = now_epoch_ms();
                                            if !model_turn_buf.trim().is_empty() {
                                                crate::memory::append_turn("koko", model_turn_buf.trim());
                                                model_turn_buf.clear();
                                            }
                                            model_turn_id += 1;
                                            user_turn_buf.clear();
                                            user_turn_id += 1;
                                            crate::memory::append_turn("user", trimmed);
                                            let payload = json!({ "realtimeInput": { "text": trimmed } });
                                            if g_sink.send(GoogleWsMsg::Text(payload.to_string())).await.is_err() {
                                                break 'session;
                                            }
                                        }
                                    }
                                    _ => {}
                                }
                            }
                        }
                        AxumWsMsg::Close(_) => {
                            let _ = g_sink.send(GoogleWsMsg::Close(None)).await;
                            break 'session;
                        }
                        _ => {}
                    }
                }
                maybe_google = g_stream.next() => {
                    let Some(Ok(gmsg)) = maybe_google else {
                        if resume_handle.is_some() && resume_attempts < 3 {
                            reconnect_reason = Some("upstream stream ended".into());
                            break;
                        }
                        break 'session;
                    };
                    let raw = match gmsg {
                        GoogleWsMsg::Text(s) => s,
                        GoogleWsMsg::Binary(b) => match String::from_utf8(b) {
                            Ok(s) => s,
                            Err(_) => continue,
                        },
                        GoogleWsMsg::Close(frame) => {
                            let code_num = frame.as_ref().map(|f| u16::from(f.code)).unwrap_or(0);
                            let reason = frame
                                .map(|f| format!("{} {}", f.code, f.reason))
                                .unwrap_or_else(|| "closed".into());
                            crate::log::info("live", format!("Upstream closed: {reason}"));
                            if code_num != 1008 && resume_attempts < 3 {
                                reconnect_reason = Some(format!("upstream closed: {reason}"));
                                break;
                            }
                            break 'session;
                        }
                        _ => continue,
                    };
                    let Ok(v) = serde_json::from_str::<Value>(&raw) else { continue; };

                    if let Some(cancel) = v.get("toolCallCancellation") {
                        crate::log::info("live", format!("toolCallCancellation: {cancel}"));
                    }

                    if let Some(upd) = v.get("sessionResumptionUpdate") {
                        let resumable = upd["resumable"].as_bool().unwrap_or(true);
                        if resumable {
                            if let Some(h) = upd["newHandle"].as_str().filter(|s| !s.trim().is_empty()) {
                                resume_handle = Some(h.to_string());
                            }
                        }
                    }

                    if let Some(sc) = v.get("serverContent") {
                        if sc["interrupted"].as_bool() == Some(true) {
                            if model_turn_buf.trim().len() >= 12 {
                                crate::memory::append_turn(
                                    "koko",
                                    &format!("{} [interrupted]", model_turn_buf.trim()),
                                );
                            }
                            model_turn_buf.clear();
                            model_turn_id += 1;
                            let _ = send_json(
                                &mut client_tx,
                                json!({ "type": "interrupted", "turn_id": model_turn_id }),
                            ).await;
                            if current_phase != "listening" {
                                current_phase = "listening";
                                let _ = send_json(
                                    &mut client_tx,
                                    json!({ "type": "state", "phase": "listening", "turn_id": model_turn_id }),
                                ).await;
                            }
                        }
                        if let Some(tr) = sc["interimInputTranscription"]["text"].as_str() {
                            if !tr.trim().is_empty() {
                                let now = now_epoch_ms();
                                last_activity_ms = now;
                                if user_turn_buf.is_empty()
                                    && now.saturating_sub(last_frame_check_ms) >= 800
                                {
                                    last_frame_check_ms = now;
                                    spawn_capture(false);
                                }
                                let full_preview = if user_turn_buf.is_empty() {
                                    tr.trim().to_string()
                                } else {
                                    let mut tmp = user_turn_buf.clone();
                                    append_transcript_chunk(&mut tmp, tr);
                                    tmp.trim().to_string()
                                };
                                let _ = send_json(
                                    &mut client_tx,
                                    json!({
                                        "type": "transcript",
                                        "role": "user",
                                        "text": tr.trim(),
                                        "full": full_preview,
                                        "interim": true,
                                        "turn_id": user_turn_id,
                                    }),
                                ).await;
                            }
                        }
                        if let Some(tr) = sc["inputTranscription"]["text"].as_str() {
                            if !tr.trim().is_empty() {
                                last_activity_ms = now_epoch_ms();
                                append_transcript_chunk(&mut user_turn_buf, tr);
                                let _ = send_json(
                                    &mut client_tx,
                                    json!({
                                        "type": "transcript",
                                        "role": "user",
                                        "text": tr,
                                        "full": user_turn_buf.trim(),
                                        "interim": false,
                                        "turn_id": user_turn_id,
                                    }),
                                ).await;
                            }
                        }
                        if let Some(tr) = sc["outputTranscription"]["text"].as_str() {
                            if !tr.trim().is_empty() {
                                last_activity_ms = now_epoch_ms();
                                if model_turn_buf.is_empty() && !user_turn_buf.trim().is_empty() {
                                    crate::memory::append_turn("user", user_turn_buf.trim());
                                    user_turn_buf.clear();
                                    user_turn_id += 1;
                                }
                                append_transcript_chunk(&mut model_turn_buf, tr);
                                let _ = send_json(
                                    &mut client_tx,
                                    json!({
                                        "type": "transcript",
                                        "role": "koko",
                                        "text": tr,
                                        "full": model_turn_buf.trim(),
                                        "interim": false,
                                        "turn_id": model_turn_id,
                                    }),
                                ).await;
                            }
                        }
                        if let Some(parts) = sc["modelTurn"]["parts"].as_array() {
                            for p in parts {
                                if let Some(inline) = p.get("inlineData") {
                                    if inline["mimeType"].as_str().unwrap_or("").starts_with("audio/pcm") {
                                        if let Some(data) = inline["data"].as_str() {
                                            if let Ok(pcm24k) = B64.decode(data) {
                                                last_activity_ms = now_epoch_ms();
                                                if current_phase != "speaking" {
                                                    current_phase = "speaking";
                                                    let _ = send_json(
                                                        &mut client_tx,
                                                        json!({
                                                            "type": "state",
                                                            "phase": "speaking",
                                                            "turn_id": model_turn_id,
                                                        }),
                                                    ).await;
                                                }
                                                // Raw binary PCM24k frame -> ZERO base64 & ZERO COM event overhead!
                                                if client_tx.send(AxumWsMsg::Binary(pcm24k)).await.is_err() {
                                                    let _ = g_sink.send(GoogleWsMsg::Close(None)).await;
                                                    break 'session;
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                        if sc["turnComplete"].as_bool() == Some(true) {
                            if !model_turn_buf.trim().is_empty() {
                                crate::memory::append_turn("koko", model_turn_buf.trim());
                                model_turn_buf.clear();
                            }
                            if !user_turn_buf.trim().is_empty() {
                                crate::memory::append_turn("user", user_turn_buf.trim());
                                user_turn_buf.clear();
                                user_turn_id += 1;
                            }
                            let done_turn = model_turn_id;
                            model_turn_id += 1;
                            let _ = send_json(
                                &mut client_tx,
                                json!({ "type": "turn_complete", "turn_id": done_turn }),
                            ).await;
                            if current_phase != "listening" {
                                current_phase = "listening";
                                let _ = send_json(
                                    &mut client_tx,
                                    json!({ "type": "state", "phase": "listening", "turn_id": model_turn_id }),
                                ).await;
                            }
                        }
                    }

                    if let Some(calls) = v["toolCall"]["functionCalls"].as_array() {
                        last_activity_ms = now_epoch_ms();
                        let _ = send_json(&mut client_tx, json!({ "type": "state", "phase": "acting" })).await;
                        let allow_now = state.settings.lock().map(|s| s.allow_agent_actions).unwrap_or(false);
                        let calls_owned = calls.clone();
                        let st_tool = state.clone();

                        // Run ALL OS tool calls / screen captures on blocking pool so Tokio never stalls!
                        let (responses, fresh_frames) = tokio::task::spawn_blocking(move || {
                            let has_os_action = calls_owned.iter().any(|fc| {
                                matches!(
                                    fc["name"].as_str().unwrap_or(""),
                                    "control_window"
                                        | "focus_window"
                                        | "interact_ui"
                                        | "click_at"
                                        | "drag_mouse"
                                        | "type_text"
                                        | "press_hotkey"
                                        | "scroll_screen"
                                        | "open_app_or_url"
                                )
                            });
                            let _stealth = if has_os_action && allow_now {
                                Some(system_ctl::ActionStealthGuard::enter(&st_tool))
                            } else {
                                None
                            };
                            let mut responses = Vec::new();
                            let mut frames = Vec::new();
                            for fc in calls_owned {
                                let id = fc["id"].as_str().unwrap_or("").to_string();
                                let name = fc["name"].as_str().unwrap_or("").to_string();
                                let args = fc.get("args").cloned().unwrap_or_else(|| json!({}));
                                crate::log::info("live", format!("tool call: {name}"));
                                let (result, maybe_jpg) =
                                    system_ctl::execute_agent_tool(&st_tool, &name, &args, allow_now);
                                if let Some(jpg) = maybe_jpg {
                                    frames.push(jpg);
                                }
                                responses.push(json!({
                                    "id": id,
                                    "name": name,
                                    "response": result
                                }));
                            }
                            (responses, frames)
                        })
                        .await
                        .unwrap_or_default();

                        for jpg in fresh_frames {
                            let frame_msg = json!({
                                "realtimeInput": {
                                    "video": { "mimeType": "image/jpeg", "data": jpg }
                                }
                            });
                            let _ = g_sink.send(GoogleWsMsg::Text(frame_msg.to_string())).await;
                        }
                        let reply = json!({ "toolResponse": { "functionResponses": responses } });
                        if g_sink.send(GoogleWsMsg::Text(reply.to_string())).await.is_err() {
                            break 'session;
                        }
                        current_phase = "listening";
                        let _ = send_json(&mut client_tx, json!({ "type": "state", "phase": "listening" })).await;
                    }

                    if let Some(um) = v.get("usageMetadata") {
                        let mut audio_in = 0u64;
                        let mut text_in = 0u64;
                        let mut img_in = 0u64;
                        if let Some(arr) = um["promptTokensDetails"].as_array() {
                            for d in arr {
                                let count = d["tokenCount"].as_u64().unwrap_or(0);
                                match d["modality"].as_str().unwrap_or("") {
                                    "AUDIO" => audio_in += count,
                                    "IMAGE" | "VIDEO" => img_in += count,
                                    _ => text_in += count,
                                }
                            }
                        } else {
                            text_in = um["promptTokenCount"].as_u64().unwrap_or(0);
                        }
                        let mut audio_out = 0u64;
                        let mut text_out = 0u64;
                        if let Some(arr) = um["responseTokensDetails"].as_array() {
                            for d in arr {
                                let count = d["tokenCount"].as_u64().unwrap_or(0);
                                match d["modality"].as_str().unwrap_or("") {
                                    "AUDIO" => audio_out += count,
                                    _ => text_out += count,
                                }
                            }
                        } else {
                            audio_out = um["candidatesTokenCount"].as_u64().unwrap_or(0);
                        }
                        let (cap_hit, usage_snapshot) = {
                            if let Ok(mut ledger) = state.ledger.lock() {
                                ledger.record_live_cost(audio_in, audio_out, text_in, text_out, img_in);
                                let snap = ledger.clone();
                                (daily_cap > 0.0 && ledger.today_usd >= daily_cap, Some(snap))
                            } else {
                                (false, None)
                            }
                        };
                        if let Some(snap) = usage_snapshot {
                            let json_val = serde_json::to_value(&snap).unwrap_or(Value::Null);
                            state.emit_event("koko://usage", json_val);
                            tokio::task::spawn_blocking(move || snap.save());
                        }
                        if cap_hit {
                            let msg = "Daily spend cap reached";
                            let _ = send_json(
                                &mut client_tx,
                                json!({ "type": "state", "phase": "idle", "detail": msg, "reason": msg }),
                            ).await;
                            let _ = g_sink.send(GoogleWsMsg::Close(None)).await;
                            break 'session;
                        }
                    }

                    if v.get("goAway").is_some() {
                        if resume_attempts < 3 {
                            reconnect_reason = Some("goAway".into());
                            break;
                        }
                        let msg = "Session refreshed — tap wave to continue";
                        let _ = send_json(
                            &mut client_tx,
                            json!({ "type": "state", "phase": "idle", "detail": msg, "reason": msg }),
                        ).await;
                        break 'session;
                    }
                }
            }
        }

        let Some(reason) = reconnect_reason else {
            break 'session;
        };
        resume_attempts += 1;
        crate::log::info(
            "live",
            format!(
                "Reconnecting session ({reason}, attempt {resume_attempts}/3, handle={})",
                resume_handle.is_some()
            ),
        );
        let _ = g_sink.send(GoogleWsMsg::Close(None)).await;
        match connect_google_live(
            &api_key,
            &voice,
            &user_name,
            allow_actions,
            resume_handle.as_deref(),
        )
        .await
        {
            Ok((new_sink, new_stream, new_model)) => {
                g_sink = new_sink;
                g_stream = new_stream;
                model_used = new_model;
                last_activity_ms = now_epoch_ms();
                current_phase = "listening";
                let _ = send_json(
                    &mut client_tx,
                    json!({ "type": "state", "phase": current_phase, "model": model_used }),
                )
                .await;
            }
            Err(e) => {
                crate::log::warn("live", format!("Session reconnect failed: {e}"));
                let msg = "Session refreshed — tap mic to continue";
                let _ = send_json(
                    &mut client_tx,
                    json!({ "type": "state", "phase": "idle", "detail": msg, "reason": msg }),
                )
                .await;
                break 'session;
            }
        }
    }

    if let Ok(mut guard) = state.live_tx.lock() {
        *guard = None;
    }
    crate::log::info("live", "Live session closed");
    let _ = send_json(&mut client_tx, json!({ "type": "state", "phase": "idle" })).await;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn live_setup_uses_gemini_live_1_with_compression_resumption_vad_and_safe_schemas() {
        let on = build_live_setup("Kore", "Qing", true, PRIMARY_LIVE_MODEL, None, true);
        assert_eq!(on["setup"]["model"], "models/gemini-live-1");
        assert_eq!(on["setup"]["generationConfig"]["responseModalities"][0], "AUDIO");
        assert!(on["setup"]["contextWindowCompression"]["slidingWindow"].is_object());
        assert_eq!(on["setup"]["sessionResumption"], json!({}));
        assert_eq!(
            on["setup"]["realtimeInputConfig"]["automaticActivityDetection"]["startOfSpeechSensitivity"],
            "START_SENSITIVITY_LOW"
        );
        assert_eq!(
            on["setup"]["realtimeInputConfig"]["automaticActivityDetection"]["endOfSpeechSensitivity"],
            "END_SENSITIVITY_HIGH"
        );
        assert_eq!(
            on["setup"]["realtimeInputConfig"]["activityHandling"],
            "START_OF_ACTIVITY_INTERRUPTS"
        );
        assert!(on["setup"]["systemInstruction"]["parts"][0]["text"]
            .as_str()
            .unwrap()
            .contains("Qing"));
        let decls_on = on["setup"]["tools"][0]["functionDeclarations"].as_array().unwrap();
        let names_on: Vec<&str> = decls_on.iter().filter_map(|v| v["name"].as_str()).collect();
        assert!(names_on.contains(&"click_at"));
        assert!(names_on.contains(&"show_visual"));
        // behavior: "BLOCKING" must be present on gemini-live-1
        assert!(decls_on.iter().all(|d| d["behavior"] == "BLOCKING"));
        // 0-arg tools must omit empty parameters object
        for zero_arg in ["inspect_screen", "list_windows"] {
            let d = decls_on.iter().find(|d| d["name"] == zero_arg).unwrap();
            assert!(d.get("parameters").is_none(), "{zero_arg} must omit empty parameters");
        }
        // show_visual must explicitly declare card item properties
        let sv = decls_on.iter().find(|d| d["name"] == "show_visual").unwrap();
        assert!(sv["parameters"]["properties"]["cards"]["items"]["properties"]["kind"].is_object());

        // Legacy fallback model must NOT include behavior: "BLOCKING" and can omit VAD
        let fb = build_live_setup("Puck", "", false, FALLBACK_LIVE_MODEL, Some("resume-tok-123"), false);
        assert_eq!(fb["setup"]["sessionResumption"]["handle"], "resume-tok-123");
        assert!(fb["setup"].get("realtimeInputConfig").is_none());
        let decls_fb = fb["setup"]["tools"][0]["functionDeclarations"].as_array().unwrap();
        let names_fb: Vec<&str> = decls_fb.iter().filter_map(|v| v["name"].as_str()).collect();
        assert!(!names_fb.contains(&"click_at"));
        assert!(names_fb.contains(&"show_visual"));
        assert!(decls_fb.iter().all(|d| d.get("behavior").is_none()));
    }

    #[test]
    fn append_transcript_chunk_joins_spaced_unspaced_and_punctuated_fragments() {
        let mut buf = String::new();
        append_transcript_chunk(&mut buf, "Clause 4.2");
        append_transcript_chunk(&mut buf, "renews automatically");
        append_transcript_chunk(&mut buf, " for 12 months");
        append_transcript_chunk(&mut buf, ".");
        assert_eq!(buf, "Clause 4.2 renews automatically for 12 months.");
    }
}
