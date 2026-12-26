use crate::capture;
use crate::state::{now_epoch_ms, AppState};
use crate::system_ctl;
use futures_util::{SinkExt, StreamExt};
use serde_json::{json, Value};
use std::sync::Arc;
use tokio::sync::mpsc;
use tokio_tungstenite::connect_async;
use tokio_tungstenite::tungstenite::Message;

const LIVE_WS_BASE: &str =
    "wss://generativelanguage.googleapis.com/ws/google.ai.generativelanguage.v1beta.GenerativeService.BidiGenerateContent";

#[derive(Debug, Clone)]
pub enum LiveClientMsg {
    AudioPcm16(String),
    ScreenFrameNow,
    Text(String),
    Stop,
}

const LIVE_SYSTEM_PROMPT: &str = r#"You are koko, a fast, sharp real-time voice and screen companion on Windows.
Speak concisely and naturally (1-2 short sentences unless asked for depth).
Use `show_visual` to draw clean diagrams, hairline tables, interactive formula sliders, or code diffs whenever visuals communicate faster than speech.
Call `inspect_screen` if you need a fresh screenshot before clicking or answering.
For `click_at` and `move_koko`, coordinates are normalized 0..1000 (0,0 top-left, 1000,1000 bottom-right).
Never burn turns repeating what the user already sees. Confirm actions briefly as you execute them."#;

