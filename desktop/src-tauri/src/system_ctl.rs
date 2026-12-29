use crate::capture;
use crate::memory;
use crate::state::{now_epoch_ms, AppState, HitRect};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::sync::atomic::Ordering;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WindowInfo {
    pub hwnd: u64,
    pub title: String,
    pub rect: HitRect,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case")]
pub enum InputAction {
    Click { x: i32, y: i32 },
    DoubleClick { x: i32, y: i32 },
    RightClick { x: i32, y: i32 },
    TypeText { text: String },
    Hotkey { keys: Vec<String> },
    Scroll { dx: i32, dy: i32 },
}

pub fn screen_size() -> (i32, i32) {
    #[cfg(windows)]
    {
        use windows::Win32::UI::WindowsAndMessaging::{GetSystemMetrics, SM_CXSCREEN, SM_CYSCREEN};
        unsafe { (GetSystemMetrics(SM_CXSCREEN).max(1), GetSystemMetrics(SM_CYSCREEN).max(1)) }
    }
    #[cfg(not(windows))]
    {
        (1280, 800)
    }
}

/// Maps normalized [0..1000] coordinates from Gemini vision into exact physical display pixels.
pub fn norm_to_screen(nx: f64, ny: f64) -> (i32, i32) {
    let (sw, sh) = screen_size();
    let cx = nx.clamp(0.0, 1000.0) / 1000.0;
    let cy = ny.clamp(0.0, 1000.0) / 1000.0;
    let px = (cx * ((sw - 1).max(1) as f64)).round() as i32;
    let py = (cy * ((sh - 1).max(1) as f64)).round() as i32;
    (px, py)
}

pub fn list_windows(limit: usize) -> Vec<WindowInfo> {
    #[cfg(windows)]
    {
        win_list_windows(limit)
    }
    #[cfg(not(windows))]
    {
        let _ = limit;
        vec![
            WindowInfo {
                hwnd: 1001,
                title: "Service_Renewal_2026.pdf".into(),
                rect: HitRect { x: 80.0, y: 60.0, w: 960.0, h: 680.0 },
            },
            WindowInfo {
                hwnd: 1002,
                title: "server.ts - Visual Studio Code".into(),
                rect: HitRect { x: 140.0, y: 90.0, w: 1020.0, h: 690.0 },
            },
        ]
    }
}

pub fn active_window() -> Option<WindowInfo> {
    #[cfg(windows)]
    {
        win_active_window()
    }
    #[cfg(not(windows))]
    {
        list_windows(1).into_iter().next()
    }
}

pub fn focus_window(hwnd: Option<u64>, query: Option<&str>) -> Result<WindowInfo, String> {
    let windows = list_windows(40);
    let target = if let Some(h) = hwnd {
        windows.into_iter().find(|w| w.hwnd == h)
    } else if let Some(q) = query {
        let ql = q.to_ascii_lowercase();
        windows
            .into_iter()
            .find(|w| w.title.to_ascii_lowercase().contains(&ql))
    } else {
        None
    }
    .ok_or_else(|| "No matching window found".to_string())?;

    #[cfg(windows)]
    {
        win_focus_window(target.hwnd)?;
    }
    Ok(target)
}

pub fn perform_input(action: &InputAction) -> Result<String, String> {
    #[cfg(windows)]
    {
        win_perform_input(action)
    }
    #[cfg(not(windows))]
    {
        Ok(format!("simulated:{action:?}"))
    }
}

pub fn clipboard_read(max_chars: usize) -> Result<String, String> {
    #[cfg(windows)]
    {
        let text = win_clipboard_read()?;
        Ok(crate::memory::truncate_chars(&text, max_chars))
    }
    #[cfg(not(windows))]
    {
        let _ = max_chars;
        Ok(String::new())
    }
}

pub fn clipboard_write(text: &str) -> Result<(), String> {
    #[cfg(windows)]
    {
        win_clipboard_write(text)
    }
    #[cfg(not(windows))]
    {
        let _ = text;
        Ok(())
    }
}

/// Safe app / URL opener — blocks shell metacharacters and arbitrary command chains.
pub fn open_target(target: &str) -> Result<String, String> {
    let clean = target.trim();
    if clean.is_empty() {
        return Err("Empty target".into());
    }
    let bad = ['&', '|', ';', '`', '$', '\n', '\r', '>', '<'];
    if clean.chars().any(|c| bad.contains(&c)) {
        return Err("Blocked unsafe characters in open target".into());
    }
    let is_url = clean.starts_with("https://") || clean.starts_with("http://");
    let is_safe_app = clean
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_' | ' ' | '\\' | ':' | '/'));
    if !is_url && !is_safe_app {
        return Err("Only http(s) URLs or plain app names/paths are allowed".into());
    }

    #[cfg(windows)]
    {
        win_shell_open(clean)?;
    }
    Ok(clean.to_string())
}

/// Pause overlay click-through capture briefly so Koko's own SendInput clicks pass cleanly to the app below.
fn pause_clickthrough(state: &AppState, ms: u64) {
    state
        .clickthrough_pause_until_ms
        .store(now_epoch_ms().saturating_add(ms), Ordering::SeqCst);
}

/// Shared tool executor used by BOTH Gemini Live 1 (`live.rs`) and text-to-action agent (`gemini.rs`).
/// Returns `(tool_result_json, optional_fresh_jpeg_base64)`.
pub fn execute_agent_tool(
    state: &AppState,
    name: &str,
    args: &Value,
    allow_actions: bool,
) -> (Value, Option<String>) {
    match name {
        "inspect_screen" => {
            let (sw, sh) = screen_size();
            let active = active_window();
            match capture::capture_screen_compact(None, 1024, 72) {
                Ok(enc) => {
                    let meta = json!({
                        "ok": true,
                        "screen_w": sw,
                        "screen_h": sh,
                        "dhash": enc.dhash,
                        "active_window": active.map(|w| w.title).unwrap_or_default(),
                        "note": "Use normalized 0..1000 coordinates (0,0 top-left, 1000,1000 bottom-right) for click_at/move_koko."
                    });
                    (meta, Some(enc.base64_jpeg))
                }
                Err(e) => (json!({ "ok": false, "error": e }), None),
            }
        }
        "show_visual" => {
            let mut deck = if args.get("cards").is_some() {
                args.clone()
            } else {
                json!({
                    "topic": args["topic"].as_str().unwrap_or("Visual Note"),
                    "say": args["say"].as_str().unwrap_or(""),
                    "cards": args["cards"].as_array().cloned().unwrap_or_default()
                })
            };
            let card_count = deck["cards"].as_array().map(|a| a.len()).unwrap_or(0);
            if let Some(obj) = deck.as_object_mut() {
                obj.entry("id").or_insert_with(|| json!(uuid::Uuid::new_v4().to_string()));
                obj.insert("source".into(), json!("gemini"));
                if let Some(arr) = obj.get_mut("cards").and_then(|c| c.as_array_mut()) {
                    for card in arr.iter_mut() {
                        if card["kind"] == "diagram" {
                            if let Some(nodes) = card.get_mut("nodes").and_then(|n| n.as_array_mut()) {
                                for (idx, node) in nodes.iter_mut().enumerate() {
                                    if let Some(nobj) = node.as_object_mut() {
                                        nobj.entry("id").or_insert_with(|| json!((idx + 1).to_string()));
                                        nobj.entry("detail").or_insert_with(|| json!(""));
                                    }
                                }
                            }
                        }
                    }
                }
            }
            if let Ok(mut active) = state.active_deck.lock() {
                *active = Some(deck.clone());
            }
            if let Some(topic) = deck["topic"].as_str() {
                memory::append_turn("koko", topic);
            }
            state.trigger_window_action("show_deck", deck.clone());
            state.emit_event("koko://deck", deck);
            (json!({ "ok": true, "cards": card_count }), None)
        }
        "move_koko" => {
            let nx = args["x"].as_f64().or_else(|| args["nx"].as_f64()).unwrap_or(500.0).clamp(0.0, 1000.0);
            let ny = args["y"].as_f64().or_else(|| args["ny"].as_f64()).unwrap_or(500.0).clamp(0.0, 1000.0);
            let label = args["label"].as_str().unwrap_or("");
            state.emit_event("koko://move", json!({ "nx": nx, "ny": ny, "label": label }));
            (json!({ "ok": true, "nx": nx, "ny": ny }), None)
        }
        "annotate_screen" => {
            let items = args["items"].as_array().cloned().unwrap_or_default();
            let ttl_sec = args["ttl_sec"].as_u64().unwrap_or(12).clamp(2, 60);
            let count = items.len();
            let payload = json!({ "items": items, "ttl_sec": ttl_sec, "batch_id": now_epoch_ms() });
            if let Ok(mut g) = state.annotations.lock() {
                *g = Some(payload.clone());
            }
            state.trigger_window_action("show_annotations", payload.clone());
            state.emit_event("koko://annotations", payload);
            (json!({ "ok": true, "count": count }), None)
        }
        "list_windows" => {
            let items: Vec<Value> = list_windows(12)
                .into_iter()
                .map(|w| json!({ "hwnd": w.hwnd, "title": memory::truncate_chars(&w.title, 72) }))
                .collect();
            (json!({ "ok": true, "windows": items }), None)
        }
        "focus_window" => {
            let query = args["query"].as_str().unwrap_or("");
            match focus_window(None, Some(query)) {
                Ok(win) => {
                    state.emit_event(
                        "koko://action-ripple",
                        json!({ "kind": "focus", "nx": 500, "ny": 500, "label": format!("Focused {}", memory::truncate_chars(&win.title, 28)) }),
                    );
                    (json!({ "ok": true, "window": win.title }), None)
                }
                Err(e) => (json!({ "ok": false, "error": e }), None),
            }
        }
        "click_at" => {
            if !allow_actions {
                return (json!({ "ok": false, "error": "Screen actions are disabled by the user." }), None);
            }
            let nx = args["x"].as_f64().unwrap_or(500.0).clamp(0.0, 1000.0);
            let ny = args["y"].as_f64().unwrap_or(500.0).clamp(0.0, 1000.0);
            let label = args["label"].as_str().unwrap_or("Clicking…");
            let double_click = args["double_click"].as_bool().unwrap_or(false);
            let right_click = args["right_click"].as_bool().unwrap_or(false);
            let (px, py) = norm_to_screen(nx, ny);

            state.emit_event("koko://move", json!({ "nx": nx, "ny": ny, "label": label }));
            state.emit_event(
                "koko://action-ripple",
                json!({ "kind": "click", "nx": nx, "ny": ny, "label": label }),
            );
            pause_clickthrough(state, 280);
            #[cfg(windows)]
            std::thread::sleep(std::time::Duration::from_millis(75));

            let act = if right_click {
                InputAction::RightClick { x: px, y: py }
            } else if double_click {
                InputAction::DoubleClick { x: px, y: py }
            } else {
                InputAction::Click { x: px, y: py }
            };
            match perform_input(&act) {
                Ok(detail) => (json!({ "ok": true, "detail": detail, "px": px, "py": py }), None),
                Err(e) => (json!({ "ok": false, "error": e }), None),
            }
        }
        "type_text" => {
            if !allow_actions {
                return (json!({ "ok": false, "error": "Screen actions are disabled by the user." }), None);
            }
            let text = args["text"].as_str().unwrap_or("");
            let preview = memory::truncate_chars(text, 24);
            state.emit_event(
                "koko://action-ripple",
                json!({ "kind": "type", "nx": 500, "ny": 500, "label": format!("Typing \"{preview}\"") }),
            );
            match perform_input(&InputAction::TypeText { text: text.to_string() }) {
                Ok(detail) => (json!({ "ok": true, "detail": detail }), None),
                Err(e) => (json!({ "ok": false, "error": e }), None),
            }
        }
        "press_hotkey" => {
            if !allow_actions {
                return (json!({ "ok": false, "error": "Screen actions are disabled by the user." }), None);
            }
            let keys: Vec<String> = args["keys"]
                .as_array()
                .map(|arr| arr.iter().filter_map(|v| v.as_str().map(|s| s.to_string())).collect())
                .unwrap_or_default();
            if keys.is_empty() {
                return (json!({ "ok": false, "error": "keys array is empty" }), None);
            }
            let label = keys.join("+");
            state.emit_event(
                "koko://action-ripple",
                json!({ "kind": "hotkey", "nx": 500, "ny": 500, "label": format!("Pressing {label}") }),
            );
            match perform_input(&InputAction::Hotkey { keys }) {
                Ok(detail) => (json!({ "ok": true, "detail": detail }), None),
                Err(e) => (json!({ "ok": false, "error": e }), None),
            }
        }
        "scroll_screen" => {
            if !allow_actions {
                return (json!({ "ok": false, "error": "Screen actions are disabled by the user." }), None);
            }
            let dy = args["dy"].as_i64().unwrap_or(-3).clamp(-20, 20) as i32;
            state.emit_event(
                "koko://action-ripple",
                json!({ "kind": "scroll", "nx": 500, "ny": 500, "label": if dy < 0 { "Scrolling down" } else { "Scrolling up" } }),
            );
            pause_clickthrough(state, 200);
            match perform_input(&InputAction::Scroll { dx: 0, dy }) {
                Ok(detail) => (json!({ "ok": true, "detail": detail }), None),
                Err(e) => (json!({ "ok": false, "error": e }), None),
            }
        }
        "open_app_or_url" => {
            if !allow_actions {
                return (json!({ "ok": false, "error": "Screen actions are disabled by the user." }), None);
            }
            let target = args["target"].as_str().unwrap_or("");
            match open_target(target) {
                Ok(opened) => {
                    state.emit_event(
                        "koko://action-ripple",
                        json!({ "kind": "open", "nx": 500, "ny": 500, "label": format!("Opening {}", memory::truncate_chars(&opened, 28)) }),
                    );
                    (json!({ "ok": true, "opened": opened }), None)
                }
                Err(e) => (json!({ "ok": false, "error": e }), None),
            }
        }
        _ => (json!({ "ok": false, "error": format!("Unknown tool: {name}") }), None),
    }
}

/// Compact tool declarations shared by Gemini Live 1 (`BidiGenerateContent`) and `gemini.rs` tool loop.
pub fn agent_tool_declarations(allow_actions: bool, blocking_flag: bool) -> Vec<Value> {
    let add_behavior = |mut v: Value| {
        if blocking_flag {
            v["behavior"] = json!("BLOCKING");
        }
        v
    };
    let mut decls = vec![
        add_behavior(json!({
            "name": "inspect_screen",
            "description": "Capture current screen image and active window title before clicking or answering."
        })),
        add_behavior(json!({
            "name": "show_visual",
            "description": "Show 1-3 crisp cards (takeaway, diagram, table, formula, code_diff) on Koko overlay.",
            "parameters": {
                "type": "OBJECT",
                "properties": {
                    "topic": { "type": "STRING" },
                    "say": { "type": "STRING" },
                    "cards": { "type": "ARRAY", "items": { "type": "OBJECT" } }
                },
                "required": ["topic", "cards"]
            }
        })),
        add_behavior(json!({
            "name": "move_koko",
            "description": "Glide Koko smoothly to normalized screen position (0..1000) to point at something.",
            "parameters": {
                "type": "OBJECT",
                "properties": {
                    "x": { "type": "NUMBER" },
                    "y": { "type": "NUMBER" },
                    "label": { "type": "STRING" }
                },
                "required": ["x", "y"]
            }
        })),
        add_behavior(json!({
            "name": "annotate_screen",
            "description": "Draw live arrows, circles, boxes, or numbered pins on top of the screen (0..1000 coords).",
            "parameters": {
                "type": "OBJECT",
                "properties": {
                    "items": { "type": "ARRAY", "items": { "type": "OBJECT" } },
                    "ttl_sec": { "type": "INTEGER" }
                },
                "required": ["items"]
            }
        })),
        add_behavior(json!({
            "name": "list_windows",
            "description": "List open desktop windows."
        })),
        add_behavior(json!({
            "name": "focus_window",
            "description": "Bring a window matching title substring to front.",
            "parameters": {
                "type": "OBJECT",
                "properties": { "query": { "type": "STRING" } },
                "required": ["query"]
            }
        })),
    ];

    if allow_actions {
        decls.extend([
            add_behavior(json!({
                "name": "click_at",
                "description": "Click screen at normalized 0..1000 coordinates (top-left 0,0; bottom-right 1000,1000).",
                "parameters": {
                    "type": "OBJECT",
                    "properties": {
                        "x": { "type": "NUMBER" },
                        "y": { "type": "NUMBER" },
                        "double_click": { "type": "BOOLEAN" },
                        "right_click": { "type": "BOOLEAN" },
                        "label": { "type": "STRING" }
                    },
                    "required": ["x", "y"]
                }
            })),
            add_behavior(json!({
                "name": "type_text",
                "description": "Type text into the focused input field.",
                "parameters": {
                    "type": "OBJECT",
                    "properties": { "text": { "type": "STRING" } },
                    "required": ["text"]
                }
            })),
            add_behavior(json!({
                "name": "press_hotkey",
                "description": "Press key combo like [\"ctrl\",\"l\"] or [\"enter\"] or [\"alt\",\"tab\"].",
                "parameters": {
                    "type": "OBJECT",
                    "properties": { "keys": { "type": "ARRAY", "items": { "type": "STRING" } } },
                    "required": ["keys"]
                }
            })),
            add_behavior(json!({
                "name": "scroll_screen",
                "description": "Scroll wheel ticks (negative scrolls down, positive scrolls up).",
                "parameters": {
                    "type": "OBJECT",
                    "properties": { "dy": { "type": "INTEGER" } },
                    "required": ["dy"]
                }
            })),
            add_behavior(json!({
                "name": "open_app_or_url",
                "description": "Open an http(s) URL or safe Windows app name (notepad, calc, code, chrome).",
                "parameters": {
                    "type": "OBJECT",
                    "properties": { "target": { "type": "STRING" } },
                    "required": ["target"]
                }
            })),
        ]);
    }

    decls
}

#[cfg(windows)]
fn win_window_info(hwnd: windows::Win32::Foundation::HWND) -> Option<WindowInfo> {
    use windows::Win32::Foundation::RECT;
    use windows::Win32::UI::WindowsAndMessaging::{GetWindowRect, GetWindowTextW, IsWindowVisible};

    unsafe {
        if !IsWindowVisible(hwnd).as_bool() {
            return None;
        }
        let mut buf = [0u16; 256];
        let len = GetWindowTextW(hwnd, &mut buf);
        if len <= 0 {
            return None;
        }
        let title = String::from_utf16_lossy(&buf[..len as usize]).trim().to_string();
        if title.is_empty() || title == "koko" {
            return None;
        }
        let mut rc = RECT::default();
        if GetWindowRect(hwnd, &mut rc).is_err() {
            return None;
        }
        let w = (rc.right - rc.left) as f64;
        let h = (rc.bottom - rc.top) as f64;
        if w < 60.0 || h < 40.0 {
            return None;
        }
        Some(WindowInfo {
            hwnd: hwnd.0 as u64,
            title: crate::memory::truncate_chars(&title, 100),
            rect: HitRect { x: rc.left as f64, y: rc.top as f64, w, h },
        })
    }
}

#[cfg(windows)]
fn win_active_window() -> Option<WindowInfo> {
    use windows::Win32::UI::WindowsAndMessaging::GetForegroundWindow;
    let hwnd = unsafe { GetForegroundWindow() };
    if hwnd.0.is_null() {
        return None;
    }
    win_window_info(hwnd)
}

#[cfg(windows)]
fn win_list_windows(limit: usize) -> Vec<WindowInfo> {
    use windows::Win32::Foundation::{BOOL, HWND, LPARAM};
    use windows::Win32::UI::WindowsAndMessaging::EnumWindows;

    struct Ctx {
        items: Vec<WindowInfo>,
        limit: usize,
    }
    unsafe extern "system" fn cb(hwnd: HWND, lparam: LPARAM) -> BOOL {
        let ctx = &mut *(lparam.0 as *mut Ctx);
        if ctx.items.len() >= ctx.limit {
            return BOOL(0);
        }
        if let Some(info) = win_window_info(hwnd) {
            ctx.items.push(info);
        }
        BOOL(1)
    }

    let mut ctx = Ctx { items: Vec::new(), limit: limit.clamp(1, 30) };
    unsafe {
        let _ = EnumWindows(Some(cb), LPARAM(&mut ctx as *mut Ctx as isize));
    }
    ctx.items
}

#[cfg(windows)]
fn win_focus_window(hwnd_val: u64) -> Result<(), String> {
    use windows::Win32::Foundation::HWND;
    use windows::Win32::UI::WindowsAndMessaging::{SetForegroundWindow, ShowWindow, SW_RESTORE};
    let hwnd = HWND(hwnd_val as *mut _);
    unsafe {
        let _ = ShowWindow(hwnd, SW_RESTORE);
        if !SetForegroundWindow(hwnd).as_bool() {
            return Err("Windows denied SetForegroundWindow".into());
        }
    }
    Ok(())
}

#[cfg(windows)]
fn win_perform_input(action: &InputAction) -> Result<String, String> {
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, INPUT_MOUSE, KEYBDINPUT, KEYEVENTF_KEYUP,
        KEYEVENTF_UNICODE, MOUSEEVENTF_ABSOLUTE, MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP,
        MOUSEEVENTF_MOVE, MOUSEEVENTF_RIGHTDOWN, MOUSEEVENTF_RIGHTUP, MOUSEEVENTF_WHEEL,
        MOUSEINPUT, VIRTUAL_KEY,
    };
    use windows::Win32::UI::WindowsAndMessaging::{GetSystemMetrics, SM_CXSCREEN, SM_CYSCREEN};

    unsafe {
        match action {
            InputAction::Click { x, y }
            | InputAction::DoubleClick { x, y }
            | InputAction::RightClick { x, y } => {
                let sw = (GetSystemMetrics(SM_CXSCREEN) - 1).max(1) as f64;
                let sh = (GetSystemMetrics(SM_CYSCREEN) - 1).max(1) as f64;
                let ax = ((*x as f64) * 65535.0 / sw).clamp(0.0, 65535.0) as i32;
                let ay = ((*y as f64) * 65535.0 / sh).clamp(0.0, 65535.0) as i32;
                let mv = INPUT {
                    r#type: INPUT_MOUSE,
                    Anonymous: INPUT_0 {
                        mi: MOUSEINPUT { dx: ax, dy: ay, dwFlags: MOUSEEVENTF_MOVE | MOUSEEVENTF_ABSOLUTE, ..Default::default() },
                    },
                };
                let (d_flag, u_flag) = if matches!(action, InputAction::RightClick { .. }) {
                    (MOUSEEVENTF_RIGHTDOWN, MOUSEEVENTF_RIGHTUP)
                } else {
                    (MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP)
                };
                let down = INPUT {
                    r#type: INPUT_MOUSE,
                    Anonymous: INPUT_0 { mi: MOUSEINPUT { dwFlags: d_flag, ..Default::default() } },
                };
                let up = INPUT {
                    r#type: INPUT_MOUSE,
                    Anonymous: INPUT_0 { mi: MOUSEINPUT { dwFlags: u_flag, ..Default::default() } },
                };
                let seq = if matches!(action, InputAction::DoubleClick { .. }) {
                    vec![mv, down, up, down, up]
                } else {
                    vec![mv, down, up]
                };
                SendInput(&seq, std::mem::size_of::<INPUT>() as i32);
                Ok("clicked".into())
            }
            InputAction::TypeText { text } => {
                let mut inputs = Vec::with_capacity(text.len() * 2);
                for code in text.encode_utf16() {
                    inputs.push(INPUT {
                        r#type: INPUT_KEYBOARD,
                        Anonymous: INPUT_0 {
                            ki: KEYBDINPUT { wScan: code, dwFlags: KEYEVENTF_UNICODE, ..Default::default() },
                        },
                    });
                    inputs.push(INPUT {
                        r#type: INPUT_KEYBOARD,
                        Anonymous: INPUT_0 {
                            ki: KEYBDINPUT { wScan: code, dwFlags: KEYEVENTF_UNICODE | KEYEVENTF_KEYUP, ..Default::default() },
                        },
                    });
                }
                SendInput(&inputs, std::mem::size_of::<INPUT>() as i32);
                Ok(format!("typed:{} chars", text.chars().count()))
            }
            InputAction::Hotkey { keys } => {
                let mut vks = Vec::new();
                for k in keys {
                    let vk = match k.to_ascii_lowercase().as_str() {
                        "ctrl" | "control" => 0x11u16,
                        "shift" => 0x10u16,
                        "alt" => 0x12u16,
                        "win" | "meta" => 0x5Bu16,
                        "enter" | "return" => 0x0Du16,
                        "esc" | "escape" => 0x1Bu16,
                        "tab" => 0x09u16,
                        "space" => 0x20u16,
                        "backspace" => 0x08u16,
                        "delete" | "del" => 0x2Eu16,
                        "left" => 0x25u16,
                        "up" => 0x26u16,
                        "right" => 0x27u16,
                        "down" => 0x28u16,
                        "home" => 0x24u16,
                        "end" => 0x23u16,
                        "pageup" => 0x21u16,
                        "pagedown" => 0x22u16,
                        "f1" => 0x70u16, "f2" => 0x71u16, "f3" => 0x72u16, "f4" => 0x73u16,
                        "f5" => 0x74u16, "f6" => 0x75u16, "f7" => 0x76u16, "f8" => 0x77u16,
                        "f9" => 0x78u16, "f10" => 0x79u16, "f11" => 0x7Au16, "f12" => 0x7Bu16,
                        s if s.len() == 1 => s.as_bytes()[0].to_ascii_uppercase() as u16,
                        _ => return Err(format!("Unsupported key: {k}")),
                    };
                    vks.push(VIRTUAL_KEY(vk));
                }
                let mut inputs = Vec::new();
                for &vk in &vks {
                    inputs.push(INPUT {
                        r#type: INPUT_KEYBOARD,
                        Anonymous: INPUT_0 { ki: KEYBDINPUT { wVk: vk, ..Default::default() } },
                    });
                }
                for &vk in vks.iter().rev() {
                    inputs.push(INPUT {
                        r#type: INPUT_KEYBOARD,
                        Anonymous: INPUT_0 {
                            ki: KEYBDINPUT { wVk: vk, dwFlags: KEYEVENTF_KEYUP, ..Default::default() },
                        },
                    });
                }
                SendInput(&inputs, std::mem::size_of::<INPUT>() as i32);
                Ok("hotkey_sent".into())
            }
            InputAction::Scroll { dy, .. } => {
                let scroll = INPUT {
                    r#type: INPUT_MOUSE,
                    Anonymous: INPUT_0 {
                        mi: MOUSEINPUT { mouseData: (*dy * 120) as u32, dwFlags: MOUSEEVENTF_WHEEL, ..Default::default() },
                    },
                };
                SendInput(&[scroll], std::mem::size_of::<INPUT>() as i32);
                Ok("scrolled".into())
            }
        }
    }
}

