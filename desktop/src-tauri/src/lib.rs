#![recursion_limit = "256"]

pub mod agy;
pub mod bridge;
pub mod capture;
pub mod gemini;
pub mod keyring;
pub mod live;
pub mod log;
pub mod memory;
pub mod state;
pub mod system_ctl;
pub mod uia;
pub mod wake;
pub mod webview2_loader;

#[cfg(feature = "desktop")]
pub mod desktop {
    use crate::agy::{self, AgyStatus, ConnectMcpResult};
    use crate::bridge::{self, load_or_create_token};
    use crate::capture;
    use crate::gemini::{self, AskRequest, AskResponse};
    use crate::keyring;
    use crate::live::{self, LiveClientMsg};
    use crate::log;
    use crate::memory;
    use crate::state::{
        data_dir, now_epoch_ms, AppSettings, AppState, HitRect, LastCapture, TokenLedger,
        BRIDGE_PORT,
    };
    use crate::system_ctl::{self, InputAction};
    use crate::wake::{self, WakeConfig, WakeKind};
    use serde_json::{json, Value};
    use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
    use std::sync::{Arc, Mutex};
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

    /// Unified WebView2 arguments applied to EVERY window in the process.
    /// Mismatched CoreWebView2EnvironmentOptions cause ERROR_INVALID_STATE (0x8007139F)!
    const COMMON_WEBVIEW_ARGS: &str =
        "--disable-features=msWebOOUI,msPdfOOUI,msSmartScreenProtection --autoplay-policy=no-user-gesture-required";

    static WAKE_TEST: AtomicBool = AtomicBool::new(false);
    static LAST_TRAY_CLICK_MS: AtomicU64 = AtomicU64::new(0);
    static WIN_BUILD_LOCK: Mutex<()> = Mutex::new(());

    const WIZARD_W: f64 = 840.0;
    const WIZARD_H: f64 = 560.0;
    const SETTINGS_W: f64 = 540.0;
    const SETTINGS_H: f64 = 680.0;
    const HUD_COLLAPSED_W: f64 = 164.0;
    const HUD_COLLAPSED_H: f64 = 60.0;
    const HUD_COMPACT_TIGHT_H: f64 = 100.0;
    const HUD_W: f64 = 476.0;
    const HUD_H: f64 = 196.0;
    const HUD_EXPANDED_W: f64 = 524.0;
    const HUD_EXPANDED_H: f64 = 460.0;
    const CARD_W: f64 = 336.0;
    const CARD_DEFAULT_H: f64 = 220.0;
    const CARD_GAP: f64 = 14.0;

    fn hud_dims_for(mode: &str, height_opt: Option<f64>) -> (f64, f64) {
        match mode {
            "collapsed" => (HUD_COLLAPSED_W, HUD_COLLAPSED_H),
            "expanded" => (
                HUD_EXPANDED_W,
                height_opt
                    .filter(|h| h.is_finite())
                    .map(|h| h.clamp(220.0, HUD_EXPANDED_H))
                    .unwrap_or(HUD_EXPANDED_H),
            ),
            _ => (
                HUD_W,
                height_opt
                    .filter(|h| h.is_finite())
                    .map(|h| h.clamp(92.0, HUD_H))
                    .unwrap_or(HUD_COMPACT_TIGHT_H),
            ),
        }
    }

