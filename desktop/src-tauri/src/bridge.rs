use crate::capture;
use crate::memory;
use crate::state::{data_dir, AppState, HitRect, BRIDGE_PORT};
use crate::system_ctl::{self, InputAction};
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::routing::{get, post};
use axum::{Json, Router};
use rand::RngCore;
use serde::Deserialize;
use serde_json::{json, Value};
use std::fs;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;
use tokio::net::TcpListener;

pub fn token_path() -> PathBuf {
    data_dir().join("bridge.token")
}

pub fn load_or_create_token() -> String {
    let p = token_path();
    if let Ok(existing) = fs::read_to_string(&p) {
        let t = existing.trim();
        if t.len() >= 32 {
            return t.to_string();
        }
    }
    let mut bytes = [0u8; 32];
    rand::thread_rng().fill_bytes(&mut bytes);
    let token = hex::encode(bytes);
    let _ = fs::write(&p, &token);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(&p, fs::Permissions::from_mode(0o600));
    }
    token
}

fn check_auth(headers: &HeaderMap, expected: &str) -> Result<(), (StatusCode, Json<Value>)> {
    let provided = headers
        .get("authorization")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .map(str::trim);
    if provided != Some(expected) {
        return Err((
            StatusCode::UNAUTHORIZED,
            Json(json!({ "error": "Unauthorized: invalid or missing bridge bearer token" })),
        ));
    }
    Ok(())
}

fn check_mcp_enabled(state: &AppState) -> Result<(), (StatusCode, Json<Value>)> {
    let enabled = state.settings.lock().map(|s| s.allow_mcp_control).unwrap_or(false);
    if !enabled {
        return Err((
            StatusCode::FORBIDDEN,
            Json(json!({ "error": "MCP control is disabled in Koko Settings" })),
        ));
    }
    Ok(())
}

async fn health(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    check_auth(&headers, &state.bridge_token)?;
    let (mcp_ctl, mcp_in) = state
        .settings
        .lock()
        .map(|s| (s.allow_mcp_control, s.allow_mcp_input))
        .unwrap_or((false, false));
    Ok(Json(json!({
        "ok": true,
        "app": "koko",
        "port": BRIDGE_PORT,
        "allow_mcp_control": mcp_ctl,
        "allow_mcp_input": mcp_in
    })))
}

async fn list_windows(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    check_auth(&headers, &state.bridge_token)?;
    check_mcp_enabled(&state)?;
    let items = system_ctl::list_windows(20);
    Ok(Json(json!({ "windows": items })))
}

#[derive(Deserialize)]
struct ScreenReq {
    #[serde(default)]
    include_image: bool,
    crop: Option<HitRect>,
    max_width: Option<u32>,
    quality: Option<u8>,
    last_dhash: Option<String>,
}

async fn screen_context(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(req): Json<ScreenReq>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    check_auth(&headers, &state.bridge_token)?;
    check_mcp_enabled(&state)?;

    let active = system_ctl::active_window();
    if !req.include_image {
        return Ok(Json(json!({ "active_window": active, "image_included": false })));
    }

    let max_w = req.max_width.unwrap_or(1024);
    let quality = req.quality.unwrap_or(72);
    let enc = capture::capture_screen_compact(req.crop, max_w, quality)
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({ "error": e }))))?;

    if let Some(prev) = req.last_dhash.as_deref() {
        if capture::is_same_screen(prev, &enc.dhash) {
            if let Ok(mut ledger) = state.ledger.lock() {
                ledger.record_skipped_screen();
                ledger.save();
            }
            return Ok(Json(json!({
                "active_window": active,
                "dhash": enc.dhash,
                "unchanged": true,
                "tokens_saved_est": enc.approx_vision_tokens
            })));
        }
    }

    state.emit_event(
        "koko://mcp-activity",
        json!({ "action": "screen_read", "dhash": enc.dhash }),
    );
    Ok(Json(json!({
        "active_window": active,
        "dhash": enc.dhash,
        "width": enc.width,
        "height": enc.height,
        "dominant_luma": enc.dominant_luma,
        "approx_vision_tokens": enc.approx_vision_tokens,
        "image_base64": enc.base64_jpeg
    })))
}

