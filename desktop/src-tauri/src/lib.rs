pub mod agy;
pub mod bridge;
pub mod capture;
pub mod gemini;
pub mod keyring;
pub mod live;
pub mod memory;
pub mod state;
pub mod system_ctl;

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
    use serde_json::{json, Value};
    use std::sync::atomic::Ordering;
    use std::sync::Arc;
    use tauri::image::Image;
    use tauri::menu::{Menu, MenuItem};
    use tauri::tray::TrayIconBuilder;
    use tauri::webview::{PermissionKind, PermissionResponse};
    use tauri::window::Color;
    use tauri::{AppHandle, Emitter, Manager, State, WebviewUrl, WebviewWindowBuilder};
    use tauri_plugin_global_shortcut::{Code, GlobalShortcutExt, ShortcutState};

    #[tauri::command]
    fn get_settings(state: State<'_, Arc<AppState>>) -> AppSettings {
        state.settings.lock().map(|s| s.clone()).unwrap_or_default()
    }

    #[tauri::command]
    async fn save_settings(state: State<'_, Arc<AppState>>, settings: AppSettings) -> Result<(), String> {
        let to_save = settings.clone();
        tokio::task::spawn_blocking(move || to_save.save())
            .await
            .map_err(|e| format!("save_settings join error: {e}"))??;
        if let Ok(mut guard) = state.settings.lock() {
            *guard = settings;
        }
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
    fn set_hit_regions(state: State<'_, Arc<AppState>>, rects: Vec<HitRect>) {
        if let Ok(mut guard) = state.hit_regions.lock() {
            *guard = rects;
        }
    }

    #[tauri::command]
    fn overlay_ready(app: AppHandle) {
        if let Some(win) = app.get_webview_window("overlay") {
            let _ = win.set_background_color(Some(Color(0, 0, 0, 0)));
            let _ = win.set_ignore_cursor_events(true);
            let _ = win.show();
        }
    }

    fn shutdown_all_and_exit(app: &AppHandle, state: Arc<AppState>) {
        live::stop_live_session(&state);
        agy::shutdown_daemon_now(&state);
        app.exit(0);
    }

    #[tauri::command]
    fn quit_app(app: AppHandle, state: State<'_, Arc<AppState>>) {
        shutdown_all_and_exit(&app, state.inner().clone());
    }

    #[tauri::command]
    fn abort_agent(app: AppHandle, state: State<'_, Arc<AppState>>) {
        state.agent_abort.store(true, Ordering::SeqCst);
        let _ = app.emit("koko://overlay-cmd", json!({ "action": "abort" }));
    }

    #[tauri::command]
    fn begin_lasso(app: AppHandle) -> Result<Value, String> {
        if let Some(win) = app.get_webview_window("overlay") {
            let _ = win.set_ignore_cursor_events(false);
            let _ = win.set_focus();
        }
        Ok(json!({ "ok": true }))
    }

    #[tauri::command]
    async fn finish_lasso(
        app: AppHandle,
        state: State<'_, Arc<AppState>>,
        rect: Option<HitRect>,
    ) -> Result<LastCapture, String> {
        // HiDPI-accurate crop mapping from overlay logical CSS px -> physical screen px
        let physical_rect = rect.as_ref().map(|r| {
            if let Some(win) = app.get_webview_window("overlay") {
                let scale = win.scale_factor().unwrap_or(1.0);
                let origin = win.outer_position().unwrap_or_default();
                HitRect {
                    x: origin.x as f64 + r.x * scale,
                    y: origin.y as f64 + r.y * scale,
                    w: r.w * scale,
                    h: r.h * scale,
                }
            } else {
                r.clone()
            }
        });

        let max_w = if physical_rect.is_some() { 896 } else { 1152 };
        let quality = if physical_rect.is_some() { 76 } else { 70 };
        let enc = tokio::task::spawn_blocking(move || {
            capture::capture_screen_compact(physical_rect, max_w, quality)
        })
        .await
        .map_err(|e| format!("capture join error: {e}"))??;

        let saved = LastCapture {
            base64_jpeg: enc.base64_jpeg,
            width: enc.width,
            height: enc.height,
            dhash: enc.dhash,
            dominant_luma: enc.dominant_luma,
            crop_rect: rect,
        };
        if let Ok(mut g) = state.last_capture.lock() {
            *g = Some(saved.clone());
        }
        Ok(saved)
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
    async fn ask_koko(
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
        let api_key = keyring::get_api_key();

        let use_agy = match backend.as_str() {
            "antigravity" => true,
            "gemini" => false,
            _ => api_key.is_none(), // "auto": Gemini API if key saved, else Antigravity Quota!
        };

        if use_agy {
            return agy::ask_antigravity(
                &state,
                &req.prompt,
                req.image_base64.as_deref(),
                req.dhash.as_deref(),
                skip_capture,
            )
            .await;
        }

        let key = api_key.ok_or_else(|| "NO_KEY".to_string())?;
        gemini::ask_visual(&state, &key, req).await
    }

    #[tauri::command]
    async fn live_start(state: State<'_, Arc<AppState>>) -> Result<(), String> {
        let api_key = keyring::get_api_key().ok_or_else(|| "NO_KEY".to_string())?;
        live::start_live_session(state.inner().clone(), api_key).await
    }

    #[tauri::command]
    fn live_stop(state: State<'_, Arc<AppState>>) {
        live::stop_live_session(&state);
    }

    #[tauri::command]
    fn live_send_audio(state: State<'_, Arc<AppState>>, pcm_b64: String) {
        if let Ok(guard) = state.live_tx.lock() {
            if let Some(tx) = guard.as_ref() {
                let _ = tx.send(LiveClientMsg::AudioPcm16(pcm_b64));
            }
        }
    }

    #[tauri::command]
    fn live_send_frame_now(state: State<'_, Arc<AppState>>) {
        if let Ok(guard) = state.live_tx.lock() {
            if let Some(tx) = guard.as_ref() {
                let _ = tx.send(LiveClientMsg::ScreenFrameNow);
            }
        }
    }

    #[tauri::command]
    fn live_send_text(state: State<'_, Arc<AppState>>, text: String) {
        if let Ok(guard) = state.live_tx.lock() {
            if let Some(tx) = guard.as_ref() {
                let _ = tx.send(LiveClientMsg::Text(text));
            }
        }
    }

    #[tauri::command]
    fn clear_deck(state: State<'_, Arc<AppState>>) {
        if let Ok(mut d) = state.active_deck.lock() {
            *d = None;
        }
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

    /// Captures highlighted text from whatever Windows app is active (zero screenshot tokens!)
    /// and emits `koko://selection-quick` with the cursor's logical position so Koko glides over.
    fn trigger_selection_quick(app: AppHandle) {
        std::thread::spawn(move || {
            let (lx, ly) = {
                #[cfg(windows)]
                {
                    use windows::Win32::Foundation::POINT;
                    use windows::Win32::UI::WindowsAndMessaging::GetCursorPos;
                    let mut pt = POINT::default();
                    if unsafe { GetCursorPos(&mut pt) }.is_ok() {
                        if let Some(win) = app.get_webview_window("overlay") {
                            let scale = win.scale_factor().unwrap_or(1.0);
                            let origin = win.outer_position().unwrap_or_default();
                            (
                                ((pt.x - origin.x) as f64) / scale,
                                ((pt.y - origin.y) as f64) / scale,
                            )
                        } else {
                            (pt.x as f64, pt.y as f64)
                        }
                    } else {
                        (640.0, 380.0)
                    }
                }
                #[cfg(not(windows))]
                {
                    (640.0, 380.0)
                }
            };

            // Give the user ~80ms to finish releasing Shift+E before injecting Ctrl+C
            std::thread::sleep(std::time::Duration::from_millis(80));
            let _ = system_ctl::perform_input(&InputAction::Hotkey {
                keys: vec!["ctrl".into(), "c".into()],
            });
            std::thread::sleep(std::time::Duration::from_millis(95));
            let text = system_ctl::clipboard_read(2400).unwrap_or_default();
            let trimmed = text.trim();
            if !trimmed.is_empty() {
                let _ = app.emit(
                    "koko://selection-quick",
                    json!({ "text": trimmed, "x": lx, "y": ly }),
                );
            } else {
                // Fall back to gentle toast/focus if clipboard was empty
                let _ = app.emit(
                    "koko://selection-quick",
                    json!({ "text": "", "x": lx, "y": ly }),
                );
            }
        });
    }

    /// Zero-UI-thread-roundtrip loop on Windows handling BOTH:
    ///  1) 40Hz crisp click-through hit-testing (zero SendMessage calls!)
    ///  2) 20Hz global cursor eye-tracking (`koko://cursor`, >= 8px deadzone so WebView2 stays ice-cold)
    #[cfg(windows)]
    fn spawn_cursor_and_hit_loop(
        app: AppHandle,
        state: Arc<AppState>,
        scale: f64,
        ox: i32,
        oy: i32,
    ) {
        use windows::Win32::Foundation::POINT;
        use windows::Win32::UI::WindowsAndMessaging::GetCursorPos;

        std::thread::spawn(move || {
            let safe_scale = if scale > 0.1 { scale } else { 1.0 };
            let mut last_ignore = true;
            let mut last_cx = -9999.0f64;
            let mut last_cy = -9999.0f64;
            let mut ticks: u64 = 0;

            loop {
                std::thread::sleep(std::time::Duration::from_millis(25));
                let Some(win) = app.get_webview_window("overlay") else { continue };
                ticks = ticks.wrapping_add(1);

                let mut pt = POINT::default();
                if unsafe { GetCursorPos(&mut pt) }.is_err() {
                    continue;
                }
                let lx = ((pt.x - ox) as f64) / safe_scale;
                let ly = ((pt.y - oy) as f64) / safe_scale;

                // Broadcast global cursor at most 20Hz and only on >= 8px moves (eyes smooth-lerp at 60fps in Canvas!)
                if ticks % 2 == 0 && ((lx - last_cx).abs() >= 8.0 || (ly - last_cy).abs() >= 8.0) {
                    last_cx = lx;
                    last_cy = ly;
                    let _ = app.emit("koko://cursor", json!({ "x": lx, "y": ly }));
                }

                // Keep click-through strictly forced while Koko injects OS mouse input
                let paused = now_epoch_ms() < state.clickthrough_pause_until_ms.load(Ordering::SeqCst);
                let should_ignore = if paused {
                    true
                } else {
                    let pad = 6.0;
                    let over_hit = state
                        .hit_regions
                        .lock()
                        .map(|rects| {
                            rects.iter().any(|r| {
                                lx >= r.x - pad
                                    && lx <= r.x + r.w + pad
                                    && ly >= r.y - pad
                                    && ly <= r.y + r.h + pad
                            })
                        })
                        .unwrap_or(false);
                    !over_hit
                };

                if should_ignore != last_ignore {
                    last_ignore = should_ignore;
                    let _ = win.set_ignore_cursor_events(should_ignore);
                }
            }
        });
    }

    pub fn run() {
        std::panic::set_hook(Box::new(|info| {
            let log_path = crate::state::data_dir().join("crash.log");
            let _ = std::fs::write(&log_path, format!("koko panic: {info}\n"));
        }));

        let token = load_or_create_token();
        let state = AppState::new(token);

        let bridge_state = state.clone();
        tauri::Builder::default()
            .plugin(tauri_plugin_single_instance::init(|app, _argv, _cwd| {
                let _ = app.emit("koko://overlay-cmd", json!({ "action": "request_lasso" }));
            }))
            .plugin(
                tauri_plugin_global_shortcut::Builder::new()
                    .with_handler(|app, shortcut, event| {
                        if event.state() == ShortcutState::Pressed {
                            match shortcut.key {
                                Code::KeyQ => {
                                    if let Some(st) = app.try_state::<Arc<AppState>>() {
                                        shutdown_all_and_exit(app, st.inner().clone());
                                    } else {
                                        app.exit(0);
                                    }
                                }
                                Code::KeyL => {
                                    let _ = app.emit("koko://overlay-cmd", json!({ "action": "toggle_live" }));
                                }
                                Code::KeyE => {
                                    trigger_selection_quick(app.clone());
                                }
                                Code::Escape => {
                                    if let Some(st) = app.try_state::<Arc<AppState>>() {
                                        st.agent_abort.store(true, Ordering::SeqCst);
                                    }
                                    let _ = app.emit("koko://overlay-cmd", json!({ "action": "abort" }));
                                }
                                _ => {
                                    let _ = app.emit("koko://overlay-cmd", json!({ "action": "request_lasso" }));
                                }
                            }
                        }
                    })
                    .build(),
            )
            .manage(state.clone())
            .setup(move |app| {
                let handle = app.handle().clone();
                if let Ok(mut em) = bridge_state.emitter.lock() {
                    let h = handle.clone();
                    *em = Some(Arc::new(move |ev, payload| {
                        let _ = h.emit(ev, payload);
                    }));
                }

                // Build transparent click-through overlay programmatically so WebView2 allows mic/autoplay
                // AND receives a true 256x256 HD icon (avoiding Windows SM_CXICON 32x32 dock blur!).
                let mut builder = WebviewWindowBuilder::new(app, "overlay", WebviewUrl::App("index.html".into()))
                    .title("koko")
                    .transparent(true)
                    .decorations(false)
                    .always_on_top(true)
                    .skip_taskbar(false)
                    .resizable(false)
                    .shadow(false)
                    .visible(false)
                    .focused(false)
                    .additional_browser_args("--autoplay-policy=no-user-gesture-required")
                    .on_permission_request(|_, kind| match kind {
                        PermissionKind::Microphone | PermissionKind::Autoplay | PermissionKind::ClipboardRead => {
                            PermissionResponse::Allow
                        }
                        _ => PermissionResponse::Default,
                    });
                if let Ok(hd_icon) = Image::from_bytes(include_bytes!("../icons/icon.png")) {
                    builder = builder.icon(hd_icon)?;
                }
                let win = builder.build()?;

                let _ = win.set_background_color(Some(Color(0, 0, 0, 0)));
                if let Ok(Some(mon)) = win.primary_monitor() {
                    let work = mon.work_area();
                    let _ = win.set_position(work.position);
                    let _ = win.set_size(work.size);
                }
                let _ = win.set_ignore_cursor_events(true);

                // System Tray Menu with crisp supersampled vermilion Koko icon
                let lasso_i = MenuItem::with_id(app, "lasso", "Circle screen (Ctrl+Shift+K)", true, None::<&str>)?;
                let sel_i = MenuItem::with_id(app, "selection", "Quick explain selection (Ctrl+Shift+E)", true, None::<&str>)?;
                let live_i = MenuItem::with_id(app, "live", "Toggle Live Voice (Ctrl+Shift+L)", true, None::<&str>)?;
                let settings_i = MenuItem::with_id(app, "settings", "Settings & $80 Budget", true, None::<&str>)?;
                let toggle_act_i = MenuItem::with_id(app, "toggle_actions", "Toggle Direct Screen Actions", true, None::<&str>)?;
                let quit_i = MenuItem::with_id(app, "quit", "Quit koko (Ctrl+Shift+Q)", true, None::<&str>)?;
                let menu = Menu::with_items(app, &[&lasso_i, &sel_i, &live_i, &settings_i, &toggle_act_i, &quit_i])?;

                let menu_state = bridge_state.clone();
                let mut tray_builder = TrayIconBuilder::new()
                    .menu(&menu)
                    .show_menu_on_left_click(true)
                    .tooltip("koko — Ctrl+Shift+K Circle · Ctrl+Shift+E Selection · Ctrl+Shift+L Live · Ctrl+Shift+Q Quit")
                    .on_menu_event(move |app, ev| match ev.id.as_ref() {
                        "lasso" => {
                            let _ = app.emit("koko://overlay-cmd", json!({ "action": "request_lasso" }));
                        }
                        "selection" => {
                            trigger_selection_quick(app.clone());
                        }
                        "live" => {
                            let _ = app.emit("koko://overlay-cmd", json!({ "action": "toggle_live" }));
                        }
                        "settings" => {
                            let _ = app.emit("koko://overlay-cmd", json!({ "action": "open_settings" }));
                        }
                        "toggle_actions" => {
                            if let Ok(mut s) = menu_state.settings.lock() {
                                s.allow_agent_actions = !s.allow_agent_actions;
                                let _ = s.save();
                                let _ = app.emit("koko://settings", s.clone());
                            }
                        }
                        "quit" => {
                            shutdown_all_and_exit(app, menu_state.clone());
                        }
                        _ => {}
                    });
                if let Ok(tray_icon) = Image::from_bytes(include_bytes!("../icons/32x32.png")) {
                    tray_builder = tray_builder.icon(tray_icon);
                } else if let Some(icon) = app.default_window_icon().cloned() {
                    tray_builder = tray_builder.icon(icon);
                }
                tray_builder.build(app)?;

                // Register global shortcuts
                let _ = app.global_shortcut().register("CommandOrControl+Shift+K");
                let _ = app.global_shortcut().register("CommandOrControl+Shift+L");
                let _ = app.global_shortcut().register("CommandOrControl+Shift+E");
                let _ = app.global_shortcut().register("CommandOrControl+Shift+Q");

                // Start localhost authenticated MCP bridge
                let bs = bridge_state.clone();
                tauri::async_runtime::spawn(async move {
                    let _ = bridge::start_bridge(bs, BRIDGE_PORT).await;
                });

                // Pre-warm persistent Antigravity CLI daemon on Tauri's Tokio runtime (NEVER bare tokio::spawn in setup!)
                let prewarm_state = bridge_state.clone();
                tauri::async_runtime::spawn(async move {
                    agy::prewarm_daemon(prewarm_state).await;
                });

                // Safety watchdog: if WebView2 delays overlay_ready, reveal transparent click-through overlay anyway
                let reveal_handle = handle.clone();
                tauri::async_runtime::spawn(async move {
                    tokio::time::sleep(std::time::Duration::from_millis(1800)).await;
                    if let Some(w) = reveal_handle.get_webview_window("overlay") {
                        if !w.is_visible().unwrap_or(true) {
                            let _ = w.set_background_color(Some(Color(0, 0, 0, 0)));
                            let _ = w.set_ignore_cursor_events(true);
                            let _ = w.show();
                        }
                    }
                });

                #[cfg(windows)]
                {
                    let scale = win.scale_factor().unwrap_or(1.0);
                    let origin = win.outer_position().unwrap_or_default();
                    spawn_cursor_and_hit_loop(handle, bridge_state.clone(), scale, origin.x, origin.y);
                }

                Ok(())
            })
            .invoke_handler(tauri::generate_handler![
                get_settings,
                save_settings,
                save_api_key,
                has_api_key,
                detect_agy,
                connect_koko_mcp,
                reset_agy_session,
                get_usage,
                get_bridge_info,
                set_hit_regions,
                overlay_ready,
                quit_app,
                abort_agent,
                begin_lasso,
                finish_lasso,
                ask_koko,
                live_start,
                live_stop,
                live_send_audio,
                live_send_frame_now,
                live_send_text,
                clear_deck,
                get_memory,
                clear_memory,
            ])
            .run(tauri::generate_context!())
            .expect("error while running koko");
    }
}
