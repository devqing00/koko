pub mod agy;
pub mod bridge;
pub mod capture;
pub mod gemini;
pub mod keyring;
pub mod live;
pub mod memory;
pub mod state;
pub mod system_ctl;
pub mod wake;

#[cfg(feature = "desktop")]
pub mod desktop {
    use crate::agy::{self, AgyStatus, ConnectMcpResult};
    use crate::bridge::{self, load_or_create_token};
    use crate::capture;
    use crate::gemini::{self, AskRequest, AskResponse};
    use crate::keyring;
    use crate::live::{self, LiveClientMsg};
    use crate::memory;
    use crate::state::{now_epoch_ms, AppSettings, AppState, HitRect, LastCapture, TokenLedger, BRIDGE_PORT};
    use crate::system_ctl::{self, InputAction};
    use crate::wake;
    use serde_json::{json, Value};
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;
    use tauri::image::Image;
    use tauri::menu::{Menu, MenuItem};
    use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
    use tauri::webview::{PermissionKind, PermissionResponse};
    use tauri::window::Color;
    use tauri::{
        AppHandle, Emitter, LogicalPosition, LogicalSize, Manager, PhysicalPosition, PhysicalSize,
        State, WebviewUrl, WebviewWindow, WebviewWindowBuilder, WindowEvent,
    };
    use tauri_plugin_global_shortcut::{Code, GlobalShortcutExt, Modifiers, ShortcutState};

    static WAKE_TEST: AtomicBool = AtomicBool::new(false);
    static WAKE_ON: AtomicBool = AtomicBool::new(false);
    const WIZARD_W: f64 = 840.0;
    const WIZARD_H: f64 = 560.0;
    const SETTINGS_W: f64 = 496.0;
    const SETTINGS_H: f64 = 660.0;

    const HUD_W: f64 = 480.0;
    const HUD_H: f64 = 148.0;
    const CARD_W: f64 = 356.0;
    const CARD_DEFAULT_H: f64 = 240.0;

