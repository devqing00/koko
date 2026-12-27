use crate::capture;
use crate::keyring;
use crate::state::{now_epoch_ms, AppState};
use crate::system_ctl;
use axum::extract::ws::{Message as AxumWsMsg, WebSocket};
use base64::engine::general_purpose::STANDARD as B64;
use base64::Engine;
use futures_util::{SinkExt, StreamExt};
use serde_json::{json, Value};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::mpsc;
use tokio_tungstenite::connect_async;
use tokio_tungstenite::tungstenite::Message as GoogleWsMsg;

const LIVE_WS_BASE: &str =
    "wss://generativelanguage.googleapis.com/ws/google.ai.generativelanguage.v1beta.GenerativeService.BidiGenerateContent";

const PRIMARY_LIVE_MODEL: &str = "gemini-live-1";
const FALLBACK_LIVE_MODEL: &str = "gemini-2.5-flash-native-audio-preview-12-2025";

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
    format!(
        "You are koko, a fast, warm, sharp real-time voice and screen companion on Windows.{who} \
Speak naturally in 1-2 short sentences unless asked for depth. \
Whenever explaining something on screen, ALSO call `show_visual` with 1-2 concise cards (takeaway, diagram, table, formula, or code_diff) so sharp visual cards appear in the corners while you speak. \
Use `annotate_screen` with normalized 0..1000 coordinates to draw vermilion arrows, circles, highlight boxes, or numbered pins straight onto the screen when pointing out specific buttons, clauses, or bugs. \
Call `inspect_screen` before clicking or when you need a fresh view. \
Confirm OS actions briefly as you perform them."
    )
}