    fn hd_icon() -> Option<Image<'static>> {
        Image::from_bytes(include_bytes!("../icons/icon.png")).ok()
    }

    fn webview_data_dir() -> std::path::PathBuf {
        let dir = data_dir().join("webview2");
        let _ = std::fs::create_dir_all(&dir);
        dir
    }

    fn apply_common_webview_opts<'a, R: tauri::Runtime, M: Manager<R>>(
        builder: WebviewWindowBuilder<'a, R, M>,
    ) -> WebviewWindowBuilder<'a, R, M> {
        builder
            .data_directory(webview_data_dir())
            .additional_browser_args(COMMON_WEBVIEW_ARGS)
            .on_permission_request(|_, kind| match kind {
                PermissionKind::Microphone
                | PermissionKind::Autoplay
                | PermissionKind::ClipboardRead => PermissionResponse::Allow,
                _ => PermissionResponse::Default,
            })
    }

    fn build_window_logged<'a, R: tauri::Runtime, M: Manager<R>>(
        builder: WebviewWindowBuilder<'a, R, M>,
        label: &str,
    ) -> Option<WebviewWindow<R>> {
        let builder = apply_common_webview_opts(builder);
        let builder = match hd_icon() {
            Some(icon) => match builder.icon(icon) {
                Ok(b) => b,
                Err(e) => {
                    log::err("win", format!("icon failed for {label}: {e}"));
                    return None;
                }
            },
            None => builder,
        };
        match builder.build() {
            Ok(win) => Some(win),
            Err(e) => {
                log::err("win", format!("failed building {label} window: {e}"));
                None
            }
        }
    }

    /// Returns `(x, y, w, h, scale)` in logical coords for the monitor currently containing the cursor.
    fn active_monitor_work_area(app: &AppHandle) -> (f64, f64, f64, f64, f64) {
        if let Some((cx, cy)) = system_ctl::get_cursor_pos() {
            if let Ok(monitors) = app.available_monitors() {
                for mon in monitors {
                    let pos = mon.position();
                    let sz = mon.size();
                    if cx >= pos.x
                        && cx < pos.x + sz.width as i32
                        && cy >= pos.y
                        && cy < pos.y + sz.height as i32
                    {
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
                }
            }
        }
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

    /// Returns `(pos_x, pos_y, width, height, scale)` in PHYSICAL pixels for the FULL monitor
    /// containing the cursor (INCLUDING the taskbar!) so the annotation overlay matches BitBlt 1:1.
    fn active_monitor_full_rect(app: &AppHandle) -> (i32, i32, u32, u32, f64) {
        if let Some((cx, cy)) = system_ctl::get_cursor_pos() {
            if let Ok(monitors) = app.available_monitors() {
                for mon in monitors {
                    let pos = mon.position();
                    let sz = mon.size();
                    if cx >= pos.x
                        && cx < pos.x + sz.width as i32
                        && cy >= pos.y
                        && cy < pos.y + sz.height as i32
                    {
                        return (pos.x, pos.y, sz.width, sz.height, mon.scale_factor().max(0.5));
                    }
                }
            }
        }
        if let Ok(Some(mon)) = app.primary_monitor() {
            let pos = mon.position();
            let sz = mon.size();
            return (pos.x, pos.y, sz.width, sz.height, mon.scale_factor().max(0.5));
        }
        (0, 0, 1280, 800, 1.0)
    }

    /// Excludes Koko's own overlay windows from GDI BitBlt / desktop capture so Koko NEVER
    /// photographs its own HUD, cards, or SVG arrows and gets confused by them.
    fn apply_exclude_from_capture(win: &WebviewWindow) {
        #[cfg(windows)]
        {
            use std::ffi::c_void;
            use windows::Win32::Foundation::HWND;
            use windows::Win32::UI::WindowsAndMessaging::{
                SetWindowDisplayAffinity, WDA_EXCLUDEFROMCAPTURE,
            };
            if let Ok(raw) = win.hwnd() {
                let hwnd = HWND(raw.0 as *mut c_void);
                let _ = unsafe { SetWindowDisplayAffinity(hwnd, WDA_EXCLUDEFROMCAPTURE) };
            }
        }
        #[cfg(not(windows))]
        {
            let _ = win;
        }
    }

    fn set_hud_rect_no_activate(win: &WebviewWindow, x: f64, y: f64, w: f64, h: f64) {
        #[cfg(windows)]
        {
            use std::ffi::c_void;
            use windows::Win32::Foundation::HWND;
            use windows::Win32::UI::WindowsAndMessaging::{
                SetWindowPos, SWP_NOACTIVATE, SWP_NOZORDER,
            };
            let scale = win.scale_factor().unwrap_or(1.0).max(0.5);
            if let Ok(raw) = win.hwnd() {
                let hwnd = HWND(raw.0 as *mut c_void);
                let _ = unsafe {
                    SetWindowPos(
                        hwnd,
                        HWND::default(),
                        (x * scale).round() as i32,
                        (y * scale).round() as i32,
                        (w * scale).round() as i32,
                        (h * scale).round() as i32,
                        SWP_NOACTIVATE | SWP_NOZORDER,
                    )
                };
                return;
            }
        }
        let _ = win.set_position(LogicalPosition::new(x, y));
        let _ = win.set_size(LogicalSize::new(w, h));
    }

    /// Cloaks Koko overlays during OS automation WITHOUT calling `hud.hide()` (keeps Live WebAudio alive).
    fn enter_action_stealth_sync(app: &AppHandle) {
        if let Some(win) = app.get_webview_window("hud") {
            let _ = win.set_ignore_cursor_events(true);
            let _ = win.emit("koko://stealth", json!({ "active": true }));
        }
        for slot in 0..3 {
            if let Some(card) = app.get_webview_window(&format!("card-{slot}")) {
                let _ = card.hide();
            }
        }
    }

    /// Restores Koko HUD as the compact non-intrusive Orb without stealing keyboard focus.
    fn exit_action_stealth_sync(app: &AppHandle, state: &Arc<AppState>, restore_mode: &str) {
        if let Some(win) = app.get_webview_window("hud") {
            let _ = win.set_ignore_cursor_events(false);
            let (new_w, new_h) = hud_dims_for(restore_mode, None);
            let (wx, wy, ww, wh, fallback_scale) = active_monitor_work_area(app);
            let scale = win.scale_factor().unwrap_or(fallback_scale).max(0.5);
            let (anchor_cx, anchor_bottom) = match (win.outer_position(), win.outer_size()) {
                (Ok(pos), Ok(sz)) => (
                    pos.x as f64 / scale + (sz.width as f64 / scale) * 0.5,
                    pos.y as f64 / scale + (sz.height as f64 / scale),
                ),
                _ => (wx + ww * 0.5, wy + wh - 14.0),
            };
            let min_x = wx + 10.0;
            let max_x = (wx + ww - new_w - 10.0).max(min_x);
            let min_y = wy + 10.0;
            let max_y = (wy + wh - new_h - 10.0).max(min_y);
            let x = (anchor_cx - new_w * 0.5).clamp(min_x, max_x);
            let y = (anchor_bottom - new_h).clamp(min_y, max_y);
            if let Ok(mut hh) = state.hud_height.lock() {
                *hh = new_h;
            }
            set_hud_rect_no_activate(&win, x, y, new_w, new_h);
            let _ = win.emit(
                "koko://stealth",
                json!({ "active": false, "mode": restore_mode }),
            );
        }
        let has_cards = state
            .active_deck
            .lock()
            .ok()
            .and_then(|g| g.as_ref().and_then(|d| d["cards"].as_array().map(|a| a.len().min(3))))
            .unwrap_or(0);
        for slot in 0..has_cards {
            if let Some(card) = app.get_webview_window(&format!("card-{slot}")) {
                let _ = card.show();
            }
        }
    }

    fn settings_dims_for(wizard: bool) -> (f64, f64) {
        if wizard {
            (WIZARD_W, WIZARD_H)
        } else {
            (SETTINGS_W, SETTINGS_H)
        }
    }

    fn attach_settings_close_handler(win: &WebviewWindow, app: &AppHandle) {
        let hide_handle = win.clone();
        let app_c = app.clone();
        win.on_window_event(move |ev| {
            if let WindowEvent::CloseRequested { api, .. } = ev {
                let done = app_c
                    .try_state::<Arc<AppState>>()
                    .and_then(|s| s.settings.lock().ok().map(|g| g.onboarding_complete))
                    .unwrap_or(false);
                if done {
                    api.prevent_close();
                    let _ = hide_handle.hide();
                } else {
                    api.prevent_close();
                    if let Some(st) = app_c.try_state::<Arc<AppState>>() {
                        shutdown_all_and_exit(&app_c, st.inner().clone());
                    } else {
                        app_c.exit(0);
                    }
                }
            }
        });
    }

    #[cfg(windows)]
    fn apply_win32_settings_chrome(win: &WebviewWindow, wizard: bool) {
        use std::ffi::c_void;
        use windows::Win32::Foundation::{BOOL, HWND};
        use windows::Win32::Graphics::Dwm::{DwmSetWindowAttribute, DWMWINDOWATTRIBUTE};

        let _ = win.set_background_color(Some(if wizard {
            Color(247, 243, 234, 255)
        } else {
            Color(14, 14, 17, 255)
        }));

        if let Ok(raw) = win.hwnd() {
            let hwnd = HWND(raw.0 as *mut c_void);
            let dark = BOOL(1); // Always dark non-client frame so Windows never paints a white border
            let corner_pref: u32 = 2; // DWMWCP_ROUND
            let border_color: u32 = 0xFFFFFFFE; // DWMWA_COLOR_NONE
            let caption_color: u32 = if wizard { 0x00EAF3F7 } else { 0x00110E0E }; // 0x00BBGGRR
            unsafe {
                let _ = DwmSetWindowAttribute(
                    hwnd,
                    DWMWINDOWATTRIBUTE(20), // DWMWA_USE_IMMERSIVE_DARK_MODE
                    &dark as *const _ as *const c_void,
                    std::mem::size_of::<BOOL>() as u32,
                );
                let _ = DwmSetWindowAttribute(
                    hwnd,
                    DWMWINDOWATTRIBUTE(33), // DWMWA_WINDOW_CORNER_PREFERENCE
                    &corner_pref as *const _ as *const c_void,
                    std::mem::size_of::<u32>() as u32,
                );
                let _ = DwmSetWindowAttribute(
                    hwnd,
                    DWMWINDOWATTRIBUTE(34), // DWMWA_BORDER_COLOR
                    &border_color as *const _ as *const c_void,
                    std::mem::size_of::<u32>() as u32,
                );
                let _ = DwmSetWindowAttribute(
                    hwnd,
                    DWMWINDOWATTRIBUTE(35), // DWMWA_CAPTION_COLOR
                    &caption_color as *const _ as *const c_void,
                    std::mem::size_of::<u32>() as u32,
                );
            }
        }
    }

    #[cfg(not(windows))]
    fn apply_win32_settings_chrome(win: &WebviewWindow, wizard: bool) {
        let _ = win.set_background_color(Some(if wizard {
            Color(247, 243, 234, 255)
        } else {
            Color(14, 14, 17, 255)
        }));
    }

    fn build_settings_window_sync(
        app: &AppHandle,
        wizard: bool,
        visible: bool,
        post_install: bool,
    ) -> Option<WebviewWindow> {
        let _guard = WIN_BUILD_LOCK.lock().ok();
        if let Some(win) = app.get_webview_window("settings") {
            return Some(win);
        }
        let (sw, sh) = settings_dims_for(wizard);
        let url = if post_install && !wizard {
            "index.html#settings?post_install=1"
        } else {
            "index.html#settings"
        };
        let bg = if wizard {
            Color(247, 243, 234, 255)
        } else {
            Color(14, 14, 17, 255)
        };
        let builder = WebviewWindowBuilder::new(app, "settings", WebviewUrl::App(url.into()))
            .title("koko settings")
            .inner_size(sw, sh)
            .resizable(false)
            .maximizable(false)
            .transparent(false)
            .decorations(false)
            .shadow(true)
            .center()
            .visible(visible)
            .focused(visible)
            .background_color(bg);
        let win = build_window_logged(builder, "settings")?;
        apply_win32_settings_chrome(&win, wizard);
        attach_settings_close_handler(&win, app);
        if visible {
            let _ = win.unminimize();
            let _ = win.show();
            let _ = win.set_focus();
        }
        log::info(
            "win",
            format!("created settings window ({sw}x{sh}, visible={visible}, post_install={post_install})"),
        );
        Some(win)
    }

    fn show_settings_window_existing(app: &AppHandle, wizard: bool) -> bool {
        let Some(win) = app.get_webview_window("settings") else {
            return false;
        };
        let (sw, sh) = settings_dims_for(wizard);
        apply_win32_settings_chrome(&win, wizard);
        // Show first, then resize + center so WebView2 always receives WM_SIZE repaint on Windows.
        let _ = win.unminimize();
        let _ = win.show();
        let _ = win.set_size(LogicalSize::new(sw, sh));
        let _ = win.center();
        let _ = win.set_focus();
        let _ = win.emit("koko://settings-mode", json!({ "wizard": wizard }));
        true
    }

    /// Always safe to call from async commands or spawned tasks — NEVER blocks Win32 UI callbacks.
    async fn open_settings_safe(app: AppHandle, force_wizard: Option<bool>) {
        let wizard = match force_wizard {
            Some(w) => w,
            None => app
                .try_state::<Arc<AppState>>()
                .and_then(|s| s.settings.lock().ok().map(|g| !g.onboarding_complete))
                .unwrap_or(false),
        };
        if show_settings_window_existing(&app, wizard) {
            return;
        }
        let app_c = app.clone();
        let _ = tokio::task::spawn_blocking(move || {
            if let Some(win) = build_settings_window_sync(&app_c, wizard, true, false) {
                let _ = win.show();
                let _ = win.set_focus();
                let _ = win.emit("koko://settings-mode", json!({ "wizard": wizard }));
            }
        })
        .await;
    }

    fn position_hud_bottom_center(app: &AppHandle, win: &WebviewWindow) {
        let (wx, wy, ww, wh, _scale) = active_monitor_work_area(app);
        let x = wx + (ww - HUD_W) * 0.5;
        let y = wy + wh - HUD_COMPACT_TIGHT_H - 14.0;
        let _ = win.set_position(LogicalPosition::new(x, y));
        let _ = win.set_size(LogicalSize::new(HUD_W, HUD_COMPACT_TIGHT_H));
        if let Some(st) = app.try_state::<Arc<AppState>>() {
            if let Ok(mut hh) = st.hud_height.lock() {
                *hh = HUD_COMPACT_TIGHT_H;
            }
        }
    }

    fn build_hud_window_sync(app: &AppHandle, show_now: bool, focus: bool) -> Option<WebviewWindow> {
        let _guard = WIN_BUILD_LOCK.lock().ok();
        if let Some(win) = app.get_webview_window("hud") {
            return Some(win);
        }
        let (wx, wy, ww, wh, _scale) = active_monitor_work_area(app);
        let x = wx + (ww - HUD_W) * 0.5;
        let y = wy + wh - HUD_COMPACT_TIGHT_H - 14.0;

        let builder = WebviewWindowBuilder::new(
            app,
            "hud",
            WebviewUrl::App("index.html#hud".into()),
        )
        .title("koko")
        .inner_size(HUD_W, HUD_COMPACT_TIGHT_H)
        .position(x, y)
        .transparent(true)
        .decorations(false)
        .always_on_top(true)
        .skip_taskbar(true)
        .resizable(false)
        .shadow(false)
        .visible(show_now)
        .focused(show_now && focus);
        let win = build_window_logged(builder, "hud")?;
        let _ = win.set_background_color(Some(Color(0, 0, 0, 0)));
        apply_exclude_from_capture(&win);
        log::info("win", format!("created hud window (visible={show_now})"));
        Some(win)
    }

    async fn summon_hud_safe(app: AppHandle, cmd: Option<String>, focus: bool) {
        let win = if let Some(existing) = app.get_webview_window("hud") {
            let was_visible = existing.is_visible().unwrap_or(false);
            if !was_visible {
                position_hud_bottom_center(&app, &existing);
                let _ = existing.emit("koko://hud-shown", json!({}));
            }
            let _ = existing.set_background_color(Some(Color(0, 0, 0, 0)));
            let _ = existing.set_ignore_cursor_events(false);
            let _ = existing.emit("koko://stealth", json!({ "active": false }));
            let _ = existing.show();
            if focus {
                let _ = existing.set_focus();
            }
            Some(existing)
        } else {
            let app_c = app.clone();
            tokio::task::spawn_blocking(move || build_hud_window_sync(&app_c, true, focus))
                .await
                .ok()
                .flatten()
        };
        if let (Some(w), Some(action)) = (win, cmd) {
            let _ = w.emit("koko://hud-cmd", json!({ "action": action }));
        }
    }

    /// Computes non-overlapping spatial positions for visible cards. Cards with `anchor_x`/`anchor_y`
    /// (0..1000) sit beside the referenced screen point; unanchored cards stay cleanly in a 2-column
    /// margin avoiding the bottom-center HUD and any active screen annotation targets.
    fn compute_card_positions(app: &AppHandle, state: &AppState) -> [(f64, f64); 3] {
        let (wx, wy, ww, wh, _scale) = active_monitor_work_area(app);
        let heights = state.card_heights.lock().map(|h| *h).unwrap_or([CARD_DEFAULT_H; 3]);
        let hud_h = state.hud_height.lock().map(|h| *h).unwrap_or(HUD_COMPACT_TIGHT_H);
        let hud_w = HUD_EXPANDED_W.max(HUD_W);
        let hud_top = wy + wh - hud_h - 24.0;
        let hud_left = wx + (ww - hud_w) * 0.5;
        let hud_right = hud_left + hud_w;

        let anchors: [Option<(f64, f64)>; 3] = state
            .active_deck
            .lock()
            .ok()
            .and_then(|g| g.clone())
            .and_then(|d| d["cards"].as_array().cloned())
            .map(|cards| {
                let mut arr = [None; 3];
                for (i, c) in cards.iter().take(3).enumerate() {
                    if let (Some(ax), Some(ay)) = (c["anchor_x"].as_f64(), c["anchor_y"].as_f64()) {
                        if ax.is_finite() && ay.is_finite() {
                            arr[i] = Some((ax.clamp(0.0, 1000.0), ay.clamp(0.0, 1000.0)));
                        }
                    }
                }
                arr
            })
            .unwrap_or([None; 3]);

        // Treat active annotation target coordinates as small exclusion boxes so cards don't cover pointers
        let mut obstacles: Vec<(f64, f64, f64, f64)> = state
            .annotations
            .lock()
            .ok()
            .and_then(|g| g.clone())
            .and_then(|v| v["items"].as_array().cloned())
            .map(|items| {
                items
                    .iter()
                    .filter_map(|it| {
                        let nx = it["x"].as_f64()?;
                        let ny = it["y"].as_f64()?;
                        let ax = wx + (nx.clamp(0.0, 1000.0) / 1000.0) * ww;
                        let ay = wy + (ny.clamp(0.0, 1000.0) / 1000.0) * wh;
                        Some((ax - 32.0, ay - 32.0, 64.0, 64.0))
                    })
                    .collect()
            })
            .unwrap_or_default();

        let top_pad = wy + 20.0;
        let bottom_limit = wy + wh - 20.0;
        let min_x = wx + 18.0;
        let max_x = (wx + ww - CARD_W - 18.0).max(min_x);
        let col0_x = max_x;
        let col1_x = min_x;

        let overlaps_rect = |x: f64, y: f64, w: f64, h: f64, r: (f64, f64, f64, f64)| -> bool {
            x < (r.0 + r.2 + CARD_GAP)
                && (x + w + CARD_GAP) > r.0
                && y < (r.1 + r.3 + CARD_GAP)
                && (y + h + CARD_GAP) > r.1
        };

        let mut coords = [(col0_x, top_pad); 3];
        let mut placed: Vec<(f64, f64, f64, f64)> = std::mem::take(&mut obstacles);
        let mut col = 0usize;
        let mut y = top_pad;

        for slot in 0..3 {
            let h = heights[slot].clamp(110.0, 440.0);
            let max_y = (bottom_limit - h).max(top_pad);

            if let Some((nax, nay)) = anchors[slot] {
                let ax = wx + (nax / 1000.0) * ww;
                let ay = wy + (nay / 1000.0) * wh;
                let right_x = (ax + 48.0).clamp(min_x, max_x);
                let left_x = (ax - CARD_W - 48.0).clamp(min_x, max_x);
                let prefer_right = (ax + 48.0 + CARD_W) <= (wx + ww - 18.0);
                let base_y = (ay - h * 0.5).clamp(top_pad, max_y);
                let candidates = [
                    (if prefer_right { right_x } else { left_x }, base_y),
                    (if prefer_right { left_x } else { right_x }, base_y),
                    (if prefer_right { right_x } else { left_x }, (base_y - 120.0).clamp(top_pad, max_y)),
                    (if prefer_right { right_x } else { left_x }, (base_y + 120.0).clamp(top_pad, max_y)),
                    (col0_x, top_pad),
                    (col1_x, top_pad),
                ];
                let hud_rect = (hud_left, hud_top, hud_w, hud_h + 24.0);
                let chosen = candidates
                    .iter()
                    .copied()
                    .find(|&(cx, cy)| {
                        !overlaps_rect(cx, cy, CARD_W, h, hud_rect)
                            && placed.iter().all(|&p| !overlaps_rect(cx, cy, CARD_W, h, p))
                    })
                    .unwrap_or((col0_x, base_y));
                coords[slot] = chosen;
                placed.push((chosen.0, chosen.1, CARD_W, h));
                continue;
            }

            let cur_x = if col == 0 { col0_x } else { col1_x };
            let hits_hud = cur_x < hud_right && (cur_x + CARD_W) > hud_left && (y + h) > hud_top;
            let overflows_bottom = (y + h) > bottom_limit;

            if slot > 0
                && (overflows_bottom || hits_hud)
                && col == 0
                && col0_x >= (col1_x + CARD_W + CARD_GAP)
            {
                col = 1;
                y = top_pad;
            }
            let final_x = if col == 0 { col0_x } else { col1_x };
            let mut final_y = y.min(max_y);
            // Bump down past any already-placed anchored card or annotation target in the same column
            for _ in 0..5 {
                if let Some(&p) = placed.iter().find(|&&p| overlaps_rect(final_x, final_y, CARD_W, h, p)) {
                    let next_y = p.1 + p.3 + CARD_GAP;
                    if next_y + h <= bottom_limit {
                        final_y = next_y;
                    } else if col == 0 && col0_x >= (col1_x + CARD_W + CARD_GAP) {
                        col = 1;
                        break;
                    } else {
                        break;
                    }
                } else {
                    break;
                }
            }
            let fx = if col == 0 { col0_x } else { col1_x };
            coords[slot] = (fx, final_y.clamp(top_pad, max_y));
            placed.push((coords[slot].0, coords[slot].1, CARD_W, h));
            y = coords[slot].1 + h + CARD_GAP;
        }
        coords
    }

    fn collect_koko_avoid_boxes(app: &AppHandle, state: &AppState) -> Vec<[i32; 4]> {
        let (mx, my, mw, mh, _scale) = active_monitor_full_rect(app);
        let mw_f = mw.max(1) as f64;
        let mh_f = mh.max(1) as f64;
        let stealth_on = state.stealth_depth.load(Ordering::SeqCst) > 0;
        let mut boxes = Vec::new();
        for label in ["hud", "card-0", "card-1", "card-2"] {
            if label == "hud" && stealth_on {
                continue;
            }
            let Some(win) = app.get_webview_window(label) else { continue };
            if !win.is_visible().unwrap_or(false) {
                continue;
            }
            if let (Ok(pos), Ok(sz)) = (win.outer_position(), win.outer_size()) {
                let x = ((pos.x - mx) as f64 / mw_f * 1000.0).round() as i32;
                let y = ((pos.y - my) as f64 / mh_f * 1000.0).round() as i32;
                let w = (sz.width as f64 / mw_f * 1000.0).round() as i32;
                let h = (sz.height as f64 / mh_f * 1000.0).round() as i32;
                let bx = x.clamp(0, 995);
                let by = y.clamp(0, 995);
                let bw = w.clamp(0, 1000 - bx);
                let bh = h.clamp(0, 1000 - by);
                if bw > 0 && bh > 0 {
                    boxes.push([bx, by, bw, bh]);
                }
            }
        }
        boxes
    }

    fn emit_annotations_avoid(app: &AppHandle, state: &AppState) {
        if let Some(lasso) = app.get_webview_window("lasso") {
            let avoid = collect_koko_avoid_boxes(app, state);
            let _ = lasso.emit("koko://annotations-avoid", json!({ "avoid_boxes": avoid }));
        }
    }

    fn reflow_cards(app: &AppHandle, state: &AppState) {
        let coords = compute_card_positions(app, state);
        for slot in 0..3 {
            if let Some(win) = app.get_webview_window(&format!("card-{slot}")) {
                if win.is_visible().unwrap_or(false) {
                    let (cx, cy) = coords[slot];
                    let _ = win.set_position(LogicalPosition::new(cx, cy));
                }
            }
        }
        emit_annotations_avoid(app, state);
    }

    async fn show_deck_windows_safe(app: AppHandle, state: Arc<AppState>, deck: Value) {
        let deck = system_ctl::normalize_deck(deck);
        let cards = deck["cards"].as_array().cloned().unwrap_or_default();
        let total = cards.len().min(3);
        let deck_id = deck["id"]
            .as_str()
            .map(|s| s.to_string())
            .unwrap_or_else(|| uuid::Uuid::new_v4().to_string());
        let topic = deck["topic"].as_str().unwrap_or("Visual Note").to_string();
        let checked = deck["checked_by_code"].as_bool().unwrap_or(false);
        let source = deck["source"].as_str().unwrap_or("gemini").to_string();

        if let Ok(mut d) = state.active_deck.lock() {
            *d = Some(deck.clone());
        }
        if let Ok(mut h) = state.card_heights.lock() {
            *h = [CARD_DEFAULT_H; 3];
        }
        let coords = compute_card_positions(&app, &state);

        for slot in 0..3 {
            let label = format!("card-{slot}");
            if slot < total {
                let (cx, cy) = coords[slot];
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
                    Some(existing)
                } else {
                    let app_c = app.clone();
                    let label_c = label.clone();
                    tokio::task::spawn_blocking(move || {
                        let _guard = WIN_BUILD_LOCK.lock().ok();
                        if let Some(w) = app_c.get_webview_window(&label_c) {
                            return Some(w);
                        }
                        let url = format!("index.html#card?slot={slot}");
                        let builder = WebviewWindowBuilder::new(
                            &app_c,
                            &label_c,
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
                        let w = build_window_logged(builder, &label_c)?;
                        let _ = w.set_background_color(Some(Color(0, 0, 0, 0)));
                        apply_exclude_from_capture(&w);
                        Some(w)
                    })
                    .await
                    .ok()
                    .flatten()
                };
                if let Some(w) = win {
                    let _ = w.set_background_color(Some(Color(0, 0, 0, 0)));
                    let _ = w.set_always_on_top(true);
                    let _ = w.emit("koko://card-data", payload);
                    let _ = w.show();
                }
            } else if let Some(existing) = app.get_webview_window(&label) {
                let _ = existing.hide();
            }
        }
        reflow_cards(&app, &state);
        let _ = app.emit(
            "koko://deck-meta",
            json!({ "count": total, "topic": topic, "visible": total > 0 }),
        );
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
        let _ = app.emit(
            "koko://deck-meta",
            json!({ "count": 0, "topic": "", "visible": false }),
        );
    }

    fn fit_lasso_to_active_monitor(app: &AppHandle, win: &WebviewWindow) {
        // FULL monitor bounds (including taskbar!) so 0..1000 annotation coordinates align 1:1 with BitBlt & UIA.
        let (mx, my, mw, mh, _scale) = active_monitor_full_rect(app);
        let _ = win.set_position(PhysicalPosition::new(mx, my));
        let _ = win.set_size(PhysicalSize::new(mw, mh));
    }

    async fn ensure_lasso_window_safe(app: AppHandle) -> Option<WebviewWindow> {
        if let Some(win) = app.get_webview_window("lasso") {
            fit_lasso_to_active_monitor(&app, &win);
            return Some(win);
        }
        let app_c = app.clone();
        tokio::task::spawn_blocking(move || {
            let _guard = WIN_BUILD_LOCK.lock().ok();
            if let Some(w) = app_c.get_webview_window("lasso") {
                fit_lasso_to_active_monitor(&app_c, &w);
                return Some(w);
            }
            let builder = WebviewWindowBuilder::new(
                &app_c,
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
            let win = build_window_logged(builder, "lasso")?;
            let _ = win.set_background_color(Some(Color(0, 0, 0, 0)));
            apply_exclude_from_capture(&win);
            fit_lasso_to_active_monitor(&app_c, &win);
            Some(win)
        })
        .await
        .ok()
        .flatten()
    }

    async fn open_lasso_picker_safe(app: AppHandle, state: Arc<AppState>) {
        if let Ok(mut m) = state.lasso_mode.lock() {
            *m = "lasso".into();
        }
        if let Some(win) = ensure_lasso_window_safe(app).await {
            let _ = win.set_ignore_cursor_events(false);
            let _ = win.emit("koko://lasso-mode", json!({ "mode": "lasso" }));
            let _ = win.show();
            let _ = win.set_focus();
        }
    }

    async fn show_annotation_layer_safe(app: AppHandle, state: Arc<AppState>, mut payload: Value) {
        let ttl_sec = payload["ttl_sec"].as_u64().unwrap_or(12).clamp(2, 60);
        let batch_id = payload["batch_id"].as_u64().unwrap_or_else(now_epoch_ms);
        if let Ok(mut m) = state.lasso_mode.lock() {
            *m = "annotate".into();
        }
        let avoid = collect_koko_avoid_boxes(&app, &state);
        if let Some(obj) = payload.as_object_mut() {
            obj.insert("avoid_boxes".into(), json!(avoid));
        }
        if let Some(win) = ensure_lasso_window_safe(app.clone()).await {
            let _ = win.set_ignore_cursor_events(true);
            let _ = win.emit("koko://lasso-mode", json!({ "mode": "annotate" }));
            let _ = win.emit("koko://annotations", payload);
            let _ = win.show();
        }
        tokio::time::sleep(std::time::Duration::from_secs(ttl_sec)).await;
        let same_batch = state
            .annotations
            .lock()
            .ok()
            .and_then(|g| g.as_ref().and_then(|v| v["batch_id"].as_u64()))
            == Some(batch_id);
        let in_annotate = state
            .lasso_mode
            .lock()
            .map(|m| *m == "annotate")
            .unwrap_or(false);
        if same_batch && in_annotate {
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
    }

    fn emit_wake_status(app: &AppHandle, st: &wake::WakeStatus) {
        let _ = app.emit("koko://wake-status", st);
    }

    /// Starts, restarts (if mic/sensitivity changed), or stops the offline Zipformer wake engine.
    fn apply_wake(app: &AppHandle) {
        let Some(state) = app.try_state::<Arc<AppState>>() else {
            return;
        };
        let (enabled, allow_solo, done, mic_device, sensitivity) = state
            .settings
            .lock()
            .map(|s| {
                (
                    s.wake_word_enabled,
                    s.wake_allow_solo,
                    s.onboarding_complete,
                    s.mic_device.clone(),
                    s.wake_sensitivity.clone(),
                )
            })
            .unwrap_or((false, true, false, String::new(), "balanced".into()));
        let desired = WAKE_TEST.load(Ordering::SeqCst) || (enabled && done);
        let cfg = WakeConfig {
            mic_device,
            sensitivity,
            allow_solo,
        };
        let status_app = app.clone();
        let status_cb: Arc<dyn Fn(&wake::WakeStatus) + Send + Sync> =
            Arc::new(move |st| emit_wake_status(&status_app, st));
        if !desired {
            wake::shutdown(&*status_cb);
            return;
        }
        if wake::is_running_with(&cfg) {
            return;
        }
        let a = app.clone();
        let heard: Arc<dyn Fn(wake::Detection) + Send + Sync> = Arc::new(move |det| {
            let _ = a.emit(
                "koko://wake-heard",
                json!({
                    "kind": match det.kind { WakeKind::Start => "start", WakeKind::Stop => "stop" },
                    "text": det.phrase,
                    "score": det.score,
                }),
            );
            let Some(st) = a.try_state::<Arc<AppState>>() else {
                return;
            };
            if WAKE_TEST.load(Ordering::SeqCst) {
                return;
            }
            let done = st.settings.lock().map(|g| g.onboarding_complete).unwrap_or(false);
            if !done {
                return;
            }
            let live_on = st.live_tx.lock().map(|g| g.is_some()).unwrap_or(false);
            let app_spawn = a.clone();
            match det.kind {
                WakeKind::Start if !live_on => {
                    tauri::async_runtime::spawn(async move {
                        summon_hud_safe(app_spawn, Some("wake".into()), true).await;
                    });
                }
                WakeKind::Stop if live_on => {
                    tauri::async_runtime::spawn(async move {
                        if let Some(w) = app_spawn.get_webview_window("hud") {
                            let _ = w.emit("koko://hud-cmd", json!({ "action": "dismiss" }));
                        }
                    });
                }
                _ => {}
            }
        });
        let lvl_app = app.clone();
        let on_level: Arc<dyn Fn(f32) + Send + Sync> = Arc::new(move |lvl| {
            let _ = lvl_app.emit("koko://wake-level", json!({ "level": lvl }));
        });
        wake::start(cfg, heard, status_cb, on_level);
    }

    /// Single zero-idle-CPU global cursor gaze emitter (sleeps 180ms when hidden, 50ms when visible).
    fn spawn_cursor_gaze_thread(app: AppHandle) {
        std::thread::Builder::new()
            .name("koko-gaze".into())
            .spawn(move || {
                let mut last_x = -9999i32;
                let mut last_y = -9999i32;
                loop {
                    if let Some(st) = app.try_state::<Arc<AppState>>() {
                        system_ctl::update_last_external_window(&st);
                    }
                    let hud_vis = app
                        .get_webview_window("hud")
                        .and_then(|w| w.is_visible().ok())
                        .unwrap_or(false);
                    let set_vis = app
                        .get_webview_window("settings")
                        .and_then(|w| w.is_visible().ok())
                        .unwrap_or(false);
                    if !hud_vis && !set_vis {
                        std::thread::sleep(std::time::Duration::from_millis(180));
                        continue;
                    }
                    if let Some((cx, cy)) = system_ctl::get_cursor_pos() {
                        if (cx - last_x).abs() > 3 || (cy - last_y).abs() > 3 {
                            last_x = cx;
                            last_y = cy;
                            if hud_vis {
                                if let Some(w) = app.get_webview_window("hud") {
                                    let scale = w.scale_factor().unwrap_or(1.0).max(0.5);
                                    if let Ok(pos) = w.outer_position() {
                                        let lx = (cx - pos.x) as f64 / scale;
                                        let ly = (cy - pos.y) as f64 / scale;
                                        let _ = w.emit("koko://cursor-gaze", json!({ "x": lx, "y": ly }));
                                    }
                                }
                            }
                            if set_vis {
                                if let Some(w) = app.get_webview_window("settings") {
                                    let scale = w.scale_factor().unwrap_or(1.0).max(0.5);
                                    if let Ok(pos) = w.outer_position() {
                                        let lx = (cx - pos.x) as f64 / scale;
                                        let ly = (cy - pos.y) as f64 / scale;
                                        let _ = w.emit("koko://cursor-gaze", json!({ "x": lx, "y": ly }));
                                    }
                                }
                            }
                        }
                    }
                    std::thread::sleep(std::time::Duration::from_millis(50));
                }
            })
            .ok();
    }

    fn trigger_selection_quick(app: AppHandle) {
        std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(80));
            let _ = system_ctl::perform_input(&InputAction::Hotkey {
                keys: vec!["ctrl".into(), "c".into()],
            });
            std::thread::sleep(std::time::Duration::from_millis(95));
            let text = system_ctl::clipboard_read(2400).unwrap_or_default();
            tauri::async_runtime::spawn(async move {
                summon_hud_safe(app.clone(), None, true).await;
                if let Some(win) = app.get_webview_window("hud") {
                    let _ = win.emit("koko://selection-quick", json!({ "text": text.trim() }));
                }
            });
        });
    }

    fn shutdown_all_and_exit(app: &AppHandle, state: Arc<AppState>) {
        log::info("app", "shutting down koko cleanly");
        wake::stop();
        live::stop_live_session(&state);
        agy::shutdown_daemon_now(&state);
        app.exit(0);
    }

    // ── Async Tauri IPC Commands (ZERO UI-thread blocking or deadlocks!) ─────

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
        let to_save = settings.clone();
        let next_autostart = settings.start_with_windows;
        tokio::task::spawn_blocking(move || {
            to_save.save()?;
            if let Err(e) = system_ctl::set_autostart(next_autostart) {
                log::warn("autostart", format!("save_settings failed to update Run key: {e}"));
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
            if let Err(e) = system_ctl::set_autostart(autostart) {
                log::warn("autostart", format!("complete_onboarding failed to update Run key: {e}"));
            }
            Ok::<(), String>(())
        })
        .await
        .map_err(|e| format!("complete_onboarding join error: {e}"))??;

        if let Ok(mut guard) = state.settings.lock() {
            *guard = settings.clone();
        }
        let _ = app.emit("koko://settings", settings);
        WAKE_TEST.store(false, Ordering::SeqCst);
        wake::set_level_streaming(false);
        apply_wake(&app);
        if let Some(sw) = app.get_webview_window("settings") {
            let (w, h) = settings_dims_for(false);
            let _ = sw.set_size(LogicalSize::new(w, h));
            let _ = sw.center();
            let _ = sw.hide();
        }
        log::info("app", "onboarding complete — koko waiting silently in tray");
        Ok(())
    }

    #[tauri::command]
    fn list_audio_inputs() -> Vec<wake::AudioInputInfo> {
        wake::list_audio_inputs()
    }

    #[tauri::command]
    fn get_wake_status() -> wake::WakeStatus {
        wake::status()
    }

    #[tauri::command]
    fn wake_test(app: AppHandle, on: bool) {
        WAKE_TEST.store(on, Ordering::SeqCst);
        wake::set_level_streaming(on);
        apply_wake(&app);
    }

    #[tauri::command]
    fn set_wake_level_stream(enabled: bool) {
        wake::set_level_streaming(enabled);
    }

    #[tauri::command]
    async fn set_settings_window_mode(app: AppHandle, wizard: bool) {
        open_settings_safe(app, Some(wizard)).await;
    }

    #[tauri::command]
    fn minimize_settings_window(app: AppHandle) {
        if let Some(w) = app.get_webview_window("settings") {
            let _ = w.minimize();
        }
    }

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
    async fn open_log_folder() -> Result<(), String> {
        tokio::task::spawn_blocking(|| system_ctl::open_folder_external(&data_dir()))
            .await
            .map_err(|e| format!("open_log_folder join error: {e}"))?
    }

    #[tauri::command]
    async fn get_diagnostics(state: State<'_, Arc<AppState>>) -> Result<Value, String> {
        let (has_key, autostart_cmd) = tokio::task::spawn_blocking(|| {
            (keyring::get_api_key().is_some(), system_ctl::autostart_command())
        })
        .await
        .unwrap_or((false, None));
        let autostart_enabled = autostart_cmd.is_some();
        let wake_st = wake::status();
        let model_dir = wake::model::find_installed_model()
            .map(|m| m.dir.to_string_lossy().to_string());
        let bridge_ok = tokio::net::TcpStream::connect(("127.0.0.1", BRIDGE_PORT))
            .await
            .is_ok();
        let recent_logs = log::recent_lines(40);
        let backend = state
            .settings
            .lock()
            .map(|s| s.ai_backend.clone())
            .unwrap_or_else(|_| "auto".into());
        Ok(json!({
            "version": env!("CARGO_PKG_VERSION"),
            "backend": backend,
            "has_api_key": has_key,
            "autostart_enabled": autostart_enabled,
            "autostart_cmd": autostart_cmd,
            "wake": wake_st,
            "model_dir": model_dir,
            "bridge_port": BRIDGE_PORT,
            "bridge_ok": bridge_ok,
            "data_dir": data_dir().to_string_lossy(),
            "log_path": log::log_path().to_string_lossy(),
            "hotkeys": ["Ctrl+Alt+K", "Ctrl+Shift+K", "Ctrl+Shift+E", "Ctrl+Shift+Q"],
            "recent_logs": recent_logs,
        }))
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
    async fn open_settings_window(app: AppHandle) {
        open_settings_safe(app, None).await;
    }

    #[tauri::command]
    async fn summon_hud(
        app: AppHandle,
        start_live: Option<bool>,
        initial_prompt: Option<String>,
    ) {
        summon_hud_safe(app.clone(), None, true).await;
        if let Some(win) = app.get_webview_window("hud") {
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
        wake::set_phase(wake::WakePhase::Standby);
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
    async fn begin_lasso(app: AppHandle, state: State<'_, Arc<AppState>>) -> Result<Value, String> {
        open_lasso_picker_safe(app, state.inner().clone()).await;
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
        let physical_rect = rect.as_ref().map(|r| {
            let (wx, wy, _, _, scale) = active_monitor_work_area(&app);
            HitRect {
                x: (wx + r.x) * scale,
                y: (wy + r.y) * scale,
                w: r.w * scale,
                h: r.h * scale,
            }
        });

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
            captured_at_ms: now_epoch_ms(),
        };
        if let Ok(mut g) = state.last_capture.lock() {
            *g = Some(saved.clone());
        }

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
            summon_hud_safe(app.clone(), None, true).await;
            if let Some(hud) = app.get_webview_window("hud") {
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
            let now = now_epoch_ms();
            let fresh_lasso = state.last_capture.lock().ok().and_then(|mut guard| {
                let is_fresh = guard
                    .as_ref()
                    .map(|l| now.saturating_sub(l.captured_at_ms) <= 20_000)
                    .unwrap_or(false);
                if is_fresh {
                    guard.take()
                } else {
                    *guard = None;
                    None
                }
            });
            if let Some(last) = fresh_lasso {
                req.image_base64 = Some(last.base64_jpeg);
                req.dhash = Some(last.dhash);
            } else if !gemini::should_act_on_screen(&req.prompt) {
                let st_c = state.inner().clone();
                if let Ok(Ok(enc)) = tokio::task::spawn_blocking(move || {
                    system_ctl::restore_external_focus(&st_c);
                    capture::capture_screen_compact(None, 1152, 74)
                })
                .await
                {
                    req.image_base64 = Some(enc.base64_jpeg);
                    req.dhash = Some(enc.dhash);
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
        show_deck_windows_safe(app, state.inner().clone(), resp.deck.clone()).await;
        Ok(resp)
    }

    #[tauri::command]
    fn live_stop(state: State<'_, Arc<AppState>>) {
        live::stop_live_session(&state);
        wake::set_phase(wake::WakePhase::Standby);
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
    fn resize_card_window(app: AppHandle, state: State<'_, Arc<AppState>>, slot: usize, height: f64) {
        let clamped = height.clamp(110.0, 440.0);
        if slot < 3 {
            if let Ok(mut h) = state.card_heights.lock() {
                h[slot] = clamped;
            }
        }
        if let Some(win) = app.get_webview_window(&format!("card-{slot}")) {
            let _ = win.set_size(LogicalSize::new(CARD_W, clamped));
        }
        reflow_cards(&app, &state);
    }

    #[tauri::command]
    fn hide_card_slot(app: AppHandle, state: State<'_, Arc<AppState>>, slot: usize) {
        if let Some(win) = app.get_webview_window(&format!("card-{slot}")) {
            let _ = win.hide();
        }
        let mut vis_count = 0usize;
        for s in 0..3 {
            if app
                .get_webview_window(&format!("card-{s}"))
                .and_then(|w| w.is_visible().ok())
                .unwrap_or(false)
            {
                vis_count += 1;
            }
        }
        let topic = state
            .active_deck
            .lock()
            .ok()
            .and_then(|g| g.as_ref().and_then(|d| d["topic"].as_str().map(|s| s.to_string())))
            .unwrap_or_default();
        let total = state
            .active_deck
            .lock()
            .ok()
            .and_then(|g| g.as_ref().and_then(|d| d["cards"].as_array().map(|a| a.len().min(3))))
            .unwrap_or(0);
        let _ = app.emit(
            "koko://deck-meta",
            json!({ "count": total, "topic": topic, "visible": vis_count > 0 }),
        );
    }

    #[tauri::command]
    fn set_hud_mode(
        app: AppHandle,
        state: State<'_, Arc<AppState>>,
        mode: String,
        height: Option<f64>,
    ) {
        let Some(win) = app.get_webview_window("hud") else {
            return;
        };
        let (new_w, new_h) = hud_dims_for(mode.trim(), height);
        let (wx, wy, ww, wh, fallback_scale) = active_monitor_work_area(&app);
        let scale = win.scale_factor().unwrap_or(fallback_scale).max(0.5);

        let (anchor_cx, anchor_bottom) = match (win.outer_position(), win.outer_size()) {
            (Ok(pos), Ok(sz)) => (
                pos.x as f64 / scale + (sz.width as f64 / scale) * 0.5,
                pos.y as f64 / scale + (sz.height as f64 / scale),
            ),
            _ => (wx + ww * 0.5, wy + wh - 14.0),
        };

        let min_x = wx + 10.0;
        let max_x = (wx + ww - new_w - 10.0).max(min_x);
        let min_y = wy + 10.0;
        let max_y = (wy + wh - new_h - 10.0).max(min_y);

        let x = (anchor_cx - new_w * 0.5).clamp(min_x, max_x);
        let y = (anchor_bottom - new_h).clamp(min_y, max_y);

        if let Ok(mut hh) = state.hud_height.lock() {
            *hh = new_h;
        }
        let _ = win.set_position(LogicalPosition::new(x, y));
        let _ = win.set_size(LogicalSize::new(new_w, new_h));
        reflow_cards(&app, &state);
    }

    #[tauri::command]
    fn toggle_cards_visibility(app: AppHandle, state: State<'_, Arc<AppState>>, show: bool) {
        let (total, topic) = state
            .active_deck
            .lock()
            .ok()
            .and_then(|g| {
                g.as_ref().map(|d| {
                    (
                        d["cards"].as_array().map(|a| a.len().min(3)).unwrap_or(0),
                        d["topic"].as_str().unwrap_or("").to_string(),
                    )
                })
            })
            .unwrap_or((0, String::new()));
        for slot in 0..3 {
            if let Some(win) = app.get_webview_window(&format!("card-{slot}")) {
                if show && slot < total {
                    let _ = win.show();
                    let _ = win.set_always_on_top(true);
                } else {
                    let _ = win.hide();
                }
            }
        }
        if show && total > 0 {
            reflow_cards(&app, &state);
        }
        let _ = app.emit(
            "koko://deck-meta",
            json!({ "count": total, "topic": topic, "visible": show && total > 0 }),
        );
    }

    #[tauri::command]
    fn get_lasso_state(app: AppHandle, state: State<'_, Arc<AppState>>) -> Value {
        let mode = state
            .lasso_mode
            .lock()
            .map(|m| m.clone())
            .unwrap_or_else(|_| "idle".into());
        let annotations = state.annotations.lock().ok().and_then(|g| g.clone());
        let avoid_boxes = collect_koko_avoid_boxes(&app, &state);
        json!({ "mode": mode, "annotations": annotations, "avoid_boxes": avoid_boxes })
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
    async fn get_brain_snapshot() -> Result<memory::LocalBrain, String> {
        tauri::async_runtime::spawn_blocking(memory::get_brain_snapshot)
            .await
            .map_err(|e| format!("brain join error: {e}"))
    }

    #[tauri::command]
    async fn add_brain_fact(fact: String, category: String) -> Result<memory::UserFact, String> {
        tauri::async_runtime::spawn_blocking(move || memory::remember_fact(&fact, &category))
            .await
            .map_err(|e| format!("brain join error: {e}"))?
    }

    #[tauri::command]
    async fn delete_brain_fact(id: String) -> Result<bool, String> {
        tauri::async_runtime::spawn_blocking(move || memory::delete_fact(&id))
            .await
            .map_err(|e| format!("brain join error: {e}"))?
    }

    #[tauri::command]
    async fn clear_brain() -> Result<(), String> {
        tauri::async_runtime::spawn_blocking(memory::clear_brain)
            .await
            .map_err(|e| format!("brain join error: {e}"))?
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
        log::init();
        std::panic::set_hook(Box::new(|info| {
            log::err("panic", format!("{info}"));
            let crash = data_dir().join("crash.log");
            let _ = std::fs::write(&crash, format!("koko panic: {info}\n"));
        }));

        let token = load_or_create_token();
        let state = AppState::new(token);

        let setup_state = state.clone();
        tauri::Builder::default()
            .plugin(tauri_plugin_single_instance::init(|app, argv, _cwd| {
                let app_c = app.clone();
                let from_installer = argv.iter().any(|a| a == "--from-installer");
                tauri::async_runtime::spawn(async move {
                    let done = app_c
                        .try_state::<Arc<AppState>>()
                        .and_then(|s| s.settings.lock().ok().map(|g| g.onboarding_complete))
                        .unwrap_or(false);
                    if !done {
                        open_settings_safe(app_c, Some(true)).await;
                    } else if from_installer {
                        open_settings_safe(app_c, Some(false)).await;
                    } else {
                        summon_hud_safe(app_c, None, true).await;
                    }
                });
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
                                let app_c = app.clone();
                                if shortcut.mods.contains(Modifiers::ALT) {
                                    tauri::async_runtime::spawn(async move {
                                        summon_hud_safe(app_c, Some("toggle_live".into()), true).await;
                                    });
                                } else if let Some(st) = app.try_state::<Arc<AppState>>() {
                                    let st_c = st.inner().clone();
                                    tauri::async_runtime::spawn(async move {
                                        open_lasso_picker_safe(app_c, st_c).await;
                                    });
                                }
                            }
                            Code::KeyE => {
                                trigger_selection_quick(app.clone());
                            }
                            Code::KeyL => {
                                let app_c = app.clone();
                                tauri::async_runtime::spawn(async move {
                                    summon_hud_safe(app_c, Some("toggle_live".into()), true).await;
                                });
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

                if let Ok(mut em) = setup_state.emitter.lock() {
                    let h = handle.clone();
                    *em = Some(Arc::new(move |ev, payload| {
                        let _ = h.emit(ev, payload);
                    }));
                }
                if let Ok(mut wa) = setup_state.window_action.lock() {
                    let h = handle.clone();
                    let st = setup_state.clone();
                    *wa = Some(Arc::new(move |action, payload| {
                        let h2 = h.clone();
                        let st2 = st.clone();
                        match action {
                            "show_deck" => {
                                tauri::async_runtime::spawn(async move {
                                    show_deck_windows_safe(h2, st2, payload).await;
                                });
                            }
                            "hide_cards" => hide_all_cards(&h, &st),
                            "show_annotations" => {
                                tauri::async_runtime::spawn(async move {
                                    show_annotation_layer_safe(h2, st2, payload).await;
                                });
                            }
                            "open_lasso" => {
                                tauri::async_runtime::spawn(async move {
                                    open_lasso_picker_safe(h2, st2).await;
                                });
                            }
                            "summon_hud" => {
                                tauri::async_runtime::spawn(async move {
                                    summon_hud_safe(h2, None, true).await;
                                });
                            }
                            "enter_stealth" => {
                                enter_action_stealth_sync(&h);
                            }
                            "exit_stealth" => {
                                let mode = payload["mode"].as_str().unwrap_or("collapsed");
                                exit_action_stealth_sync(&h, &st, mode);
                            }
                            _ => {}
                        }
                    }));
                }

                // System Tray (all actions spawn async to avoid WebView2 UI-thread deadlocks!)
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
                    .tooltip("koko — Say \"Hey koko\" · Ctrl+Alt+K Talk · Ctrl+Shift+K Circle")
                    .on_tray_icon_event(move |tray, ev| match ev {
                        TrayIconEvent::Click {
                            button: MouseButton::Left,
                            button_state: MouseButtonState::Up,
                            ..
                        } => {
                            let now = now_epoch_ms();
                            let prev = LAST_TRAY_CLICK_MS.load(Ordering::Relaxed);
                            if now.saturating_sub(prev) < 450 {
                                return;
                            }
                            LAST_TRAY_CLICK_MS.store(now, Ordering::Relaxed);
                            let app_c = tray.app_handle().clone();
                            tauri::async_runtime::spawn(async move {
                                let done = app_c
                                    .try_state::<Arc<AppState>>()
                                    .and_then(|s| s.settings.lock().ok().map(|g| g.onboarding_complete))
                                    .unwrap_or(false);
                                if !done {
                                    open_settings_safe(app_c, Some(true)).await;
                                } else {
                                    let visible = app_c
                                        .get_webview_window("hud")
                                        .and_then(|w| w.is_visible().ok())
                                        .unwrap_or(false);
                                    if visible {
                                        if let Some(st) = app_c.try_state::<Arc<AppState>>() {
                                            live::stop_live_session(&st);
                                            wake::set_phase(wake::WakePhase::Standby);
                                            hide_all_cards(&app_c, &st);
                                        }
                                        if let Some(w) = app_c.get_webview_window("hud") {
                                            let _ = w.hide();
                                        }
                                    } else {
                                        summon_hud_safe(app_c, None, true).await;
                                    }
                                }
                            });
                        }
                        TrayIconEvent::DoubleClick {
                            button: MouseButton::Left,
                            ..
                        } => {
                            LAST_TRAY_CLICK_MS.store(now_epoch_ms(), Ordering::Relaxed);
                            let app_c = tray.app_handle().clone();
                            tauri::async_runtime::spawn(async move {
                                let done = app_c
                                    .try_state::<Arc<AppState>>()
                                    .and_then(|s| s.settings.lock().ok().map(|g| g.onboarding_complete))
                                    .unwrap_or(false);
                                if !done {
                                    open_settings_safe(app_c, Some(true)).await;
                                } else {
                                    summon_hud_safe(app_c, None, true).await;
                                }
                            });
                        }
                        _ => {}
                    })
                    .on_menu_event(move |app, ev| match ev.id.as_ref() {
                        "talk" => {
                            let app_c = app.clone();
                            tauri::async_runtime::spawn(async move {
                                summon_hud_safe(app_c, Some("toggle_live".into()), true).await;
                            });
                        }
                        "lasso" => {
                            let app_c = app.clone();
                            let st_c = menu_state.clone();
                            tauri::async_runtime::spawn(async move {
                                open_lasso_picker_safe(app_c, st_c).await;
                            });
                        }
                        "selection" => trigger_selection_quick(app.clone()),
                        "settings" => {
                            let app_c = app.clone();
                            tauri::async_runtime::spawn(async move {
                                open_settings_safe(app_c, None).await;
                            });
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

                // Global shortcuts
                for combo in [
                    "CommandOrControl+Alt+K",
                    "CommandOrControl+Shift+K",
                    "CommandOrControl+Shift+E",
                    "CommandOrControl+Shift+L",
                    "CommandOrControl+Shift+Q",
                ] {
                    if let Err(e) = app.global_shortcut().register(combo) {
                        log::warn("hotkey", format!("could not register {combo}: {e}"));
                    }
                }

                // Start localhost MCP + binary Live WebSocket bridge
                let bs = setup_state.clone();
                tauri::async_runtime::spawn(async move {
                    if let Err(e) = bridge::start_bridge(bs, BRIDGE_PORT).await {
                        log::err("bridge", e);
                    }
                });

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

                // Pre-create BOTH `settings` and `hud` during setup() BEFORE the Win32 event loop
                // starts -> instant open with ZERO WebView2 creation deadlocks!
                let args: Vec<String> = std::env::args().collect();
                let started_minimized = args.iter().any(|a| a == "--minimized");
                let from_installer = args.iter().any(|a| a == "--from-installer");

                // Reconcile Windows autostart registry entry with AppSettings so upgraders & fresh
                // installs ALWAYS stay configured to launch quietly at sign-in when enabled.
                let reg_autostart = system_ctl::is_autostart_enabled();
                let mut should_autostart = setup_state
                    .settings
                    .lock()
                    .map(|s| s.start_with_windows)
                    .unwrap_or(true);
                if from_installer && reg_autostart && !should_autostart {
                    should_autostart = true;
                    if let Ok(mut s) = setup_state.settings.lock() {
                        s.start_with_windows = true;
                        let snap = s.clone();
                        tauri::async_runtime::spawn_blocking(move || {
                            let _ = snap.save();
                        });
                    }
                    log::info("autostart", "reconciled start_with_windows=true from installer Run key");
                }
                if should_autostart {
                    tauri::async_runtime::spawn_blocking(|| {
                        if let Err(e) = system_ctl::set_autostart(true) {
                            log::warn("autostart", format!("startup auto-heal failed: {e}"));
                        }
                    });
                }

                log::info(
                    "app",
                    format!(
                        "startup flags: onboarding_done={onboarding_done} minimized={started_minimized} from_installer={from_installer} autostart={should_autostart} reg={reg_autostart}"
                    ),
                );

                let show_settings_on_start = !onboarding_done || from_installer;
                let show_hud_on_start = onboarding_done && !from_installer && !started_minimized;

                build_settings_window_sync(
                    &handle,
                    !onboarding_done,
                    show_settings_on_start,
                    from_installer && onboarding_done,
                );
                build_hud_window_sync(&handle, show_hud_on_start, show_hud_on_start);

                if show_hud_on_start {
                    if let Some(hud) = handle.get_webview_window("hud") {
                        let _ = hud.emit("koko://hud-shown", json!({}));
                    }
                }

                apply_wake(&handle);
                spawn_cursor_gaze_thread(handle.clone());

                // Pre-warm the transparent click-through lasso/annotation overlay offscreen
                // so the very first curved SVG arrow or callout plaque renders instantaneously.
                let prewarm_handle = handle.clone();
                tauri::async_runtime::spawn(async move {
                    tokio::time::sleep(std::time::Duration::from_millis(700)).await;
                    if let Some(win) = ensure_lasso_window_safe(prewarm_handle).await {
                        let _ = win.set_ignore_cursor_events(true);
                        let _ = win.hide();
                    }
                });

                log::info("app", "setup() completed cleanly");
                Ok(())
            })
            .invoke_handler(tauri::generate_handler![
                get_settings,
                save_settings,
                complete_onboarding,
                list_audio_inputs,
                get_wake_status,
                wake_test,
                set_wake_level_stream,
                set_settings_window_mode,
                minimize_settings_window,
                close_settings_window,
                save_api_key,
                has_api_key,
                verify_api_key,
                preview_voice,
                open_external_url,
                open_log_folder,
                get_diagnostics,
                get_usage,
                get_bridge_info,
                get_live_ws_url,
                detect_agy,
                connect_koko_mcp,
                reset_agy_session,
                open_settings_window,
                summon_hud,
                dismiss_hud,
                set_hud_mode,
                toggle_cards_visibility,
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
                get_brain_snapshot,
                add_brain_fact,
                delete_brain_fact,
                clear_brain,
                abort_agent,
                quit_app,
            ])
            .run(tauri::generate_context!())
            .expect("error while running koko");
    }
}

#[cfg(test)]
mod startup_safety_tests {
    #[test]
    fn setup_hook_never_calls_bare_tokio_spawn_outside_runtime() {
        let src = include_str!("lib.rs");
        let start = src.find(".setup(move |app|").expect("setup hook present");
        let end = src[start..].find(".invoke_handler(").expect("invoke_handler after setup");
        let setup_body = &src[start..start + end];
        assert!(
            !setup_body.contains("tokio::spawn(") && !setup_body.contains("tokio::task::spawn"),
            "Tauri .setup() runs outside a Tokio runtime; use tauri::async_runtime::spawn* instead"
        );
    }
}