#[cfg(windows)]
fn win_clipboard_read() -> Result<String, String> {
    use windows::Win32::Foundation::HGLOBAL;
    use windows::Win32::System::DataExchange::{CloseClipboard, GetClipboardData, OpenClipboard};
    use windows::Win32::System::Memory::{GlobalLock, GlobalUnlock};

    const CF_UNICODETEXT: u32 = 13;
    unsafe {
        OpenClipboard(None).map_err(|e| format!("OpenClipboard failed: {e}"))?;
        let handle = GetClipboardData(CF_UNICODETEXT);
        let result = match handle {
            Ok(h) => {
                let hg = HGLOBAL(h.0);
                let ptr = GlobalLock(hg) as *const u16;
                if ptr.is_null() {
                    Ok(String::new())
                } else {
                    let mut len = 0usize;
                    while *ptr.add(len) != 0 && len < 65536 {
                        len += 1;
                    }
                    let slice = std::slice::from_raw_parts(ptr, len);
                    let s = String::from_utf16_lossy(slice);
                    let _ = GlobalUnlock(hg);
                    Ok(s)
                }
            }
            Err(_) => Ok(String::new()),
        };
        let _ = CloseClipboard();
        result
    }
}

#[cfg(windows)]
fn win_clipboard_write(text: &str) -> Result<(), String> {
    use windows::Win32::Foundation::{HANDLE, HGLOBAL};
    use windows::Win32::System::DataExchange::{
        CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData,
    };
    use windows::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE};

    const CF_UNICODETEXT: u32 = 13;
    let wide: Vec<u16> = text.encode_utf16().chain(std::iter::once(0)).collect();
    let bytes = wide.len() * 2;
    unsafe {
        OpenClipboard(None).map_err(|e| format!("OpenClipboard failed: {e}"))?;
        let _ = EmptyClipboard();
        let hmem: HGLOBAL = GlobalAlloc(GMEM_MOVEABLE, bytes).map_err(|e| e.to_string())?;
        let ptr = GlobalLock(hmem) as *mut u16;
        std::ptr::copy_nonoverlapping(wide.as_ptr(), ptr, wide.len());
        let _ = GlobalUnlock(hmem);
        SetClipboardData(CF_UNICODETEXT, HANDLE(hmem.0)).map_err(|e| e.to_string())?;
        let _ = CloseClipboard();
    }
    Ok(())
}