async fn push_visual(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(mut deck): Json<Value>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    check_auth(&headers, &state.bridge_token)?;
    check_mcp_enabled(&state)?;

    if !deck.is_object() {
        return Err((StatusCode::BAD_REQUEST, Json(json!({ "error": "Visual payload must be an object" }))));
    }
    let obj = deck.as_object_mut().unwrap();
    obj.entry("id").or_insert_with(|| json!(uuid::Uuid::new_v4().to_string()));
    obj.insert("source".into(), json!("mcp"));

    let card_count = obj.get("cards").and_then(|c| c.as_array()).map(|a| a.len()).unwrap_or(0);
    if let Ok(mut active) = state.active_deck.lock() {
        *active = Some(deck.clone());
    }
    if let Some(topic) = deck["topic"].as_str() {
        memory::append_turn("mcp", topic);
    }

    state.trigger_window_action("show_deck", deck.clone());
    state.emit_event("koko://deck", deck);
    state.emit_event("koko://mcp-activity", json!({ "action": "visual", "cards": card_count }));
    Ok(Json(json!({ "ok": true, "cards": card_count })))
}

#[derive(Deserialize)]
struct OverlayReq {
    action: String, // "clear" | "status" | "mood" | "request_lasso"
    text: Option<String>,
    mood: Option<String>,
}

async fn overlay_control(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(req): Json<OverlayReq>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    check_auth(&headers, &state.bridge_token)?;
    check_mcp_enabled(&state)?;

    if req.action == "clear" {
        if let Ok(mut active) = state.active_deck.lock() {
            *active = None;
        }
        state.trigger_window_action("hide_cards", json!({}));
    } else if req.action == "request_lasso" {
        state.trigger_window_action("open_lasso", json!({}));
    }
    state.emit_event(
        "koko://overlay-cmd",
        json!({ "action": req.action, "text": req.text, "mood": req.mood }),
    );
    Ok(Json(json!({ "ok": true, "action": req.action })))
}

#[derive(Deserialize)]
struct FocusReq {
    hwnd: Option<u64>,
    query: Option<String>,
}

async fn focus_window(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(req): Json<FocusReq>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    check_auth(&headers, &state.bridge_token)?;
    check_mcp_enabled(&state)?;

    let win = system_ctl::focus_window(req.hwnd, req.query.as_deref())
        .map_err(|e| (StatusCode::NOT_FOUND, Json(json!({ "error": e }))))?;
    state.emit_event("koko://mcp-activity", json!({ "action": "focus", "title": win.title }));
    Ok(Json(json!({ "ok": true, "window": win })))
}

async fn input_action(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(action): Json<InputAction>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    check_auth(&headers, &state.bridge_token)?;
    check_mcp_enabled(&state)?;

    let allow_input = state.settings.lock().map(|s| s.allow_mcp_input).unwrap_or(false);
    if !allow_input {
        return Err((
            StatusCode::FORBIDDEN,
            Json(json!({
                "error": "OS input locked: enable 'Allow MCP Mouse/Keyboard Control' in Koko Settings."
            })),
        ));
    }

    let detail = system_ctl::perform_input(&action)
        .map_err(|e| (StatusCode::BAD_REQUEST, Json(json!({ "error": e }))))?;
    state.emit_event("koko://mcp-activity", json!({ "action": "input", "detail": detail }));
    Ok(Json(json!({ "ok": true, "detail": detail })))
}

#[derive(Deserialize)]
struct ClipboardReq {
    mode: String, // "read" | "write"
    text: Option<String>,
    max_chars: Option<usize>,
}

async fn clipboard(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(req): Json<ClipboardReq>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    check_auth(&headers, &state.bridge_token)?;
    check_mcp_enabled(&state)?;

    match req.mode.as_str() {
        "read" => {
            let max = req.max_chars.unwrap_or(2000).min(8000);
            let text = system_ctl::clipboard_read(max)
                .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({ "error": e }))))?;
            Ok(Json(json!({ "ok": true, "text": text })))
        }
        "write" => {
            let allow_input = state.settings.lock().map(|s| s.allow_mcp_input).unwrap_or(false);
            if !allow_input {
                return Err((
                    StatusCode::FORBIDDEN,
                    Json(json!({ "error": "Clipboard write requires 'Allow MCP Mouse/Keyboard Control' enabled." })),
                ));
            }
            let t = req.text.unwrap_or_default();
            system_ctl::clipboard_write(&t)
                .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({ "error": e }))))?;
            Ok(Json(json!({ "ok": true, "bytes": t.len() })))
        }
        _ => Err((StatusCode::BAD_REQUEST, Json(json!({ "error": "mode must be 'read' or 'write'" })))),
    }
}

#[derive(Deserialize)]
struct OpenReq {
    target: String,
}