    fn hd_icon() -> Option<Image<'static>> {
        Image::from_bytes(include_bytes!("../icons/icon.png")).ok()
    }

    fn work_area_logical(app: &AppHandle) -> (f64, f64, f64, f64, f64) {
        if let Ok(Some(mon)) = app.primary_monitor() {
            let scale = mon.scale_factor().max(0.5);
            let work = mon.work_area();
            return (
                work.position.x as f64 / scale,
                work.position.y as f64 / scale,
                work.size.width as f64 / scale,
                work.size.height as f64 / scale,
                scale,
            );
        }
        (0.0, 0.0, 1280.0, 760.0, 1.0)
    }

    fn settings_dims(app: &AppHandle) -> (f64, f64) {
        let done = app
            .try_state::<Arc<AppState>>()
            .and_then(|s| s.settings.lock().ok().map(|g| g.onboarding_complete))
            .unwrap_or(false);
        if done { (SETTINGS_W, SETTINGS_H) } else { (WIZARD_W, WIZARD_H) }
    }

    fn ensure_settings_window(app: &AppHandle) -> Option<WebviewWindow> {
        let (sw, sh) = settings_dims(app);
        if let Some(win) = app.get_webview_window("settings") {
            let _ = win.set_size(LogicalSize::new(sw, sh));
            let _ = win.center();
            let _ = win.show();
            let _ = win.unminimize();
            let _ = win.set_focus();
            return Some(win);
        }
        let mut builder = WebviewWindowBuilder::new(
            app,
            "settings",
            WebviewUrl::App("index.html#settings".into()),
        )
        .title("koko settings")
        .inner_size(sw, sh)
        .resizable(false)
        .maximizable(false)
        .transparent(false)
        .decorations(false)
        .shadow(true)
        .center()
        .visible(true)
        .focused(true)
        .background_color(Color(14, 14, 17, 255))
        .additional_browser_args("--autoplay-policy=no-user-gesture-required")
        .on_permission_request(|_, kind| match kind {
            PermissionKind::Microphone | PermissionKind::Autoplay | PermissionKind::ClipboardRead => {
                PermissionResponse::Allow
            }
            _ => PermissionResponse::Default,
        });
        if let Some(icon) = hd_icon() {
            builder = builder.icon(icon).unwrap_or_else(|_| unreachable!());
        }
        let win = builder.build().ok()?;
        let hide_handle = win.clone();
        win.on_window_event(move |ev| {
            if let WindowEvent::CloseRequested { api, .. } = ev {
                api.prevent_close();
                let _ = hide_handle.hide();
            }
        });
        Some(win)
    }

    fn position_hud_bottom_center(app: &AppHandle, win: &WebviewWindow) {
        let (wx, wy, ww, wh, _scale) = work_area_logical(app);
        let x = wx + (ww - HUD_W) * 0.5;
        let y = wy + wh - HUD_H - 18.0;
        let _ = win.set_position(LogicalPosition::new(x, y));
        let _ = win.set_size(LogicalSize::new(HUD_W, HUD_H));
    }

    fn ensure_hud_window(app: &AppHandle, show_now: bool, focus: bool) -> Option<WebviewWindow> {
        if let Some(win) = app.get_webview_window("hud") {
            if show_now {
                let was_visible = win.is_visible().unwrap_or(false);
                position_hud_bottom_center(app, &win);
                let _ = win.set_background_color(Some(Color(0, 0, 0, 0)));
                if !was_visible {
                    let _ = win.emit("koko://hud-shown", json!({}));
                }
                let _ = win.show();
                if focus {
                    let _ = win.set_focus();
                }
            }
            return Some(win);
        }
        let (wx, wy, ww, wh, _scale) = work_area_logical(app);
        let x = wx + (ww - HUD_W) * 0.5;
        let y = wy + wh - HUD_H - 18.0;

        let mut builder = WebviewWindowBuilder::new(
            app,
            "hud",
            WebviewUrl::App("index.html#hud".into()),
        )
        .title("koko")
        .inner_size(HUD_W, HUD_H)
        .position(x, y)
        .transparent(true)
        .decorations(false)
        .always_on_top(true)
        .skip_taskbar(true)
        .resizable(false)
        .shadow(false)
        .visible(show_now)
        .focused(show_now && focus)
        .additional_browser_args("--autoplay-policy=no-user-gesture-required")
        .on_permission_request(|_, kind| match kind {
            PermissionKind::Microphone | PermissionKind::Autoplay | PermissionKind::ClipboardRead => {
                PermissionResponse::Allow
            }
            _ => PermissionResponse::Default,
        });
        if let Some(icon) = hd_icon() {
            builder = builder.icon(icon).ok()?;
        }
        let win = builder.build().ok()?;
        let _ = win.set_background_color(Some(Color(0, 0, 0, 0)));
        if show_now {
            let _ = win.show();
            if focus {
                let _ = win.set_focus();
            }
        }
        Some(win)
    }

    fn card_slot_position(app: &AppHandle, slot: usize, anchor: Option<&HitRect>) -> (f64, f64) {
        let (wx, wy, ww, wh, _scale) = work_area_logical(app);
        if slot == 0 {
            if let Some(a) = anchor {
                let prefer_right = a.x + a.w + 18.0;
                if prefer_right + CARD_W + 16.0 <= wx + ww {
                    return (
                        prefer_right,
                        (a.y).clamp(wy + 18.0, (wy + wh - CARD_DEFAULT_H - 180.0).max(wy + 18.0)),
                    );
                }
            }
            return (wx + 22.0, wy + 22.0);
        }
        if slot == 1 {
            return ((wx + ww - CARD_W - 22.0).max(wx + 22.0), wy + 22.0);
        }
        (wx + 22.0, (wy + wh - CARD_DEFAULT_H - 180.0).max(wy + 290.0))
    }

    fn show_deck_windows(app: &AppHandle, _state: &Arc<AppState>, deck: Value) {
        let cards = deck["cards"].as_array().cloned().unwrap_or_default();
        let total = cards.len().min(3);
        let deck_id = deck["id"]
            .as_str()
            .map(|s| s.to_string())
            .unwrap_or_else(|| uuid::Uuid::new_v4().to_string());
        let checked = deck["checked_by_code"].as_bool().unwrap_or(false);
        let source = deck["source"].as_str().unwrap_or("gemini").to_string();
        let anchor: Option<HitRect> = deck
            .get("anchorRect")
            .and_then(|v| serde_json::from_value(v.clone()).ok());

        for slot in 0..3 {
            let label = format!("card-{slot}");
            if slot < total {
                let (cx, cy) = card_slot_position(app, slot, anchor.as_ref());
                let payload = json!({
                    "deck_id": deck_id,
                    "slot": slot,
                    "total": total,
                    "card": cards[slot],
                    "checked_by_code": checked,
                    "source": source,
                });
                let win = if let Some(existing) = app.get_webview_window(&label) {
                    let _ = existing.set_position(LogicalPosition::new(cx, cy));
                    let _ = existing.show();
                    Some(existing)
                } else {
                    let url = format!("index.html#card?slot={slot}");
                    let mut builder = WebviewWindowBuilder::new(
                        app,
                        &label,
                        WebviewUrl::App(url.into()),
                    )
                    .title(format!("koko card {}", slot + 1))
                    .inner_size(CARD_W, CARD_DEFAULT_H)
                    .position(cx, cy)
                    .transparent(true)
                    .decorations(false)
                    .always_on_top(true)
                    .skip_taskbar(true)
                    .resizable(false)
                    .shadow(false)
                    .visible(true)
                    .focused(false);
                    if let Some(icon) = hd_icon() {
                        builder = builder.icon(icon).ok().unwrap_or_else(|| unreachable!());
                    }
                    builder.build().ok()
                };
                if let Some(w) = win {
                    let _ = w.set_background_color(Some(Color(0, 0, 0, 0)));
                    let _ = w.emit("koko://card-data", payload);
                    let _ = w.show();
                }
            } else if let Some(existing) = app.get_webview_window(&label) {
                let _ = existing.hide();
            }
        }
    }

    fn hide_all_cards(app: &AppHandle, state: &Arc<AppState>) {
        if let Ok(mut d) = state.active_deck.lock() {
            *d = None;
        }
        for slot in 0..3 {
            if let Some(win) = app.get_webview_window(&format!("card-{slot}")) {
                let _ = win.hide();
            }
        }
    }

    fn ensure_lasso_window(app: &AppHandle) -> Option<WebviewWindow> {
        let fit = |w: &WebviewWindow| {
            if let Ok(Some(mon)) = app.primary_monitor() {
                let work = mon.work_area();
                let _ = w.set_position(PhysicalPosition::new(work.position.x, work.position.y));
                let _ = w.set_size(PhysicalSize::new(work.size.width, work.size.height));
            }
        };
        if let Some(win) = app.get_webview_window("lasso") {
            fit(&win);
            return Some(win);
        }
        let mut builder = WebviewWindowBuilder::new(
            app,
            "lasso",
            WebviewUrl::App("index.html#lasso".into()),
        )
        .title("koko lasso")
        .transparent(true)
        .decorations(false)
        .always_on_top(true)
        .skip_taskbar(true)
        .resizable(false)
        .shadow(false)
        .visible(false)
        .focused(false);
        if let Some(icon) = hd_icon() {
            builder = builder.icon(icon).ok()?;
        }
        let win = builder.build().ok()?;
        let _ = win.set_background_color(Some(Color(0, 0, 0, 0)));
        fit(&win);
        Some(win)
    }

    fn open_lasso_picker(app: &AppHandle, state: &Arc<AppState>) {
        if let Ok(mut m) = state.lasso_mode.lock() {
            *m = "lasso".into();
        }
        if let Some(win) = ensure_lasso_window(app) {
            let _ = win.set_ignore_cursor_events(false);
            let _ = win.emit("koko://lasso-mode", json!({ "mode": "lasso" }));
            let _ = win.show();
            let _ = win.set_focus();
        }
    }

    fn show_annotation_layer(app: &AppHandle, state: &Arc<AppState>, payload: Value) {
        let ttl_sec = payload["ttl_sec"].as_u64().unwrap_or(12).clamp(2, 60);
        let batch_id = payload["batch_id"].as_u64().unwrap_or_else(now_epoch_ms);
        if let Ok(mut m) = state.lasso_mode.lock() {
            *m = "annotate".into();
        }
        if let Some(win) = ensure_lasso_window(app) {
            let _ = win.set_ignore_cursor_events(true);
            let _ = win.emit("koko://lasso-mode", json!({ "mode": "annotate" }));
            let _ = win.emit("koko://annotations", payload);
            let _ = win.show();
        }
        let app_c = app.clone();
        let st_c = state.clone();
        tauri::async_runtime::spawn(async move {
            tokio::time::sleep(std::time::Duration::from_secs(ttl_sec)).await;
            let same_batch = st_c
                .annotations
                .lock()
                .ok()
                .and_then(|g| g.as_ref().and_then(|v| v["batch_id"].as_u64()))
                == Some(batch_id);
            let in_annotate = st_c
                .lasso_mode
                .lock()
                .map(|m| *m == "annotate")
                .unwrap_or(false);
            if same_batch && in_annotate {
                if let Ok(mut g) = st_c.annotations.lock() {
                    *g = None;
                }
                if let Ok(mut m) = st_c.lasso_mode.lock() {
                    *m = "idle".into();
                }
                if let Some(win) = app_c.get_webview_window("lasso") {
                    let _ = win.hide();
                }
            }
        });
    }

    fn summon_hud_and_cmd(app: &AppHandle, cmd: Option<&str>, focus: bool) {
        if let Some(win) = ensure_hud_window(app, true, focus) {
            if let Some(action) = cmd {
                let _ = win.emit("koko://hud-cmd", json!({ "action": action }));
            }
        }
    }

    fn emit_wake_status(app: &AppHandle, st: &wake::WakeStatus) {
        let _ = app.emit("koko://wake-status", st);
    }

    /// Starts/stops the native wake-word listener so it matches current settings.
    fn apply_wake(app: &AppHandle) {
        let Some(state) = app.try_state::<Arc<AppState>>() else { return };
        let (enabled, done) = state
            .settings
            .lock()
            .map(|s| (s.wake_word_enabled, s.onboarding_complete))
            .unwrap_or((false, false));
        let desired = WAKE_TEST.load(Ordering::SeqCst) || (enabled && done);
        let running = WAKE_ON.load(Ordering::SeqCst);
        if desired == running {
            return;
        }
        WAKE_ON.store(desired, Ordering::SeqCst);
        let status_app = app.clone();
        let status_cb: Arc<dyn Fn(&wake::WakeStatus) + Send + Sync> =
            Arc::new(move |st| emit_wake_status(&status_app, st));
        if !desired {
            wake::shutdown(&*status_cb);
            return;
        }
        let a = app.clone();
        let heard: Arc<dyn Fn(String) + Send + Sync> = Arc::new(move |text: String| {
            let _ = a.emit("koko://wake-heard", json!({ "text": text }));
            let Some(st) = a.try_state::<Arc<AppState>>() else { return };
            let done = st.settings.lock().map(|g| g.onboarding_complete).unwrap_or(false);
            let live_on = st.live_tx.lock().map(|g| g.is_some()).unwrap_or(false);
            if done && !live_on && !WAKE_TEST.load(Ordering::SeqCst) {
                summon_hud_and_cmd(&a, Some("wake"), true);
            }
        });
        wake::start(heard, status_cb);
    }

    #[tauri::command]
    fn minimize_settings_window(app: AppHandle) {
        if let Some(w) = app.get_webview_window("settings") {
            let _ = w.minimize();
        }
    }

    /// Closing setup before it is finished quits koko (nothing useful runs yet); closing Settings
    /// afterwards just tucks the window away.
    #[tauri::command]
    fn close_settings_window(app: AppHandle, state: State<'_, Arc<AppState>>) {
        let done = state.settings.lock().map(|g| g.onboarding_complete).unwrap_or(false);
        if done {
            if let Some(w) = app.get_webview_window("settings") {
                let _ = w.hide();
            }
        } else {
            shutdown_all_and_exit(&app, state.inner().clone());
        }
    }

    #[tauri::command]
    fn get_wake_status() -> wake::WakeStatus {
        wake::status()
    }

    #[tauri::command]
    fn wake_test(app: AppHandle, on: bool) {
        WAKE_TEST.store(on, Ordering::SeqCst);
        apply_wake(&app);
    }

    fn trigger_selection_quick(app: AppHandle) {
        std::thread::spawn(move || {
            // Wait ~80ms so user finishes releasing Shift+E before Ctrl+C
            std::thread::sleep(std::time::Duration::from_millis(80));
            let _ = system_ctl::perform_input(&InputAction::Hotkey {
                keys: vec!["ctrl".into(), "c".into()],
            });
            std::thread::sleep(std::time::Duration::from_millis(95));
            let text = system_ctl::clipboard_read(2400).unwrap_or_default();
            if let Some(win) = ensure_hud_window(&app, true, true) {
                let _ = win.emit(
                    "koko://selection-quick",
                    json!({ "text": text.trim() }),
                );
            }
        });
    }

    fn shutdown_all_and_exit(app: &AppHandle, state: Arc<AppState>) {
        live::stop_live_session(&state);
        agy::shutdown_daemon_now(&state);
        app.exit(0);
    }

    // ── Async Tauri IPC Commands (ZERO UI-thread blocking!) ───────────────────

    #[tauri::command]
    fn get_settings(state: State<'_, Arc<AppState>>) -> AppSettings {
        state.settings.lock().map(|s| s.clone()).unwrap_or_default()
    }

    #[tauri::command]
    async fn save_settings(
        app: AppHandle,
        state: State<'_, Arc<AppState>>,
        settings: AppSettings,
    ) -> Result<(), String> {
        let prev_autostart = state
            .settings
            .lock()
            .map(|s| s.start_with_windows)
            .unwrap_or(false);
        let next_autostart = settings.start_with_windows;
        let to_save = settings.clone();
        tokio::task::spawn_blocking(move || {
            to_save.save()?;
            if next_autostart != prev_autostart {
                let _ = system_ctl::set_autostart(next_autostart);
            }
            Ok::<(), String>(())
        })
        .await
        .map_err(|e| format!("save_settings join error: {e}"))??;

        if let Ok(mut guard) = state.settings.lock() {
            *guard = settings.clone();
        }
        let _ = app.emit("koko://settings", settings);
        apply_wake(&app);
        Ok(())
    }

    #[tauri::command]
    async fn complete_onboarding(
        app: AppHandle,
        state: State<'_, Arc<AppState>>,
        mut settings: AppSettings,
    ) -> Result<(), String> {
        settings.onboarding_complete = true;
        let to_save = settings.clone();
        let autostart = settings.start_with_windows;
        tokio::task::spawn_blocking(move || {
            to_save.save()?;
            let _ = system_ctl::set_autostart(autostart);
            Ok::<(), String>(())
        })
        .await
        .map_err(|e| format!("complete_onboarding join error: {e}"))??;

        if let Ok(mut guard) = state.settings.lock() {
            *guard = settings.clone();
        }
        let _ = app.emit("koko://settings", settings);
        WAKE_TEST.store(false, Ordering::SeqCst);
        apply_wake(&app);
        if let Some(sw) = app.get_webview_window("settings") {
            let _ = sw.hide();
        }
        // Silent by design: koko lives in the tray until you say "Hey koko" or press Ctrl+Alt+K.
        Ok(())
    }

    #[tauri::command]
    async fn save_api_key(key: String) -> Result<(), String> {
        tokio::task::spawn_blocking(move || keyring::save_api_key(&key))
            .await
            .map_err(|e| format!("save_api_key join error: {e}"))?
    }

    #[tauri::command]
    async fn has_api_key() -> bool {
        tokio::task::spawn_blocking(|| keyring::get_api_key().is_some())
            .await
            .unwrap_or(false)
    }

    #[tauri::command]
    async fn verify_api_key(key: String) -> Result<String, String> {
        let to_check = if key.trim().is_empty() {
            tokio::task::spawn_blocking(keyring::get_api_key)
                .await
                .ok()
                .flatten()
                .unwrap_or_default()
        } else {
            key
        };
        live::verify_api_key(&to_check).await
    }

    #[tauri::command]
    async fn preview_voice(state: State<'_, Arc<AppState>>, voice_name: String) -> Result<String, String> {
        let api_key = tokio::task::spawn_blocking(keyring::get_api_key)
            .await
            .ok()
            .flatten()
            .ok_or_else(|| "NO_KEY".to_string())?;
        let user_name = state
            .settings
            .lock()
            .map(|s| s.user_name.clone())
            .unwrap_or_default();
        live::preview_voice(&api_key, &voice_name, &user_name).await
    }

    #[tauri::command]
    async fn open_external_url(url: String) -> Result<(), String> {
        tokio::task::spawn_blocking(move || system_ctl::open_url_external(&url))
            .await
            .map_err(|e| format!("open_external_url join error: {e}"))?
    }

    #[tauri::command]
    fn get_usage(state: State<'_, Arc<AppState>>) -> TokenLedger {
        state.ledger.lock().map(|l| l.clone()).unwrap_or_default()
    }

    #[tauri::command]
    fn get_bridge_info(state: State<'_, Arc<AppState>>) -> Value {
        json!({
            "port": BRIDGE_PORT,
            "url": format!("http://127.0.0.1:{BRIDGE_PORT}"),
            "token_path": bridge::token_path().to_string_lossy(),
            "token_preview": format!("{}…", &state.bridge_token[..8.min(state.bridge_token.len())])
        })
    }

    #[tauri::command]
    fn get_live_ws_url(state: State<'_, Arc<AppState>>) -> String {
        format!("ws://127.0.0.1:{BRIDGE_PORT}/live-ws?token={}", state.bridge_token)
    }

    #[tauri::command]
    async fn detect_agy() -> AgyStatus {
        tokio::task::spawn_blocking(agy::detect_agy)
            .await
            .unwrap_or_else(|_| AgyStatus {
                installed: false,
                path: None,
                version: None,
                mcp_config_path: agy::agy_mcp_config_path().to_string_lossy().to_string(),
                mcp_connected: false,
                bundled_mcp_path: None,
            })
    }

    #[tauri::command]
    async fn connect_koko_mcp() -> Result<ConnectMcpResult, String> {
        tokio::task::spawn_blocking(agy::connect_koko_mcp)
            .await
            .map_err(|e| format!("connect_koko_mcp join error: {e}"))?
    }

    #[tauri::command]
    async fn reset_agy_session(state: State<'_, Arc<AppState>>) -> Result<(), String> {
        agy::shutdown_daemon(&state).await;
        Ok(())
    }

    #[tauri::command]
    fn open_settings_window(app: AppHandle) {
        ensure_settings_window(&app);
    }

    #[tauri::command]
    fn summon_hud(
        app: AppHandle,
        start_live: Option<bool>,
        initial_prompt: Option<String>,
    ) {
        if let Some(win) = ensure_hud_window(&app, true, true) {
            if start_live == Some(true) {
                let _ = win.emit(
                    "koko://hud-cmd",
                    json!({ "action": "start_live", "prompt": initial_prompt }),
                );
            } else if let Some(p) = initial_prompt {
                let _ = win.emit("koko://hud-cmd", json!({ "action": "ask", "prompt": p }));
            }
        }
    }

    #[tauri::command]
    fn dismiss_hud(app: AppHandle, state: State<'_, Arc<AppState>>) {
        live::stop_live_session(&state);
        hide_all_cards(&app, &state);
        if let Ok(mut g) = state.annotations.lock() {
            *g = None;
        }
        if let Ok(mut m) = state.lasso_mode.lock() {
            *m = "idle".into();
        }
        if let Some(win) = app.get_webview_window("lasso") {
            let _ = win.hide();
        }
        if let Some(win) = app.get_webview_window("hud") {
            let _ = win.emit("koko://hud-cmd", json!({ "action": "stop_live" }));
            let _ = win.hide();
        }
    }

    #[tauri::command]
    fn begin_lasso(app: AppHandle, state: State<'_, Arc<AppState>>) -> Result<Value, String> {
        open_lasso_picker(&app, &state);
        Ok(json!({ "ok": true }))
    }

    #[tauri::command]
    fn cancel_lasso(app: AppHandle, state: State<'_, Arc<AppState>>) {
        if let Ok(mut m) = state.lasso_mode.lock() {
            *m = "idle".into();
        }
        if let Some(win) = app.get_webview_window("lasso") {
            let _ = win.hide();
        }
    }

    #[tauri::command]
    async fn finish_lasso(
        app: AppHandle,
        state: State<'_, Arc<AppState>>,
        rect: Option<HitRect>,
    ) -> Result<LastCapture, String> {
        // Compute physical screen rect BEFORE hiding lasso
        let physical_rect = rect.as_ref().map(|r| {
            let (_, _, _, _, scale) = work_area_logical(&app);
            if let Ok(Some(mon)) = app.primary_monitor() {
                let work = mon.work_area();
                HitRect {
                    x: work.position.x as f64 + r.x * scale,
                    y: work.position.y as f64 + r.y * scale,
                    w: r.w * scale,
                    h: r.h * scale,
                }
            } else {
                r.clone()
            }
        });

        // Hide lasso FIRST so the vermilion marquee rectangle never appears in the captured JPEG!
        if let Ok(mut m) = state.lasso_mode.lock() {
            *m = "idle".into();
        }
        if let Some(win) = app.get_webview_window("lasso") {
            let _ = win.hide();
        }
        tokio::time::sleep(std::time::Duration::from_millis(55)).await;

        let max_w = if physical_rect.is_some() { 896 } else { 1152 };
        let quality = if physical_rect.is_some() { 76 } else { 70 };
        let enc = tokio::task::spawn_blocking(move || {
            capture::capture_screen_compact(physical_rect, max_w, quality)
        })
        .await
        .map_err(|e| format!("capture join error: {e}"))??;

        let saved = LastCapture {
            base64_jpeg: enc.base64_jpeg.clone(),
            width: enc.width,
            height: enc.height,
            dhash: enc.dhash,
            dominant_luma: enc.dominant_luma,
            crop_rect: rect.clone(),
        };
        if let Ok(mut g) = state.last_capture.lock() {
            *g = Some(saved.clone());
        }

        // If Live Voice is active, inject cropped image + prompt right into the live session!
        let injected_live = state
            .live_tx
            .lock()
            .ok()
            .and_then(|g| g.clone())
            .map(|tx| {
                tx.send(LiveClientMsg::ImageWithPrompt {
                    b64: enc.base64_jpeg,
                    prompt: "I just highlighted this part of my screen. Explain it clearly, speak briefly, and show a crisp visual card.".into(),
                })
                .is_ok()
            })
            .unwrap_or(false);

        if !injected_live {
            if let Some(hud) = ensure_hud_window(&app, true, true) {
                let _ = hud.emit("koko://lasso-captured", json!({ "rect": rect }));
            }
        }
        Ok(saved)
    }

    #[tauri::command]
    async fn ask_koko(
        app: AppHandle,
        state: State<'_, Arc<AppState>>,
        mut req: AskRequest,
    ) -> Result<AskResponse, String> {
        let skip_capture = req.skip_capture.unwrap_or(false);
        if skip_capture {
            req.image_base64 = None;
            req.dhash = Some("text-only".into());
        } else if req.image_base64.is_none() {
            if let Ok(guard) = state.last_capture.lock() {
                if let Some(last) = guard.as_ref() {
                    req.image_base64 = Some(last.base64_jpeg.clone());
                    req.dhash = Some(last.dhash.clone());
                }
            }
        }

        let backend = state
            .settings
            .lock()
            .map(|s| s.ai_backend.clone())
            .unwrap_or_else(|_| "auto".into());
        let api_key = tokio::task::spawn_blocking(keyring::get_api_key)
            .await
            .ok()
            .flatten();

        let use_agy = match backend.as_str() {
            "antigravity" => true,
            "gemini" => false,
            _ => api_key.is_none(),
        };

        let resp = if use_agy {
            agy::ask_antigravity(
                &state,
                &req.prompt,
                req.image_base64.as_deref(),
                req.dhash.as_deref(),
                skip_capture,
            )
            .await?
        } else {
            let key = api_key.ok_or_else(|| "NO_KEY".to_string())?;
            gemini::ask_visual(&state, &key, req).await?
        };

        if let Ok(mut d) = state.active_deck.lock() {
            *d = Some(resp.deck.clone());
        }
        show_deck_windows(&app, &state, resp.deck.clone());
        Ok(resp)
    }

    #[tauri::command]
    fn live_stop(state: State<'_, Arc<AppState>>) {
        live::stop_live_session(&state);
    }

    #[tauri::command]
    fn get_card_slot(state: State<'_, Arc<AppState>>, slot: usize) -> Option<Value> {
        let deck = state.active_deck.lock().ok()?.clone()?;
        let cards = deck["cards"].as_array()?;
        let card = cards.get(slot)?.clone();
        Some(json!({
            "deck_id": deck["id"].as_str().unwrap_or("deck"),
            "slot": slot,
            "total": cards.len().min(3),
            "card": card,
            "checked_by_code": deck["checked_by_code"].as_bool().unwrap_or(false),
            "source": deck["source"].as_str().unwrap_or("gemini"),
        }))
    }

    #[tauri::command]
    fn resize_card_window(app: AppHandle, slot: usize, height: f64) {
        if let Some(win) = app.get_webview_window(&format!("card-{slot}")) {
            let clamped = height.clamp(120.0, 460.0);
            let _ = win.set_size(LogicalSize::new(CARD_W, clamped));
        }
    }

    #[tauri::command]
    fn hide_card_slot(app: AppHandle, slot: usize) {
        if let Some(win) = app.get_webview_window(&format!("card-{slot}")) {
            let _ = win.hide();
        }
    }

    #[tauri::command]
    fn get_lasso_state(state: State<'_, Arc<AppState>>) -> Value {
        let mode = state.lasso_mode.lock().map(|m| m.clone()).unwrap_or_else(|_| "idle".into());
        let annotations = state.annotations.lock().ok().and_then(|g| g.clone());
        json!({ "mode": mode, "annotations": annotations })
    }

    #[tauri::command]
    fn clear_annotations(app: AppHandle, state: State<'_, Arc<AppState>>) {
        if let Ok(mut g) = state.annotations.lock() {
            *g = None;
        }
        if let Ok(mut m) = state.lasso_mode.lock() {
            *m = "idle".into();
        }
        if let Some(win) = app.get_webview_window("lasso") {
            let _ = win.hide();
        }
    }

    #[tauri::command]
    fn clear_deck(app: AppHandle, state: State<'_, Arc<AppState>>) {
        hide_all_cards(&app, &state);
        if let Ok(mut c) = state.last_capture.lock() {
            *c = None;
        }
    }

    #[tauri::command]
    fn get_memory() -> Vec<memory::MemoryTurn> {
        memory::load_recent(24)
    }

    #[tauri::command]
    fn clear_memory() -> Result<(), String> {
        memory::clear_memory()
    }

    #[tauri::command]
    fn abort_agent(app: AppHandle, state: State<'_, Arc<AppState>>) {
        state.agent_abort.store(true, Ordering::SeqCst);
        let _ = app.emit("koko://hud-cmd", json!({ "action": "stop_live" }));
    }

    #[tauri::command]
    fn quit_app(app: AppHandle, state: State<'_, Arc<AppState>>) {
        shutdown_all_and_exit(&app, state.inner().clone());
    }

    pub fn run() {
        std::panic::set_hook(Box::new(|info| {
            let log_path = crate::state::data_dir().join("crash.log");
            let _ = std::fs::write(&log_path, format!("koko panic: {info}\n"));
        }));

        let token = load_or_create_token();
        let state = AppState::new(token);

        let setup_state = state.clone();
        tauri::Builder::default()
            .plugin(tauri_plugin_single_instance::init(|app, _argv, _cwd| {
                let done = app
                    .try_state::<Arc<AppState>>()
                    .and_then(|s| s.settings.lock().ok().map(|g| g.onboarding_complete))
                    .unwrap_or(false);
                if done {
                    summon_hud_and_cmd(app, None, true);
                } else {
                    ensure_settings_window(app);
                }
            }))
            .plugin(
                tauri_plugin_global_shortcut::Builder::new()
                    .with_handler(|app, shortcut, event| {
                        if event.state() != ShortcutState::Pressed {
                            return;
                        }
                        match shortcut.key {
                            Code::KeyQ => {
                                if let Some(st) = app.try_state::<Arc<AppState>>() {
                                    shutdown_all_and_exit(app, st.inner().clone());
                                } else {
                                    app.exit(0);
                                }
                            }
                            Code::KeyK => {
                                // Distinguish Ctrl+Alt+K (Summon HUD & Live) vs Ctrl+Shift+K (Highlight/Lasso)!
                                if shortcut.mods.contains(Modifiers::ALT) {
                                    summon_hud_and_cmd(app, Some("toggle_live"), true);
                                } else if let Some(st) = app.try_state::<Arc<AppState>>() {
                                    open_lasso_picker(app, &st);
                                }
                            }
                            Code::KeyE => {
                                trigger_selection_quick(app.clone());
                            }
                            Code::KeyL => {
                                summon_hud_and_cmd(app, Some("toggle_live"), true);
                            }
                            Code::Escape => {
                                if let Some(st) = app.try_state::<Arc<AppState>>() {
                                    st.agent_abort.store(true, Ordering::SeqCst);
                                    if let Some(w) = app.get_webview_window("lasso") {
                                        let _ = w.hide();
                                    }
                                    hide_all_cards(app, &st);
                                }
                            }
                            _ => {}
                        }
                    })
                    .build(),
            )
            .manage(state.clone())
            .setup(move |app| {
                let handle = app.handle().clone();

                // Register event emitter & decoupled multi-window action callback
                if let Ok(mut em) = setup_state.emitter.lock() {
                    let h = handle.clone();
                    *em = Some(Arc::new(move |ev, payload| {
                        let _ = h.emit(ev, payload);
                    }));
                }
                if let Ok(mut wa) = setup_state.window_action.lock() {
                    let h = handle.clone();
                    let st = setup_state.clone();
                    *wa = Some(Arc::new(move |action, payload| match action {
                        "show_deck" => show_deck_windows(&h, &st, payload),
                        "hide_cards" => hide_all_cards(&h, &st),
                        "show_annotations" => show_annotation_layer(&h, &st, payload),
                        "open_lasso" => open_lasso_picker(&h, &st),
                        "summon_hud" => summon_hud_and_cmd(&h, None, true),
                        _ => {}
                    }));
                }

                // Build crisp System Tray (left-click toggles HUD / Settings, right-click opens menu)
                let talk_i = MenuItem::with_id(app, "talk", "Talk to koko (Ctrl+Alt+K)", true, None::<&str>)?;
                let lasso_i = MenuItem::with_id(app, "lasso", "Circle screen (Ctrl+Shift+K)", true, None::<&str>)?;
                let sel_i = MenuItem::with_id(app, "selection", "Explain selection (Ctrl+Shift+E)", true, None::<&str>)?;
                let settings_i = MenuItem::with_id(app, "settings", "Settings…", true, None::<&str>)?;
                let quit_i = MenuItem::with_id(app, "quit", "Quit koko (Ctrl+Shift+Q)", true, None::<&str>)?;
                let menu = Menu::with_items(app, &[&talk_i, &lasso_i, &sel_i, &settings_i, &quit_i])?;

                let menu_state = setup_state.clone();
                let mut tray_builder = TrayIconBuilder::new()
                    .menu(&menu)
                    .show_menu_on_left_click(false)
                    .tooltip("koko — Ctrl+Alt+K Talk · Ctrl+Shift+K Circle · Ctrl+Shift+E Selection")
                    .on_tray_icon_event(move |tray, ev| {
                        if let TrayIconEvent::Click {
                            button: MouseButton::Left,
                            button_state: MouseButtonState::Up,
                            ..
                        } = ev
                        {
                            let app = tray.app_handle();
                            let done = app
                                .try_state::<Arc<AppState>>()
                                .and_then(|s| s.settings.lock().ok().map(|g| g.onboarding_complete))
                                .unwrap_or(false);
                            if !done {
                                ensure_settings_window(app);
                            } else {
                                let visible = app
                                    .get_webview_window("hud")
                                    .and_then(|w| w.is_visible().ok())
                                    .unwrap_or(false);
                                if visible {
                                    if let Some(st) = app.try_state::<Arc<AppState>>() {
                                        live::stop_live_session(&st);
                                        hide_all_cards(app, &st);
                                    }
                                    if let Some(w) = app.get_webview_window("hud") {
                                        let _ = w.hide();
                                    }
                                } else {
                                    summon_hud_and_cmd(app, None, true);
                                }
                            }
                        }
                    })
                    .on_menu_event(move |app, ev| match ev.id.as_ref() {
                        "talk" => summon_hud_and_cmd(app, Some("toggle_live"), true),
                        "lasso" => open_lasso_picker(app, &menu_state),
                        "selection" => trigger_selection_quick(app.clone()),
                        "settings" => {
                            ensure_settings_window(app);
                        }
                        "quit" => shutdown_all_and_exit(app, menu_state.clone()),
                        _ => {}
                    });

                if let Ok(tray_icon) = Image::from_bytes(include_bytes!("../icons/32x32.png")) {
                    tray_builder = tray_builder.icon(tray_icon);
                } else if let Some(icon) = app.default_window_icon().cloned() {
                    tray_builder = tray_builder.icon(icon);
                }
                tray_builder.build(app)?;

                // Register global shortcuts (disambiguated cleanly by modifiers)
                let _ = app.global_shortcut().register("CommandOrControl+Alt+K");
                let _ = app.global_shortcut().register("CommandOrControl+Shift+K");
                let _ = app.global_shortcut().register("CommandOrControl+Shift+E");
                let _ = app.global_shortcut().register("CommandOrControl+Shift+L");
                let _ = app.global_shortcut().register("CommandOrControl+Shift+Q");

                // Start localhost HTTP MCP + Binary WebSocket Live Audio bridge (`127.0.0.1:47821`)
                let bs = setup_state.clone();
                tauri::async_runtime::spawn(async move {
                    let _ = bridge::start_bridge(bs, BRIDGE_PORT).await;
                });

                // Only pre-warm `agy` CLI daemon if the user explicitly chose Antigravity backend!
                let (onboarding_done, ai_backend) = setup_state
                    .settings
                    .lock()
                    .map(|s| (s.onboarding_complete, s.ai_backend.clone()))
                    .unwrap_or((false, "auto".into()));

                if ai_backend == "antigravity" {
                    let pw = setup_state.clone();
                    tauri::async_runtime::spawn(async move {
                        agy::prewarm_daemon(pw).await;
                    });
                }

                // Always start silent: the HUD window exists (so it can appear instantly) but stays hidden.
                if !onboarding_done {
                    ensure_settings_window(&handle);
                }
                ensure_hud_window(&handle, false, false);
                apply_wake(&handle);

                Ok(())
            })
            .invoke_handler(tauri::generate_handler![
                get_settings,
                save_settings,
                get_wake_status,
                minimize_settings_window,
                close_settings_window,
                wake_test,
                complete_onboarding,
                save_api_key,
                has_api_key,
                verify_api_key,
                preview_voice,
                open_external_url,
                get_usage,
                get_bridge_info,
                get_live_ws_url,
                detect_agy,
                connect_koko_mcp,
                reset_agy_session,
                open_settings_window,
                summon_hud,
                dismiss_hud,
                begin_lasso,
                cancel_lasso,
                finish_lasso,
                ask_koko,
                live_stop,
                get_card_slot,
                resize_card_window,
                hide_card_slot,
                get_lasso_state,
                clear_annotations,
                clear_deck,
                get_memory,
                clear_memory,
                abort_agent,
                quit_app,
            ])
            .run(tauri::generate_context!())
            .expect("error while running koko");
    }
}