/// Builds the BidiGenerateContent setup payload.
/// Omits thinkingConfig for fastest (~500ms) conversational voice latency.
pub fn build_live_setup(voice_name: &str, user_name: &str, allow_actions: bool, model: &str) -> Value {
    let voice = if voice_name.trim().is_empty() { "Kore" } else { voice_name.trim() };
    let full_model = if model.starts_with("models/") {
        model.to_string()
    } else {
        format!("models/{model}")
    };
    json!({
        "setup": {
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
            "inputAudioTranscription": {},
            "outputAudioTranscription": {},
            "systemInstruction": {
                "parts": [{ "text": build_system_prompt(user_name) }]
            },
            "tools": [{
                "functionDeclarations": system_ctl::agent_tool_declarations(allow_actions, true)
            }]
        }
    })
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

    // Two passes: preview Live models often answer 503 once and succeed a moment later.
    for model in [PRIMARY_LIVE_MODEL, FALLBACK_LIVE_MODEL, PRIMARY_LIVE_MODEL, FALLBACK_LIVE_MODEL] {
        if !last_err.is_empty() {
            tokio::time::sleep(Duration::from_millis(450)).await;
        }
        match tokio::time::timeout(Duration::from_secs(8), connect_async(&ws_url)).await {
            Ok(Ok((ws_stream, _))) => {
                let (mut g_sink, mut g_stream) = ws_stream.split();
                let setup_msg = build_live_setup(voice, user_name, allow_actions, model);
                if let Err(e) = g_sink.send(GoogleWsMsg::Text(setup_msg.to_string())).await {
                    last_err = format!("Failed sending setup to {model}: {e}");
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
                    Ok(Ok(())) => return Ok((g_sink, g_stream, model)),
                    Ok(Err(e)) => last_err = e,
                    Err(_) => last_err = format!("Timed out waiting for {model} setupComplete"),
                }
            }
            Ok(Err(e)) => last_err = format!("WebSocket connect error: {e}"),
            Err(_) => last_err = "Timed out connecting to Gemini Live API".into(),
        }
    }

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

    let (mut g_sink, mut g_stream, model_used) =
        match connect_google_live(&api_key, &voice, &user_name, allow_actions).await {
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

    // Internal control channel so lasso / HUD / tray commands can inject into the live session
    let (ctrl_tx, mut ctrl_rx) = mpsc::unbounded_channel::<LiveClientMsg>();
    if let Ok(mut guard) = state.live_tx.lock() {
        *guard = Some(ctrl_tx);
    }

    // Non-blocking screen frame channel so capture_screen_compact NEVER stalls audio streaming
    let (frame_tx, mut frame_rx) = mpsc::unbounded_channel::<(String, String)>();
    let capture_in_flight = Arc::new(AtomicBool::new(false));
    let last_dhash = Arc::new(std::sync::Mutex::new(String::new()));

    let spawn_capture = |force: bool| {
        if capture_in_flight.swap(true, Ordering::SeqCst) {
            return;
        }
        let flag = capture_in_flight.clone();
        let dhash_store = last_dhash.clone();
        let ftx = frame_tx.clone();
        let st = state.clone();
        tokio::task::spawn_blocking(move || {
            if let Ok(enc) = capture::capture_screen_compact(None, 768, 66) {
                let same = if force {
                    false
                } else {
                    dhash_store
                        .lock()
                        .map(|prev| !prev.is_empty() && capture::is_same_screen(&prev, &enc.dhash))
                        .unwrap_or(false)
                };
                if same {
                    if let Ok(mut ledger) = st.ledger.lock() {
                        ledger.record_skipped_screen();
                        ledger.save();
                    }
                } else {
                    if let Ok(mut g) = dhash_store.lock() {
                        *g = enc.dhash.clone();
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

    loop {
        tokio::select! {
            _ = idle_tick.tick() => {
                if now_epoch_ms().saturating_sub(last_activity_ms) >= 60_000 {
                    let _ = send_json(
                        &mut client_tx,
                        json!({ "type": "state", "phase": "idle", "reason": "Paused after 60s silence to save credits" }),
                    ).await;
                    let _ = g_sink.send(GoogleWsMsg::Close(None)).await;
                    break;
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
                    break;
                }
            }
            maybe_ctrl = ctrl_rx.recv() => {
                let Some(msg) = maybe_ctrl else { break; };
                match msg {
                    LiveClientMsg::Stop => {
                        let _ = g_sink.send(GoogleWsMsg::Close(None)).await;
                        break;
                    }
                    LiveClientMsg::ScreenFrameNow => {
                        last_activity_ms = now_epoch_ms();
                        last_frame_check_ms = last_activity_ms;
                        spawn_capture(true);
                    }
                    LiveClientMsg::Text(t) => {
                        last_activity_ms = now_epoch_ms();
                        let payload = json!({ "realtimeInput": { "text": t } });
                        if g_sink.send(GoogleWsMsg::Text(payload.to_string())).await.is_err() {
                            break;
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
                            break;
                        }
                        let txt_msg = json!({ "realtimeInput": { "text": prompt } });
                        if g_sink.send(GoogleWsMsg::Text(txt_msg.to_string())).await.is_err() {
                            break;
                        }
                    }
                }
            }
            maybe_client = client_rx.next() => {
                let Some(Ok(cmsg)) = maybe_client else {
                    let _ = g_sink.send(GoogleWsMsg::Close(None)).await;
                    break;
                };
                match cmsg {
                    AxumWsMsg::Binary(pcm_bytes) => {
                        if pcm_bytes.is_empty() {
                            continue;
                        }
                        let now = now_epoch_ms();
                        last_activity_ms = now;
                        if now.saturating_sub(last_frame_check_ms) >= 3_000 {
                            last_frame_check_ms = now;
                            spawn_capture(false);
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
                            break;
                        }
                    }
                    AxumWsMsg::Text(txt) => {
                        if let Ok(v) = serde_json::from_str::<Value>(&txt) {
                            match v["type"].as_str().unwrap_or("") {
                                "stop" => {
                                    let _ = g_sink.send(GoogleWsMsg::Close(None)).await;
                                    break;
                                }
                                "screen_now" => {
                                    last_activity_ms = now_epoch_ms();
                                    last_frame_check_ms = last_activity_ms;
                                    spawn_capture(true);
                                }
                                "text" => {
                                    if let Some(t) = v["text"].as_str().filter(|s| !s.trim().is_empty()) {
                                        last_activity_ms = now_epoch_ms();
                                        let payload = json!({ "realtimeInput": { "text": t.trim() } });
                                        if g_sink.send(GoogleWsMsg::Text(payload.to_string())).await.is_err() {
                                            break;
                                        }
                                    }
                                }
                                _ => {}
                            }
                        }
                    }
                    AxumWsMsg::Close(_) => {
                        let _ = g_sink.send(GoogleWsMsg::Close(None)).await;
                        break;
                    }
                    _ => {}
                }
            }
            maybe_google = g_stream.next() => {
                let Some(Ok(gmsg)) = maybe_google else {
                    break;
                };
                let raw = match gmsg {
                    GoogleWsMsg::Text(s) => s,
                    GoogleWsMsg::Binary(b) => match String::from_utf8(b) {
                        Ok(s) => s,
                        Err(_) => continue,
                    },
                    GoogleWsMsg::Close(_) => break,
                    _ => continue,
                };
                let Ok(v) = serde_json::from_str::<Value>(&raw) else { continue; };

                if let Some(sc) = v.get("serverContent") {
                    if sc["interrupted"].as_bool() == Some(true) {
                        let _ = send_json(&mut client_tx, json!({ "type": "interrupted" })).await;
                        if current_phase != "listening" {
                            current_phase = "listening";
                            let _ = send_json(&mut client_tx, json!({ "type": "state", "phase": "listening" })).await;
                        }
                    }
                    if let Some(tr) = sc["inputTranscription"]["text"].as_str() {
                        if !tr.trim().is_empty() {
                            last_activity_ms = now_epoch_ms();
                            let _ = send_json(
                                &mut client_tx,
                                json!({ "type": "transcript", "role": "user", "text": tr.trim() }),
                            ).await;
                        }
                    }
                    if let Some(tr) = sc["outputTranscription"]["text"].as_str() {
                        if !tr.trim().is_empty() {
                            last_activity_ms = now_epoch_ms();
                            let _ = send_json(
                                &mut client_tx,
                                json!({ "type": "transcript", "role": "koko", "text": tr.trim() }),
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
                                                let _ = send_json(&mut client_tx, json!({ "type": "state", "phase": "speaking" })).await;
                                            }
                                            // Raw binary PCM24k frame -> ZERO base64 & ZERO COM event overhead!
                                            if client_tx.send(AxumWsMsg::Binary(pcm24k)).await.is_err() {
                                                let _ = g_sink.send(GoogleWsMsg::Close(None)).await;
                                                break;
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                    if sc["turnComplete"].as_bool() == Some(true) && current_phase != "listening" {
                        current_phase = "listening";
                        let _ = send_json(&mut client_tx, json!({ "type": "state", "phase": "listening" })).await;
                    }
                }

                if let Some(calls) = v["toolCall"]["functionCalls"].as_array() {
                    let _ = send_json(&mut client_tx, json!({ "type": "state", "phase": "acting" })).await;
                    let allow_now = state.settings.lock().map(|s| s.allow_agent_actions).unwrap_or(false);
                    let calls_owned = calls.clone();
                    let st_tool = state.clone();

                    // Run ALL OS tool calls / screen captures on blocking pool so Tokio never stalls!
                    let (responses, fresh_frames) = tokio::task::spawn_blocking(move || {
                        let mut responses = Vec::new();
                        let mut frames = Vec::new();
                        for fc in calls_owned {
                            let id = fc["id"].as_str().unwrap_or("").to_string();
                            let name = fc["name"].as_str().unwrap_or("").to_string();
                            let args = fc.get("args").cloned().unwrap_or_else(|| json!({}));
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
                        break;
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
                        let _ = send_json(
                            &mut client_tx,
                            json!({ "type": "state", "phase": "idle", "reason": "Daily spend cap reached" }),
                        ).await;
                        let _ = g_sink.send(GoogleWsMsg::Close(None)).await;
                        break;
                    }
                }

                if v.get("goAway").is_some() {
                    let _ = send_json(
                        &mut client_tx,
                        json!({ "type": "state", "phase": "idle", "reason": "Session refreshed — tap mic to continue" }),
                    ).await;
                    break;
                }
            }
        }
    }

    if let Ok(mut guard) = state.live_tx.lock() {
        *guard = None;
    }
    let _ = send_json(&mut client_tx, json!({ "type": "state", "phase": "idle" })).await;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn live_setup_uses_gemini_live_1_with_compression_and_respects_action_flag() {
        let on = build_live_setup("Kore", "Qing", true, PRIMARY_LIVE_MODEL);
        assert_eq!(on["setup"]["model"], "models/gemini-live-1");
        assert_eq!(on["setup"]["generationConfig"]["responseModalities"][0], "AUDIO");
        assert!(on["setup"]["contextWindowCompression"]["slidingWindow"].is_object());
        assert!(on["setup"]["systemInstruction"]["parts"][0]["text"]
            .as_str()
            .unwrap()
            .contains("Qing"));
        let names_on: Vec<&str> = on["setup"]["tools"][0]["functionDeclarations"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|v| v["name"].as_str())
            .collect();
        assert!(names_on.contains(&"click_at"));
        assert!(names_on.contains(&"show_visual"));

        let off = build_live_setup("Puck", "", false, PRIMARY_LIVE_MODEL);
        let names_off: Vec<&str> = off["setup"]["tools"][0]["functionDeclarations"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|v| v["name"].as_str())
            .collect();
        assert!(!names_off.contains(&"click_at"));
        assert!(names_off.contains(&"show_visual"));
    }
}