/// Builds the exact BidiGenerateContent setup payload for `models/gemini-live-1`.
pub fn build_live_setup(voice_name: &str, allow_actions: bool) -> Value {
    let voice = if voice_name.trim().is_empty() { "Kore" } else { voice_name.trim() };
    json!({
        "setup": {
            "model": "models/gemini-live-1",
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
                "parts": [{ "text": LIVE_SYSTEM_PROMPT }]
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

pub async fn start_live_session(state: Arc<AppState>, api_key: String) -> Result<(), String> {
    // Check daily budget cap BEFORE opening a paid Live session
    let (voice, allow_actions, daily_cap) = {
        let s = state.settings.lock().map_err(|_| "settings lock poisoned")?;
        (s.voice_name.clone(), s.allow_agent_actions, s.daily_budget_usd)
    };
    {
        let mut ledger = state.ledger.lock().map_err(|_| "ledger lock poisoned")?;
        ledger.check_budget(daily_cap)?;
    }

    // Tear down any previous session cleanly
    stop_live_session(&state);

    let ws_url = format!("{LIVE_WS_BASE}?key={api_key}");
    state.emit_event("koko://live-state", json!({ "active": true, "phase": "connecting" }));

    let (ws_stream, _) = connect_async(&ws_url).await.map_err(|e| {
        state.emit_event("koko://live-state", json!({ "active": false, "phase": "idle", "reason": format!("{e}") }));
        format!("Failed to connect to Gemini Live 1: {e}")
    })?;

    let (mut sink, mut stream) = ws_stream.split();
    let setup_msg = build_live_setup(&voice, allow_actions);
    sink.send(Message::Text(setup_msg.to_string()))
        .await
        .map_err(|e| format!("Failed sending Live setup: {e}"))?;

    let (tx, mut rx) = mpsc::unbounded_channel::<LiveClientMsg>();
    if let Ok(mut guard) = state.live_tx.lock() {
        *guard = Some(tx);
    }

    tokio::spawn(async move {
        let mut last_dhash = String::new();
        let mut last_frame_check_ms = 0u64;
        let mut last_activity_ms = now_epoch_ms();
        let mut setup_done = false;
        let mut idle_tick = tokio::time::interval(std::time::Duration::from_secs(5));

        loop {
            tokio::select! {
                _ = idle_tick.tick() => {
                    if now_epoch_ms().saturating_sub(last_activity_ms) >= 60_000 {
                        state.emit_event(
                            "koko://live-state",
                            json!({ "active": false, "phase": "idle", "reason": "Paused after 60s silence to save credits" }),
                        );
                        break;
                    }
                }
                maybe_client = rx.recv() => {
                    let Some(msg) = maybe_client else { break; };
                    match msg {
                        LiveClientMsg::Stop => {
                            let _ = sink.send(Message::Close(None)).await;
                            break;
                        }
                        LiveClientMsg::Text(t) => {
                            last_activity_ms = now_epoch_ms();
                            let payload = json!({
                                "clientContent": {
                                    "turns": [{ "role": "user", "parts": [{ "text": t }] }],
                                    "turnComplete": true
                                }
                            });
                            if sink.send(Message::Text(payload.to_string())).await.is_err() {
                                break;
                            }
                        }
                        LiveClientMsg::ScreenFrameNow => {
                            last_activity_ms = now_epoch_ms();
                            if let Ok(enc) = capture::capture_screen_compact(None, 768, 68) {
                                last_dhash = enc.dhash;
                                last_frame_check_ms = now_epoch_ms();
                                let frame_msg = json!({
                                    "realtimeInput": {
                                        "video": {
                                            "mimeType": "image/jpeg",
                                            "data": enc.base64_jpeg
                                        }
                                    }
                                });
                                if sink.send(Message::Text(frame_msg.to_string())).await.is_err() {
                                    break;
                                }
                            }
                        }
                        LiveClientMsg::AudioPcm16(pcm_b64) => {
                            if !setup_done {
                                continue;
                            }
                            last_activity_ms = now_epoch_ms();
                            // Event-driven screen frames: at most every 2.5s while user speaks, skipped via dHash if unchanged!
                            let now = now_epoch_ms();
                            if now.saturating_sub(last_frame_check_ms) >= 2_500 {
                                last_frame_check_ms = now;
                                if let Ok(enc) = capture::capture_screen_compact(None, 768, 68) {
                                    if !last_dhash.is_empty() && capture::is_same_screen(&last_dhash, &enc.dhash) {
                                        if let Ok(mut ledger) = state.ledger.lock() {
                                            ledger.record_skipped_screen();
                                            ledger.save();
                                        }
                                    } else {
                                        last_dhash = enc.dhash;
                                        let frame_msg = json!({
                                            "realtimeInput": {
                                                "video": {
                                                    "mimeType": "image/jpeg",
                                                    "data": enc.base64_jpeg
                                                }
                                            }
                                        });
                                        let _ = sink.send(Message::Text(frame_msg.to_string())).await;
                                    }
                                }
                            }
                            let audio_msg = json!({
                                "realtimeInput": {
                                    "audio": {
                                        "mimeType": "audio/pcm;rate=16000",
                                        "data": pcm_b64
                                    }
                                }
                            });
                            if sink.send(Message::Text(audio_msg.to_string())).await.is_err() {
                                break;
                            }
                        }
                    }
                }
                maybe_ws = stream.next() => {
                    let Some(Ok(ws_msg)) = maybe_ws else { break; };
                    let raw = match ws_msg {
                        Message::Text(s) => s,
                        Message::Binary(b) => match String::from_utf8(b) {
                            Ok(s) => s,
                            Err(_) => continue,
                        },
                        Message::Close(_) => break,
                        _ => continue,
                    };
                    let Ok(v) = serde_json::from_str::<Value>(&raw) else { continue; };

                    if v.get("setupComplete").is_some() {
                        setup_done = true;
                        last_activity_ms = now_epoch_ms();
                        state.emit_event("koko://live-state", json!({ "active": true, "phase": "listening" }));
                        // Send one initial compact screen frame so Koko sees what you're looking at immediately
                        if let Ok(enc) = capture::capture_screen_compact(None, 768, 68) {
                            last_dhash = enc.dhash;
                            last_frame_check_ms = now_epoch_ms();
                            let frame_msg = json!({
                                "realtimeInput": {
                                    "video": { "mimeType": "image/jpeg", "data": enc.base64_jpeg }
                                }
                            });
                            let _ = sink.send(Message::Text(frame_msg.to_string())).await;
                        }
                        continue;
                    }

                    if let Some(sc) = v.get("serverContent") {
                        if sc["interrupted"].as_bool() == Some(true) {
                            state.emit_event("koko://live-interrupted", json!({}));
                        }
                        if let Some(tr) = sc["inputTranscription"]["text"].as_str() {
                            if !tr.trim().is_empty() {
                                state.emit_event("koko://live-transcript", json!({ "role": "user", "text": tr.trim() }));
                            }
                        }
                        if let Some(tr) = sc["outputTranscription"]["text"].as_str() {
                            if !tr.trim().is_empty() {
                                state.emit_event("koko://live-transcript", json!({ "role": "koko", "text": tr.trim() }));
                            }
                        }
                        if let Some(parts) = sc["modelTurn"]["parts"].as_array() {
                            for p in parts {
                                if let Some(inline) = p.get("inlineData") {
                                    let mime = inline["mimeType"].as_str().unwrap_or("");
                                    if mime.starts_with("audio/pcm") {
                                        if let Some(data) = inline["data"].as_str() {
                                            last_activity_ms = now_epoch_ms();
                                            state.emit_event("koko://live-audio", json!({ "data": data }));
                                            state.emit_event("koko://live-state", json!({ "active": true, "phase": "speaking" }));
                                        }
                                    }
                                }
                            }
                        }
                        if sc["turnComplete"].as_bool() == Some(true) {
                            state.emit_event("koko://live-state", json!({ "active": true, "phase": "listening" }));
                        }
                    }

                    if let Some(calls) = v["toolCall"]["functionCalls"].as_array() {
                        state.emit_event("koko://live-state", json!({ "active": true, "phase": "acting" }));
                        let allow_now = state.settings.lock().map(|s| s.allow_agent_actions).unwrap_or(false);
                        let mut responses = Vec::new();
                        for fc in calls {
                            let id = fc["id"].as_str().unwrap_or("").to_string();
                            let name = fc["name"].as_str().unwrap_or("").to_string();
                            let args = fc.get("args").cloned().unwrap_or_else(|| json!({}));
                            let (result, maybe_jpg) = system_ctl::execute_agent_tool(&state, &name, &args, allow_now);
                            if let Some(jpg) = maybe_jpg {
                                let frame_msg = json!({
                                    "realtimeInput": {
                                        "video": { "mimeType": "image/jpeg", "data": jpg }
                                    }
                                });
                                let _ = sink.send(Message::Text(frame_msg.to_string())).await;
                            }
                            responses.push(json!({
                                "id": id,
                                "name": name,
                                "response": result
                            }));
                        }
                        let reply = json!({ "toolResponse": { "functionResponses": responses } });
                        if sink.send(Message::Text(reply.to_string())).await.is_err() {
                            break;
                        }
                        state.emit_event("koko://live-state", json!({ "active": true, "phase": "listening" }));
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
                        let cap_hit = {
                            if let Ok(mut ledger) = state.ledger.lock() {
                                ledger.record_live_cost(audio_in, audio_out, text_in, text_out, img_in);
                                ledger.save();
                                state.emit_event("koko://usage", serde_json::to_value(&*ledger).unwrap_or(Value::Null));
                                daily_cap > 0.0 && ledger.today_usd >= daily_cap
                            } else {
                                false
                            }
                        };
                        if cap_hit {
                            state.emit_event(
                                "koko://live-state",
                                json!({ "active": false, "phase": "idle", "reason": "Daily spend cap reached" }),
                            );
                            break;
                        }
                    }

                    if v.get("goAway").is_some() {
                        state.emit_event(
                            "koko://live-state",
                            json!({ "active": false, "phase": "idle", "reason": "Session refreshed — tap mic to continue" }),
                        );
                        break;
                    }
                }
            }
        }

        if let Ok(mut guard) = state.live_tx.lock() {
            *guard = None;
        }
        state.emit_event("koko://live-state", json!({ "active": false, "phase": "idle" }));
    });

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn live_setup_uses_gemini_live_1_with_compression_and_respects_action_flag() {
        let on = build_live_setup("Kore", true);
        assert_eq!(on["setup"]["model"], "models/gemini-live-1");
        assert_eq!(on["setup"]["generationConfig"]["responseModalities"][0], "AUDIO");
        assert!(on["setup"]["contextWindowCompression"]["slidingWindow"].is_object());
        let names_on: Vec<&str> = on["setup"]["tools"][0]["functionDeclarations"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|v| v["name"].as_str())
            .collect();
        assert!(names_on.contains(&"click_at"));
        assert!(names_on.contains(&"show_visual"));

        let off = build_live_setup("Puck", false);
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