#[cfg(windows)]
fn win_shell_open(target: &str) -> Result<(), String> {
    use windows::core::PCWSTR;
    use windows::Win32::UI::Shell::ShellExecuteW;
    use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

    let op: Vec<u16> = "open".encode_utf16().chain(std::iter::once(0)).collect();
    let file: Vec<u16> = target.encode_utf16().chain(std::iter::once(0)).collect();
    let res = unsafe {
        ShellExecuteW(None, PCWSTR(op.as_ptr()), PCWSTR(file.as_ptr()), PCWSTR::null(), PCWSTR::null(), SW_SHOWNORMAL)
    };
    if (res.0 as isize) <= 32 {
        return Err(format!("ShellExecuteW failed with code {}", res.0 as isize));
    }
    Ok(())
}

/// Safely opens an http/https URL in the user's default browser without spawning a shell.
pub fn open_url_external(url: &str) -> Result<(), String> {
    let trimmed = url.trim();
    if !(trimmed.starts_with("https://") || trimmed.starts_with("http://")) {
        return Err("Only http:// and https:// URLs are allowed".into());
    }
    #[cfg(windows)]
    {
        return win_shell_open(trimmed);
    }
    #[cfg(not(windows))]
    {
        Ok(())
    }
}

/// Opens a local directory in Windows Explorer without spawning a shell.
pub fn open_folder_external(path: &std::path::Path) -> Result<(), String> {
    let _ = std::fs::create_dir_all(path);
    #[cfg(windows)]
    {
        return win_shell_open(&path.to_string_lossy());
    }
    #[cfg(not(windows))]
    {
        let _ = path;
        Ok(())
    }
}