async fn open_target(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(req): Json<OpenReq>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    check_auth(&headers, &state.bridge_token)?;
    check_mcp_enabled(&state)?;

    let allow_input = state.settings.lock().map(|s| s.allow_mcp_input).unwrap_or(false);
    if !allow_input {
        return Err((
            StatusCode::FORBIDDEN,
            Json(json!({ "error": "Opening apps/URLs requires 'Allow MCP Mouse/Keyboard Control' enabled." })),
        ));
    }
    let opened = system_ctl::open_target(&req.target)
        .map_err(|e| (StatusCode::BAD_REQUEST, Json(json!({ "error": e }))))?;
    state.emit_event("koko://mcp-activity", json!({ "action": "open", "target": opened }));
    Ok(Json(json!({ "ok": true, "opened": opened })))
}

#[derive(Deserialize)]
struct AnnotateReq {
    items: Vec<Value>,
    ttl_sec: Option<u64>,
}

async fn annotate_screen(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(req): Json<AnnotateReq>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    check_auth(&headers, &state.bridge_token)?;
    check_mcp_enabled(&state)?;

    let count = req.items.len();
    let ttl_sec = req.ttl_sec.unwrap_or(12).clamp(2, 60);
    let payload = json!({ "items": req.items, "ttl_sec": ttl_sec, "batch_id": crate::state::now_epoch_ms() });
    if let Ok(mut g) = state.annotations.lock() {
        *g = Some(payload.clone());
    }
    state.trigger_window_action("show_annotations", payload.clone());
    state.emit_event("koko://annotations", payload);
    state.emit_event("koko://mcp-activity", json!({ "action": "annotate", "count": count }));
    Ok(Json(json!({ "ok": true, "count": count })))
}

#[derive(Deserialize)]
struct WsAuthQuery {
    token: Option<String>,
}

async fn live_ws_upgrade(
    State(state): State<Arc<AppState>>,
    axum::extract::Query(q): axum::extract::Query<WsAuthQuery>,
    ws: axum::extract::ws::WebSocketUpgrade,
) -> Result<axum::response::Response, (StatusCode, Json<Value>)> {
    if q.token.as_deref().map(str::trim) != Some(state.bridge_token.as_str()) {
        return Err((
            StatusCode::UNAUTHORIZED,
            Json(json!({ "error": "Unauthorized WebSocket token" })),
        ));
    }
    Ok(ws.on_upgrade(move |socket| crate::live::handle_live_ws(socket, state)))
}

pub fn build_router(state: Arc<AppState>) -> Router {
    Router::new()
        .route("/health", get(health))
        .route("/windows", get(list_windows))
        .route("/screen", post(screen_context))
        .route("/visual", post(push_visual))
        .route("/overlay", post(overlay_control))
        .route("/focus", post(focus_window))
        .route("/input", post(input_action))
        .route("/clipboard", post(clipboard))
        .route("/open", post(open_target))
        .route("/annotate", post(annotate_screen))
        .route("/live-ws", get(live_ws_upgrade))
        .with_state(state)
}

pub async fn start_bridge(state: Arc<AppState>, port: u16) -> Result<(), String> {
    let addr = SocketAddr::from(([127, 0, 0, 1], port));
    let listener = TcpListener::bind(addr)
        .await
        .map_err(|e| format!("Failed to bind MCP bridge on {addr}: {e}"))?;
    axum::serve(listener, build_router(state))
        .await
        .map_err(|e| format!("MCP bridge error: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn bridge_enforces_bearer_auth_and_input_lock() {
        let state = AppState::new("secret-test-token-0123456789abcdef".into());
        let app = build_router(state.clone());
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let srv = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });

        let client = reqwest::Client::new();
        // 1. Missing token -> 401
        let r1 = client.get(format!("http://{addr}/health")).send().await.unwrap();
        assert_eq!(r1.status(), StatusCode::UNAUTHORIZED);

        // 2. Valid token -> 200
        let r2 = client
            .get(format!("http://{addr}/health"))
            .header("Authorization", "Bearer secret-test-token-0123456789abcdef")
            .send()
            .await
            .unwrap();
        assert_eq!(r2.status(), StatusCode::OK);

        // 3. Input locked by default -> 403
        let r3 = client
            .post(format!("http://{addr}/input"))
            .header("Authorization", "Bearer secret-test-token-0123456789abcdef")
            .json(&json!({ "action": "click", "x": 100, "y": 100 }))
            .send()
            .await
            .unwrap();
        assert_eq!(r3.status(), StatusCode::FORBIDDEN);

        // 4. Push visual -> 200 & sets active_deck
        let r4 = client
            .post(format!("http://{addr}/visual"))
            .header("Authorization", "Bearer secret-test-token-0123456789abcdef")
            .json(&json!({ "topic": "MCP Test", "say": "Hi", "cards": [] }))
            .send()
            .await
            .unwrap();
        assert_eq!(r4.status(), StatusCode::OK);
        assert!(state.active_deck.lock().unwrap().is_some());

        srv.abort();
    }
}