/// Reads the current global cursor position in physical screen coordinates.
pub fn get_cursor_pos() -> Option<(i32, i32)> {
    #[cfg(windows)]
    {
        use windows::Win32::Foundation::POINT;
        use windows::Win32::UI::WindowsAndMessaging::GetCursorPos;
        let mut pt = POINT::default();
        unsafe {
            if GetCursorPos(&mut pt).is_ok() {
                return Some((pt.x, pt.y));
            }
        }
        None
    }
    #[cfg(not(windows))]
    {
        None
    }
}

/// Configures `HKCU\Software\Microsoft\Windows\CurrentVersion\Run\koko` for Start-with-Windows.
pub fn set_autostart(enabled: bool) -> Result<(), String> {
    #[cfg(windows)]
    {
        use windows::core::PCWSTR;
        use windows::Win32::System::Registry::{
            RegCloseKey, RegCreateKeyExW, RegDeleteValueW, RegSetValueExW, HKEY, HKEY_CURRENT_USER,
            KEY_SET_VALUE, REG_OPTION_NON_VOLATILE, REG_SZ,
        };

        let subkey: Vec<u16> = "Software\\Microsoft\\Windows\\CurrentVersion\\Run"
            .encode_utf16()
            .chain(std::iter::once(0))
            .collect();
        let val_name: Vec<u16> = "koko".encode_utf16().chain(std::iter::once(0)).collect();
        let mut hkey = HKEY::default();

        unsafe {
            let status = RegCreateKeyExW(
                HKEY_CURRENT_USER,
                PCWSTR(subkey.as_ptr()),
                0,
                PCWSTR::null(),
                REG_OPTION_NON_VOLATILE,
                KEY_SET_VALUE,
                None,
                &mut hkey,
                None,
            );
            if status.is_err() {
                return Err(format!("RegCreateKeyExW failed: {status:?}"));
            }
            if enabled {
                let exe = std::env::current_exe()
                    .map_err(|e| format!("Failed to locate koko.exe: {e}"))?;
                let cmd_str = format!("\"{}\" --minimized", exe.to_string_lossy());
                let wide: Vec<u16> = cmd_str.encode_utf16().chain(std::iter::once(0)).collect();
                let bytes = std::slice::from_raw_parts(wide.as_ptr() as *const u8, wide.len() * 2);
                let set_res = RegSetValueExW(hkey, PCWSTR(val_name.as_ptr()), 0, REG_SZ, Some(bytes));
                let _ = RegCloseKey(hkey);
                if set_res.is_err() {
                    return Err(format!("RegSetValueExW failed: {set_res:?}"));
                }
            } else {
                let _ = RegDeleteValueW(hkey, PCWSTR(val_name.as_ptr()));
                let _ = RegCloseKey(hkey);
            }
        }
        return Ok(());
    }
    #[cfg(not(windows))]
    {
        let _ = enabled;
        Ok(())
    }
}

pub fn is_autostart_enabled() -> bool {
    #[cfg(windows)]
    {
        use windows::core::PCWSTR;
        use windows::Win32::System::Registry::{
            RegCloseKey, RegOpenKeyExW, RegQueryValueExW, HKEY, HKEY_CURRENT_USER, KEY_QUERY_VALUE,
        };
        let subkey: Vec<u16> = "Software\\Microsoft\\Windows\\CurrentVersion\\Run"
            .encode_utf16()
            .chain(std::iter::once(0))
            .collect();
        let val_name: Vec<u16> = "koko".encode_utf16().chain(std::iter::once(0)).collect();
        let mut hkey = HKEY::default();
        unsafe {
            if RegOpenKeyExW(HKEY_CURRENT_USER, PCWSTR(subkey.as_ptr()), 0, KEY_QUERY_VALUE, &mut hkey).is_err() {
                return false;
            }
            let ok = RegQueryValueExW(hkey, PCWSTR(val_name.as_ptr()), None, None, None, None).is_ok();
            let _ = RegCloseKey(hkey);
            return ok;
        }
    }
    #[cfg(not(windows))]
    {
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn open_target_blocks_shell_injection() {
        assert!(open_target("notepad & calc").is_err());
        assert!(open_target("https://example.com; rm -rf /").is_err());
        assert!(open_target("https://example.com").is_ok());
        assert!(open_target("notepad").is_ok());
    }

    #[test]
    fn norm_to_screen_clamps_and_maps_accurately() {
        let (x0, y0) = norm_to_screen(-50.0, 0.0);
        assert_eq!((x0, y0), (0, 0));
        let (xm, ym) = norm_to_screen(500.0, 500.0);
        assert_eq!((xm, ym), (640, 400));
        let (x1, y1) = norm_to_screen(1200.0, 1000.0);
        assert_eq!((x1, y1), (1279, 799));
    }

    #[test]
    fn execute_agent_tool_enforces_action_permission_and_allows_visuals() {
        let state = AppState::new("tok".into());
        let (res_blocked, _) = execute_agent_tool(&state, "click_at", &json!({ "x": 500, "y": 500 }), false);
        assert_eq!(res_blocked["ok"], false);

        let (res_vis, _) = execute_agent_tool(
            &state,
            "show_visual",
            &json!({ "topic": "Test", "cards": [{ "kind": "takeaway", "title": "Hi", "body": "Ok" }] }),
            false,
        );
        assert_eq!(res_vis["ok"], true);
        assert_eq!(res_vis["cards"], 1);
    }
}
