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

fn expand_app_alias_for_window(query: &str) -> Vec<String> {
    let ql = query.trim().to_ascii_lowercase();
    let mut cands = vec![ql.clone()];
    match ql.as_str() {
        "vscode" | "vs code" | "code" => cands.push("visual studio code".into()),
        "chrome" | "browser" => cands.push("google chrome".into()),
        "edge" => cands.push("microsoft edge".into()),
        "explorer" | "files" => cands.push("file explorer".into()),
        "terminal" | "wt" => {
            cands.push("windows terminal".into());
            cands.push("powershell".into());
        }
        "task manager" | "taskmgr" => cands.push("task manager".into()),
        "calc" => cands.push("calculator".into()),
        _ => {}
    }
    cands
}

pub fn focus_window(hwnd: Option<u64>, query: Option<&str>) -> Result<WindowInfo, String> {
    let windows = list_windows(40);
    let target = if let Some(h) = hwnd {
        windows.into_iter().find(|w| w.hwnd == h)
    } else if let Some(q) = query {
        let aliases = expand_app_alias_for_window(q);
        windows.into_iter().find(|w| {
            let tl = w.title.to_ascii_lowercase();
            aliases.iter().any(|a| !a.is_empty() && tl.contains(a.as_str()))
        })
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

pub fn control_window(action: &str, query: Option<&str>) -> Result<WindowInfo, String> {
    let act = action.trim().to_ascii_lowercase();
    if act == "minimize_all" {
        #[cfg(windows)]
        {
            win_minimize_all()?;
        }
        return Ok(WindowInfo {
            hwnd: 0,
            title: "Desktop".into(),
            rect: HitRect { x: 0.0, y: 0.0, w: 0.0, h: 0.0 },
        });
    }

    let target = match query.map(str::trim).filter(|s| !s.is_empty()) {
        Some(q) => {
            let windows = list_windows(40);
            let aliases = expand_app_alias_for_window(q);
            windows
                .into_iter()
                .find(|w| {
                    let tl = w.title.to_ascii_lowercase();
                    aliases.iter().any(|a| !a.is_empty() && tl.contains(a.as_str()))
                })
                .ok_or_else(|| format!("No open window matching '{q}'"))?
        }
        None => active_window().ok_or_else(|| "No active window found".to_string())?,
    };

    #[cfg(windows)]
    {
        win_control_window(target.hwnd, &act)?;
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

fn looks_like_bare_domain(s: &str) -> bool {
    if s.contains(' ') || s.contains('\\') || s.contains(':') {
        return false;
    }
    let host = s.split('/').next().unwrap_or(s).to_ascii_lowercase();
    let tlds = [".com", ".org", ".net", ".io", ".dev", ".ai", ".edu", ".gov", ".app", ".co"];
    host.contains('.') && tlds.iter().any(|tld| host.ends_with(tld))
}

/// 4-tier smart target resolver:
///   1. URLs / bare domains / `ms-settings:` URIs
///   2. Learned local app paths from `brain.json`
///   3. Built-in dictionary for user folders, Windows Settings pages, and common executables
///   4. Start Menu `.lnk` and `%LOCALAPPDATA%\Programs` search (Windows only)
pub fn resolve_open_target(raw: &str) -> Result<String, String> {
    let clean = raw.trim();
    if clean.is_empty() {
        return Err("Empty target".into());
    }
    let is_url = clean.starts_with("https://") || clean.starts_with("http://");
    let is_settings_uri = clean.starts_with("ms-settings:");
    let hard_bad = [';', '|', '`', '$', '\n', '\r', '>', '<'];
    if clean.chars().any(|c| hard_bad.contains(&c)) {
        return Err("Blocked unsafe characters in open target".into());
    }
    if !is_url && clean.contains('&') {
        return Err("Blocked unsafe characters in open target".into());
    }

    // Tier 1: Direct URLs, bare domains, and ms-settings URIs
    if is_url || is_settings_uri {
        return Ok(clean.to_string());
    }
    if looks_like_bare_domain(clean) {
        return Ok(format!("https://{clean}"));
    }

    // Reject weird punctuation in app names/paths
    let is_safe_app = clean.chars().all(|c| {
        c.is_ascii_alphanumeric()
            || matches!(c, '.' | '-' | '_' | ' ' | '\\' | ':' | '/' | '(' | ')' | '%')
    });
    if !is_safe_app {
        return Err("Only http(s) URLs, ms-settings URIs, or plain app names/paths are allowed".into());
    }

    let key = clean.to_ascii_lowercase();

    // Tier 2: Learned local app path from brain.json
    if let Some(learned) = memory::lookup_learned_app(&key) {
        #[cfg(windows)]
        if std::path::Path::new(&learned).exists() || learned.starts_with("ms-settings:") {
            return Ok(learned);
        }
        #[cfg(not(windows))]
        return Ok(learned);
    }

    // Tier 3: Built-in dictionary (folders, Windows Settings pages, common apps)
    let mapped: Option<String> = match key.as_str() {
        "downloads" | "download folder" => dirs::download_dir().map(|p| p.to_string_lossy().to_string()),
        "documents" | "docs" | "documents folder" => dirs::document_dir().map(|p| p.to_string_lossy().to_string()),
        "desktop" => dirs::desktop_dir().map(|p| p.to_string_lossy().to_string()),
        "pictures" | "photos" => dirs::picture_dir().map(|p| p.to_string_lossy().to_string()),
        "settings" | "windows settings" => Some("ms-settings:".into()),
        "bluetooth" | "bluetooth settings" => Some("ms-settings:bluetooth".into()),
        "wifi" | "wi-fi" | "wifi settings" => Some("ms-settings:network-wifi".into()),
        "network" | "network settings" => Some("ms-settings:network".into()),
        "sound" | "audio" | "sound settings" => Some("ms-settings:sound".into()),
        "display" | "display settings" => Some("ms-settings:display".into()),
        "apps" | "installed apps" => Some("ms-settings:appsfeatures".into()),
        "windows update" | "update" => Some("ms-settings:windowsupdate".into()),
        "vscode" | "vs code" | "visual studio code" | "code" => Some("code".into()),
        "chrome" | "google chrome" => Some("chrome".into()),
        "edge" | "microsoft edge" => Some("msedge".into()),
        "explorer" | "file explorer" | "files" => Some("explorer.exe".into()),
        "terminal" | "windows terminal" | "wt" => Some("wt.exe".into()),
        "powershell" => Some("powershell.exe".into()),
        "cmd" | "command prompt" => Some("cmd.exe".into()),
        "task manager" | "taskmgr" => Some("taskmgr.exe".into()),
        "calculator" | "calc" => Some("calc.exe".into()),
        "notepad" => Some("notepad.exe".into()),
        "paint" => Some("mspaint.exe".into()),
        "snipping tool" | "snip" => Some("ms-screenclip:".into()),
        _ => None,
    };
    if let Some(m) = mapped {
        return Ok(m);
    }

    // Tier 4: Search Start Menu .lnk shortcuts & %LOCALAPPDATA%\Programs on Windows
    #[cfg(windows)]
    if let Some(found) = win_find_installed_app(&key) {
        memory::record_app_launch(clean, &found);
        return Ok(found);
    }

    Ok(clean.to_string())
}

/// Safe app / URL opener — blocks shell metacharacters and arbitrary command chains.
pub fn open_target(target: &str) -> Result<String, String> {
    let resolved = resolve_open_target(target)?;
    #[cfg(windows)]
    {
        win_shell_open(&resolved)?;
    }
    memory::record_app_launch(target, &resolved);
    Ok(resolved)
}

/// Blocks clearly destructive or secret-exfiltrating CLI commands before execution.
pub fn is_safe_cli_command(cmd: &str) -> Result<(), String> {
    let trimmed = cmd.trim();
    if trimmed.is_empty() {
        return Err("Empty CLI command".into());
    }
    let lower = trimmed.to_ascii_lowercase();
    let blocked = [
        "format-volume",
        "clear-disk",
        "diskpart",
        "cipher /w",
        "bcdedit",
        "vssadmin delete",
        "reg delete hklm",
        "remove-item c:\\windows",
        "rm -rf /",
        "rd /s /q c:\\windows",
        "rmdir /s /q c:\\windows",
        "system32\\config",
        "/opt/antigravity/tokens",
        ":(){ :|:& };:",
    ];
    for pat in blocked {
        if lower.contains(pat) {
            return Err(format!("Blocked unsafe CLI pattern: {pat}"));
        }
    }
    if (lower.contains("remove-item") || lower.contains("del ") || lower.contains("rd "))
        && lower.contains("system32")
    {
        return Err("Blocked command targeting System32".into());
    }
    Ok(())
}

/// Runs a short-lived PowerShell command (12s timeout, hidden console window on Windows).
pub fn run_cli_sync(command: &str, cwd: Option<&str>) -> Value {
    use std::io::Read;
    use std::process::{Command, Stdio};
    use std::time::{Duration, Instant};

    if let Err(e) = is_safe_cli_command(command) {
        memory::record_cli_outcome(command, false, &e);
        return json!({ "ok": false, "error": e, "exit_code": -1, "stdout": "", "stderr": e });
    }

    #[cfg(windows)]
    let mut cmd = {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        let mut c = Command::new("powershell.exe");
        c.args(["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-Command", command]);
        c.creation_flags(CREATE_NO_WINDOW);
        c
    };
    #[cfg(not(windows))]
    let mut cmd = {
        let mut c = Command::new("sh");
        c.args(["-c", command]);
        c
    };

    if let Some(dir) = cwd.map(str::trim).filter(|s| !s.is_empty()) {
        if std::path::Path::new(dir).is_dir() {
            cmd.current_dir(dir);
        }
    }
    cmd.stdout(Stdio::piped()).stderr(Stdio::piped());

    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => {
            let msg = format!("Failed launching shell: {e}");
            memory::record_cli_outcome(command, false, &msg);
            return json!({ "ok": false, "error": msg, "exit_code": -1, "stdout": "", "stderr": msg });
        }
    };

    let stdout_handle = child.stdout.take().map(|mut out| {
        std::thread::spawn(move || {
            let mut buf = String::new();
            let _ = out.read_to_string(&mut buf);
            buf
        })
    });
    let stderr_handle = child.stderr.take().map(|mut err| {
        std::thread::spawn(move || {
            let mut buf = String::new();
            let _ = err.read_to_string(&mut buf);
            buf
        })
    });

    let start = Instant::now();
    let timeout = Duration::from_secs(12);
    let mut timed_out = false;
    let status = loop {
        match child.try_wait() {
            Ok(Some(st)) => break Some(st),
            Ok(None) => {
                if start.elapsed() >= timeout {
                    let _ = child.kill();
                    let _ = child.wait();
                    timed_out = true;
                    break None;
                }
                std::thread::sleep(Duration::from_millis(30));
            }
            Err(_) => break None,
        }
    };

    let stdout = stdout_handle
        .and_then(|h| h.join().ok())
        .unwrap_or_default();
    let stderr = stderr_handle
        .and_then(|h| h.join().ok())
        .unwrap_or_default();

    let exit_code = status.and_then(|s| s.code()).unwrap_or(-1);
    let ok = !timed_out && exit_code == 0;
    let out_trunc = memory::truncate_chars(stdout.trim(), 2400);
    let err_trunc = memory::truncate_chars(stderr.trim(), 1200);
    memory::record_cli_outcome(
        command,
        ok,
        if timed_out {
            "timed out after 12s"
        } else if !err_trunc.is_empty() {
            &err_trunc
        } else {
            &out_trunc
        },
    );

    json!({
        "ok": ok,
        "exit_code": exit_code,
        "timed_out": timed_out,
        "stdout": out_trunc,
        "stderr": err_trunc,
    })
}

/// Normalizes annotation payloads (`callout`, `arrow`, `text`, `circle`, `box`, `pin`),
/// snaps named `target` elements via UIA, and auto-generates unobstructed arrow tails when omitted.
pub fn normalize_annotations(items: Vec<Value>) -> Vec<Value> {
    let mut out = Vec::new();
    for raw in items.into_iter().take(12) {
        let Some(obj) = raw.as_object() else { continue };
        let raw_kind = obj
            .get("kind")
            .or_else(|| obj.get("type"))
            .and_then(|v| v.as_str())
            .unwrap_or("callout")
            .trim()
            .to_ascii_lowercase();
        let kind = match raw_kind.as_str() {
            "arrow" => "arrow",
            "callout" | "pointer" => "callout",
            "text" | "note" | "explain" => "text",
            "circle" | "ring" => "circle",
            "box" | "rect" | "highlight" => "box",
            "pin" => "pin",
            _ => "callout",
        };

        let mut x = obj.get("x").and_then(|v| v.as_f64());
        let mut y = obj.get("y").and_then(|v| v.as_f64());
        let mut x2 = obj.get("x2").and_then(|v| v.as_f64());
        let mut y2 = obj.get("y2").and_then(|v| v.as_f64());
        let mut w = obj.get("w").and_then(|v| v.as_f64());
        let mut h = obj.get("h").and_then(|v| v.as_f64());

        let label = obj
            .get("label")
            .or_else(|| obj.get("text"))
            .or_else(|| obj.get("body"))
            .and_then(|v| v.as_str())
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        let title = obj
            .get("title")
            .and_then(|v| v.as_str())
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        let target_name = obj
            .get("target")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty());

        // Snap to native UIA element when target is provided (or x/y omitted with label)
        let snap_query = target_name.or_else(|| {
            if x.is_none() || y.is_none() {
                label.as_deref()
            } else {
                None
            }
        });
        if let Some(q) = snap_query {
            if let Some(el) = crate::uia::find_element_for_annotation(q) {
                if kind == "box" {
                    x = Some(el.box_norm[0] as f64);
                    y = Some(el.box_norm[1] as f64);
                    w = Some(el.box_norm[2] as f64);
                    h = Some(el.box_norm[3] as f64);
                } else {
                    x = Some(el.nx as f64);
                    y = Some(el.ny as f64);
                }
            }
        }

        let mut tx = x.unwrap_or(500.0).clamp(15.0, 985.0);
        let mut ty = y.unwrap_or(450.0).clamp(20.0, 960.0);

        // If `arrow` omits x2/y2, treat (x, y) as the target TIP and auto-place a clear tail!
        if kind == "arrow" && (x2.is_none() || y2.is_none()) {
            let tip_x = tx;
            let tip_y = ty;
            let tail_dx = if tip_x > 560.0 { -130.0 } else { 130.0 };
            let tail_dy = if tip_y < 240.0 { 95.0 } else { -85.0 };
            tx = (tip_x + tail_dx).clamp(30.0, 970.0);
            ty = (tip_y + tail_dy).clamp(30.0, 820.0);
            x2 = Some(tip_x);
            y2 = Some(tip_y);
        }

        let mut item = json!({
            "kind": kind,
            "x": tx,
            "y": ty,
        });
        if let Some(v) = x2 {
            item["x2"] = json!(v.clamp(10.0, 990.0));
        }
        if let Some(v) = y2 {
            item["y2"] = json!(v.clamp(10.0, 980.0));
        }
        if let Some(v) = w {
            item["w"] = json!(v.clamp(20.0, 960.0));
        }
        if let Some(v) = h {
            item["h"] = json!(v.clamp(16.0, 900.0));
        }
        if let Some(r) = obj.get("r").and_then(|v| v.as_f64()) {
            item["r"] = json!(r.clamp(14.0, 350.0));
        }
        if let Some(t) = title {
            item["title"] = json!(t);
        }
        if let Some(l) = label {
            item["label"] = json!(l);
        }
        out.push(item);
    }
    out
}

/// Pause overlay click-through capture briefly so Koko's own SendInput clicks pass cleanly to the app below.
fn pause_clickthrough(state: &AppState, ms: u64) {
    state
        .clickthrough_pause_until_ms
        .store(now_epoch_ms().saturating_add(ms), Ordering::SeqCst);
}

fn attach_post_action(mut res: Value) -> (Value, Option<String>) {
    #[cfg(windows)]
    std::thread::sleep(std::time::Duration::from_millis(150));

    let active = active_window().map(|w| w.title).unwrap_or_default();
    let ui_elements = crate::uia::snapshot_window_elements(None, 24);
    if let Some(obj) = res.as_object_mut() {
        obj.insert(
            "post_action".into(),
            json!({
                "active_window": active,
                "ui_elements": ui_elements,
            }),
        );
    }
    let jpg = capture::capture_screen_compact(None, 1024, 72)
        .ok()
        .map(|enc| enc.base64_jpeg);
    (res, jpg)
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
            let open_wins: Vec<String> = list_windows(8)
                .into_iter()
                .map(|w| memory::truncate_chars(&w.title, 60))
                .collect();
            let ui_elements = crate::uia::snapshot_window_elements(active.as_ref().map(|w| w.hwnd), 36);
            match capture::capture_screen_compact(None, 1024, 72) {
                Ok(enc) => {
                    let meta = json!({
                        "ok": true,
                        "screen_w": sw,
                        "screen_h": sh,
                        "dhash": enc.dhash,
                        "active_window": active.map(|w| w.title).unwrap_or_default(),
                        "open_windows": open_wins,
                        "ui_elements": ui_elements,
                        "note": "Prefer interact_ui with an element name from ui_elements; coords are normalized 0..1000."
                    });
                    (meta, Some(enc.base64_jpeg))
                }
                Err(e) => (json!({ "ok": false, "error": e }), None),
            }
        }
        "show_visual" => {
            let mut deck = normalize_deck(args.clone());
            if let Some(obj) = deck.as_object_mut() {
                obj.insert("source".into(), json!("gemini"));
            }
            let card_count = deck["cards"].as_array().map(|a| a.len()).unwrap_or(0);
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
            let raw_items = args["items"].as_array().cloned().unwrap_or_default();
            let items = normalize_annotations(raw_items);
            let ttl_sec = args["ttl_sec"].as_u64().unwrap_or(14).clamp(2, 60);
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
            let items: Vec<Value> = list_windows(16)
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
                    attach_post_action(json!({ "ok": true, "window": win.title }))
                }
                Err(e) => (json!({ "ok": false, "error": e }), None),
            }
        }
        "control_window" => {
            if !allow_actions {
                return (json!({ "ok": false, "error": "Screen actions are disabled by the user." }), None);
            }
            let action = args["action"].as_str().unwrap_or("focus");
            let query = args["query"].as_str();
            match control_window(action, query) {
                Ok(win) => {
                    state.emit_event(
                        "koko://action",
                        json!({ "label": format!("{} {}", action, memory::truncate_chars(&win.title, 28)) }),
                    );
                    attach_post_action(json!({ "ok": true, "action": action, "window": win.title }))
                }
                Err(e) => (json!({ "ok": false, "error": e }), None),
            }
        }
        "interact_ui" => {
            if !allow_actions {
                return (json!({ "ok": false, "error": "Screen actions are disabled by the user." }), None);
            }
            let target = args["target"].as_str().unwrap_or("");
            let role = args["role"].as_str();
            let window = args["window"].as_str();
            let action = args["action"].as_str().unwrap_or("click");
            let value = args["value"].as_str();
            let press_enter = args["press_enter"].as_bool().unwrap_or(false);

            pause_clickthrough(state, 320);
            match crate::uia::interact_element(target, role, window, action, value, press_enter) {
                Ok(el) => {
                    let active_title = active_window().map(|w| w.title).unwrap_or_default();
                    memory::record_ui_success(&active_title, &el.role, &el.name, el.nx, el.ny);
                    state.emit_event(
                        "koko://action-ripple",
                        json!({ "kind": action, "nx": el.nx, "ny": el.ny, "label": format!("{} {}", action, memory::truncate_chars(&el.name, 24)) }),
                    );
                    attach_post_action(json!({ "ok": true, "element": el }))
                }
                Err(e) => (json!({ "ok": false, "error": e }), None),
            }
        }
        "run_cli" => {
            if !allow_actions {
                return (json!({ "ok": false, "error": "Screen actions are disabled by the user." }), None);
            }
            let command = args["command"].as_str().unwrap_or("");
            let cwd = args["cwd"].as_str();
            state.emit_event(
                "koko://action",
                json!({ "label": format!("CLI: {}", memory::truncate_chars(command, 32)) }),
            );
            (run_cli_sync(command, cwd), None)
        }
        "remember_fact" => {
            let fact = args["fact"].as_str().unwrap_or("");
            let category = args["category"].as_str().unwrap_or("note");
            if fact.trim().is_empty() {
                return (json!({ "ok": false, "error": "fact is empty" }), None);
            }
            match memory::remember_fact(fact, category) {
                Ok(item) => (json!({ "ok": true, "fact": item }), None),
                Err(e) => (json!({ "ok": false, "error": e }), None),
            }
        }
        "recall_memory" => {
            let query = args["query"].as_str().unwrap_or("");
            let limit = args["limit"].as_u64().unwrap_or(8) as usize;
            (json!({ "ok": true, "results": memory::recall_query(query, limit) }), None)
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
                Ok(detail) => attach_post_action(json!({ "ok": true, "detail": detail, "px": px, "py": py })),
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
                Ok(detail) => attach_post_action(json!({ "ok": true, "detail": detail })),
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
                Ok(detail) => attach_post_action(json!({ "ok": true, "detail": detail })),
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
                    attach_post_action(json!({ "ok": true, "opened": opened }))
                }
                Err(e) => (json!({ "ok": false, "error": e }), None),
            }
        }
        _ => (json!({ "ok": false, "error": format!("Unknown tool: {name}") }), None),
    }
}

/// Bulletproof normalizer ensuring Gemini Live, REST ask_koko, and MCP decks ALWAYS render rich cards.
pub fn normalize_deck(raw: Value) -> Value {
    let topic = raw["topic"]
        .as_str()
        .or_else(|| raw["title"].as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("Visual Note")
        .to_string();
    let say = raw["say"]
        .as_str()
        .or_else(|| raw["summary"].as_str())
        .map(str::trim)
        .unwrap_or("")
        .to_string();
    let id = raw["id"]
        .as_str()
        .filter(|s| !s.trim().is_empty())
        .map(|s| s.to_string())
        .unwrap_or_else(|| uuid::Uuid::new_v4().to_string());
    let source = raw["source"].as_str().unwrap_or("gemini").to_string();
    let checked = raw["checked_by_code"].as_bool().unwrap_or(false);

    let raw_cards = raw["cards"].as_array().cloned().unwrap_or_default();
    let mut cards = Vec::new();

    let to_text = |v: &Value| -> String {
        match v {
            Value::String(s) => s.trim().to_string(),
            Value::Number(n) => n.to_string(),
            Value::Bool(b) => b.to_string(),
            Value::Array(arr) => arr
                .iter()
                .filter_map(|x| match x {
                    Value::String(s) if !s.trim().is_empty() => Some(format!("• {}", s.trim())),
                    Value::Number(n) => Some(format!("• {n}")),
                    _ => None,
                })
                .collect::<Vec<_>>()
                .join("\n"),
            _ => String::new(),
        }
    };

    for item in raw_cards.into_iter().take(3) {
        let Some(obj) = item.as_object() else {
            if let Some(s) = item.as_str().filter(|s| !s.trim().is_empty()) {
                cards.push(json!({
                    "kind": "takeaway",
                    "title": topic,
                    "body": s.trim(),
                }));
            }
            continue;
        };

        let title = obj
            .get("title")
            .or_else(|| obj.get("heading"))
            .or_else(|| obj.get("name"))
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(&topic)
            .to_string();

        let raw_kind = obj
            .get("kind")
            .or_else(|| obj.get("type"))
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .trim()
            .to_ascii_lowercase();

        let kind = match raw_kind.as_str() {
            "takeaway" | "summary" | "note" | "card" | "key_takeaway" => "takeaway",
            "diagram" | "flow" | "graph" | "timeline" | "bars" | "chart" => "diagram",
            "table" | "comparison" => "table",
            "formula" | "math" | "calc" => "formula",
            "code_diff" | "diff" | "code" => "code_diff",
            _ if obj.contains_key("before") || obj.contains_key("after") => "code_diff",
            _ if obj.contains_key("columns") || obj.contains_key("rows") => "table",
            _ if obj.contains_key("expression") && obj.contains_key("vars") => "formula",
            _ if obj.contains_key("nodes") => "diagram",
            _ => "takeaway",
        };

        let make_takeaway = || {
            let body_cand = obj
                .get("body")
                .or_else(|| obj.get("content"))
                .or_else(|| obj.get("text"))
                .or_else(|| obj.get("summary"))
                .or_else(|| obj.get("description"))
                .or_else(|| obj.get("points"))
                .or_else(|| obj.get("bullets"))
                .map(to_text)
                .unwrap_or_default();
            let body = if !body_cand.is_empty() {
                body_cand
            } else if !say.is_empty() {
                say.clone()
            } else {
                title.clone()
            };
            let accent = obj
                .get("accent")
                .or_else(|| obj.get("badge"))
                .or_else(|| obj.get("callout"))
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty());
            let mut c = json!({
                "kind": "takeaway",
                "title": title,
                "body": body,
            });
            if let Some(a) = accent {
                c["accent"] = json!(a);
            }
            c
        };

        let mut normalized = match kind {
            "diagram" => {
                let variant = match obj
                    .get("variant")
                    .and_then(|v| v.as_str())
                    .unwrap_or(raw_kind.as_str())
                    .to_ascii_lowercase()
                    .as_str()
                {
                    "timeline" => "timeline",
                    "bars" | "chart" => "bars",
                    "graph" => "graph",
                    "annotated" => "annotated",
                    _ => "flow",
                };
                let nodes: Vec<Value> = obj
                    .get("nodes")
                    .and_then(|n| n.as_array())
                    .map(|arr| {
                        arr.iter()
                            .enumerate()
                            .filter_map(|(i, n)| {
                                let no = n.as_object()?;
                                let label = no
                                    .get("label")
                                    .or_else(|| no.get("title"))
                                    .or_else(|| no.get("name"))
                                    .map(to_text)
                                    .unwrap_or_default();
                                if label.is_empty() {
                                    return None;
                                }
                                let detail = no
                                    .get("detail")
                                    .or_else(|| no.get("description"))
                                    .or_else(|| no.get("text"))
                                    .map(to_text)
                                    .unwrap_or_default();
                                let mut out = json!({
                                    "id": no.get("id").map(to_text).filter(|s| !s.is_empty()).unwrap_or_else(|| (i + 1).to_string()),
                                    "label": label,
                                    "detail": detail,
                                });
                                if let Some(val) = no.get("value").and_then(|v| v.as_f64()) {
                                    out["value"] = json!(val);
                                }
                                if let Some(hl) = no.get("highlight").and_then(|v| v.as_bool()) {
                                    out["highlight"] = json!(hl);
                                }
                                Some(out)
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                if nodes.is_empty() {
                    make_takeaway()
                } else {
                    json!({
                        "kind": "diagram",
                        "variant": variant,
                        "title": title,
                        "nodes": nodes,
                    })
                }
            }
            "table" => {
                let columns: Vec<String> = obj
                    .get("columns")
                    .and_then(|c| c.as_array())
                    .map(|arr| arr.iter().map(to_text).filter(|s| !s.is_empty()).collect())
                    .unwrap_or_default();
                let rows: Vec<Vec<String>> = obj
                    .get("rows")
                    .and_then(|r| r.as_array())
                    .map(|arr| {
                        arr.iter()
                            .filter_map(|row| {
                                row.as_array()
                                    .map(|cells| cells.iter().map(to_text).collect::<Vec<_>>())
                            })
                            .filter(|r| !r.is_empty())
                            .collect()
                    })
                    .unwrap_or_default();
                if columns.is_empty() || rows.is_empty() {
                    make_takeaway()
                } else {
                    let mut c = json!({
                        "kind": "table",
                        "title": title,
                        "columns": columns,
                        "rows": rows,
                    });
                    if let Some(hr) = obj.get("highlight_row").and_then(|v| v.as_i64()) {
                        c["highlight_row"] = json!(hr);
                    }
                    c
                }
            }
            "formula" => {
                let expression = obj
                    .get("expression")
                    .and_then(|v| v.as_str())
                    .map(str::trim)
                    .unwrap_or("");
                let vars: Vec<Value> = obj
                    .get("vars")
                    .and_then(|v| v.as_array())
                    .map(|arr| {
                        arr.iter()
                            .filter_map(|v| {
                                let vo = v.as_object()?;
                                let name = vo.get("name").and_then(|s| s.as_str())?.trim();
                                let min = vo.get("min").and_then(|n| n.as_f64()).unwrap_or(0.0);
                                let max = vo.get("max").and_then(|n| n.as_f64()).unwrap_or(100.0);
                                let def = vo.get("default").and_then(|n| n.as_f64()).unwrap_or((min + max) * 0.5);
                                let step = vo.get("step").and_then(|n| n.as_f64()).filter(|&s| s > 0.0).unwrap_or(1.0);
                                let mut out = json!({
                                    "name": name,
                                    "label": vo.get("label").and_then(|s| s.as_str()).unwrap_or(name),
                                    "min": min,
                                    "max": max.max(min + step),
                                    "step": step,
                                    "default": def.clamp(min, max.max(min + step)),
                                });
                                if let Some(u) = vo.get("unit").and_then(|s| s.as_str()) {
                                    out["unit"] = json!(u);
                                }
                                Some(out)
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                if expression.is_empty() || vars.is_empty() {
                    make_takeaway()
                } else {
                    let display = obj
                        .get("display")
                        .and_then(|v| v.as_str())
                        .filter(|s| !s.trim().is_empty())
                        .unwrap_or(expression);
                    let mut c = json!({
                        "kind": "formula",
                        "title": title,
                        "expression": expression,
                        "display": display,
                        "vars": vars,
                    });
                    if let Some(u) = obj.get("unit").and_then(|s| s.as_str()) {
                        c["unit"] = json!(u);
                    }
                    if let Some(n) = obj.get("note").and_then(|s| s.as_str()) {
                        c["note"] = json!(n);
                    }
                    c
                }
            }
            "code_diff" => {
                let before = obj.get("before").map(to_text).unwrap_or_default();
                let after = obj
                    .get("after")
                    .or_else(|| obj.get("code"))
                    .map(to_text)
                    .unwrap_or_default();
                if before.is_empty() && after.is_empty() {
                    make_takeaway()
                } else {
                    let mut c = json!({
                        "kind": "code_diff",
                        "title": title,
                        "lang": obj.get("lang").and_then(|s| s.as_str()).unwrap_or("text"),
                        "before": before,
                        "after": after,
                    });
                    if let Some(n) = obj.get("note").and_then(|s| s.as_str()) {
                        c["note"] = json!(n);
                    }
                    c
                }
            }
            _ => make_takeaway(),
        };
        if let (Some(ax), Some(ay)) = (
            obj.get("anchor_x").and_then(|v| v.as_f64()),
            obj.get("anchor_y").and_then(|v| v.as_f64()),
        ) {
            normalized["anchor_x"] = json!(ax.clamp(0.0, 1000.0));
            normalized["anchor_y"] = json!(ay.clamp(0.0, 1000.0));
        }
        cards.push(normalized);
    }

    if cards.is_empty() && (!say.is_empty() || topic != "Visual Note") {
        cards.push(json!({
            "kind": "takeaway",
            "title": topic,
            "body": if say.is_empty() { topic.clone() } else { say.clone() },
        }));
    }

    json!({
        "id": id,
        "topic": topic,
        "say": say,
        "checked_by_code": checked,
        "source": source,
        "cards": cards,
    })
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
            "description": "Capture current screen image, open windows, and native UI Automation controls before clicking or answering."
        })),
        add_behavior(json!({
            "name": "show_visual",
            "description": "Show 1-3 crisp smart cards on the Koko overlay while explaining. Set anchor_x/anchor_y (0..1000) to place a card beside the relevant screen region.",
            "parameters": {
                "type": "OBJECT",
                "properties": {
                    "topic": { "type": "STRING", "description": "Short 2-5 word headline" },
                    "say": { "type": "STRING", "description": "Optional 1-sentence summary shown in HUD" },
                    "cards": {
                        "type": "ARRAY",
                        "items": {
                            "type": "OBJECT",
                            "properties": {
                                "kind": { "type": "STRING", "enum": ["takeaway", "diagram", "table", "formula", "code_diff"] },
                                "title": { "type": "STRING" },
                                "body": { "type": "STRING", "description": "Takeaway text (newline bullets allowed with '- ')" },
                                "accent": { "type": "STRING", "description": "Short highlight pill e.g. '+142% jump'" },
                                "anchor_x": { "type": "NUMBER", "description": "Optional 0..1000 screen X to place card nearby" },
                                "anchor_y": { "type": "NUMBER", "description": "Optional 0..1000 screen Y to place card nearby" },
                                "variant": { "type": "STRING", "enum": ["flow", "graph", "timeline", "bars"] },
                                "nodes": {
                                    "type": "ARRAY",
                                    "items": {
                                        "type": "OBJECT",
                                        "properties": {
                                            "id": { "type": "STRING" },
                                            "label": { "type": "STRING" },
                                            "value": { "type": "NUMBER" },
                                            "detail": { "type": "STRING" },
                                            "highlight": { "type": "BOOLEAN" }
                                        },
                                        "required": ["label"]
                                    }
                                },
                                "columns": { "type": "ARRAY", "items": { "type": "STRING" } },
                                "rows": { "type": "ARRAY", "items": { "type": "ARRAY", "items": { "type": "STRING" } } },
                                "highlight_row": { "type": "INTEGER" },
                                "expression": { "type": "STRING" },
                                "display": { "type": "STRING" },
                                "unit": { "type": "STRING" },
                                "vars": {
                                    "type": "ARRAY",
                                    "items": {
                                        "type": "OBJECT",
                                        "properties": {
                                            "name": { "type": "STRING" },
                                            "label": { "type": "STRING" },
                                            "min": { "type": "NUMBER" },
                                            "max": { "type": "NUMBER" },
                                            "step": { "type": "NUMBER" },
                                            "default": { "type": "NUMBER" },
                                            "unit": { "type": "STRING" }
                                        },
                                        "required": ["name", "min", "max", "default"]
                                    }
                                },
                                "lang": { "type": "STRING" },
                                "before": { "type": "STRING" },
                                "after": { "type": "STRING" },
                                "note": { "type": "STRING" }
                            },
                            "required": ["kind", "title"]
                        }
                    }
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
            "description": "Draw crisp live SVG arrows, curved callout plaques with explanations, floating on-screen text notes, circles, boxes, or numbered pins on top of the screen (0..1000 coords). Pass optional `target` label to snap straight onto a native UI control.",
            "parameters": {
                "type": "OBJECT",
                "properties": {
                    "items": {
                        "type": "ARRAY",
                        "items": {
                            "type": "OBJECT",
                            "properties": {
                                "kind": { "type": "STRING", "enum": ["callout", "arrow", "text", "circle", "box", "pin"] },
                                "x": { "type": "NUMBER", "description": "0..1000 target X (or arrow tail X if x2/y2 given)" },
                                "y": { "type": "NUMBER", "description": "0..1000 target Y (or arrow tail Y if x2/y2 given)" },
                                "x2": { "type": "NUMBER", "description": "Optional arrow tip X (0..1000)" },
                                "y2": { "type": "NUMBER", "description": "Optional arrow tip Y (0..1000)" },
                                "w": { "type": "NUMBER" },
                                "h": { "type": "NUMBER" },
                                "r": { "type": "NUMBER" },
                                "title": { "type": "STRING", "description": "Short bold heading for callout/text plaques" },
                                "label": { "type": "STRING", "description": "Explanation or label text (wrapped cleanly)" },
                                "target": { "type": "STRING", "description": "Optional native UI control name to snap coordinates to" }
                            },
                            "required": ["kind"]
                        }
                    },
                    "ttl_sec": { "type": "INTEGER" }
                },
                "required": ["items"]
            }
        })),
        add_behavior(json!({
            "name": "remember_fact",
            "description": "Save a lasting fact, preference, workflow, or folder path to Koko's 100% local brain on this PC.",
            "parameters": {
                "type": "OBJECT",
                "properties": {
                    "fact": { "type": "STRING" },
                    "category": { "type": "STRING", "enum": ["preference", "workflow", "project", "identity", "note"] }
                },
                "required": ["fact"]
            }
        })),
        add_behavior(json!({
            "name": "recall_memory",
            "description": "Search Koko's local brain facts, learned app playbooks, and recent 30-day history.",
            "parameters": {
                "type": "OBJECT",
                "properties": {
                    "query": { "type": "STRING" },
                    "limit": { "type": "INTEGER" }
                },
                "required": ["query"]
            }
        })),
        add_behavior(json!({
            "name": "list_windows",
            "description": "List open desktop windows."
        })),
        add_behavior(json!({
            "name": "focus_window",
            "description": "Bring a window matching title substring or app alias to front.",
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
                "name": "control_window",
                "description": "Control an open window reliably via native Win32 APIs (focus, minimize, maximize, restore, close, snap_left, snap_right, minimize_all). Omit query to target the active window.",
                "parameters": {
                    "type": "OBJECT",
                    "properties": {
                        "action": { "type": "STRING", "enum": ["focus", "minimize", "maximize", "restore", "close", "snap_left", "snap_right", "minimize_all"] },
                        "query": { "type": "STRING" }
                    },
                    "required": ["action"]
                }
            })),
            add_behavior(json!({
                "name": "interact_ui",
                "description": "Click, double-click, right-click, or set text on a named native UI control using Windows UI Automation (much more accurate than guessing pixels).",
                "parameters": {
                    "type": "OBJECT",
                    "properties": {
                        "target": { "type": "STRING", "description": "Visible control label e.g. 'Save', 'Address and search bar', 'Send'" },
                        "role": { "type": "STRING", "enum": ["button", "input", "tab", "menu", "link", "combo", "check", "item"] },
                        "window": { "type": "STRING", "description": "Optional window title/alias to focus first" },
                        "action": { "type": "STRING", "enum": ["click", "double_click", "right_click", "set_value"] },
                        "value": { "type": "STRING", "description": "Text to type when action is set_value" },
                        "press_enter": { "type": "BOOLEAN" }
                    },
                    "required": ["target"]
                }
            })),
            add_behavior(json!({
                "name": "run_cli",
                "description": "Run a fast non-interactive PowerShell command (12s timeout, hidden window) to inspect/manage files, processes, apps, git, math, or system state.",
                "parameters": {
                    "type": "OBJECT",
                    "properties": {
                        "command": { "type": "STRING" },
                        "cwd": { "type": "STRING" }
                    },
                    "required": ["command"]
                }
            })),
            add_behavior(json!({
                "name": "click_at",
                "description": "Fallback coordinate click at normalized 0..1000 coordinates when interact_ui cannot find the target.",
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
                "description": "Press key combo like [\"ctrl\",\"l\"], [\"win\",\"e\"], [\"alt\",\"tab\"], or media keys (volume_up, media_play_pause).",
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
                "description": "Open any website, bare domain, Windows Settings page ('Bluetooth settings'), folder ('Downloads'), or installed app ('VS Code', 'Chrome', 'Terminal').",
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
    use windows::Win32::Foundation::{BOOL, HWND};
    use windows::Win32::System::Threading::{AttachThreadInput, GetCurrentThreadId};
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_KEYUP, VIRTUAL_KEY,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        BringWindowToTop, GetForegroundWindow, GetWindowThreadProcessId, IsIconic,
        SetForegroundWindow, ShowWindow, SW_RESTORE,
    };
    let hwnd = HWND(hwnd_val as *mut _);
    unsafe {
        if IsIconic(hwnd).as_bool() {
            let _ = ShowWindow(hwnd, SW_RESTORE);
        }
        let fg = GetForegroundWindow();
        let cur_tid = GetCurrentThreadId();
        let fg_tid = if fg.0.is_null() { 0 } else { GetWindowThreadProcessId(fg, None) };
        let tgt_tid = GetWindowThreadProcessId(hwnd, None);
        if fg_tid != 0 && fg_tid != cur_tid {
            let _ = AttachThreadInput(cur_tid, fg_tid, BOOL(1));
        }
        if tgt_tid != 0 && tgt_tid != cur_tid && tgt_tid != fg_tid {
            let _ = AttachThreadInput(cur_tid, tgt_tid, BOOL(1));
        }
        let _ = BringWindowToTop(hwnd);
        let mut ok = SetForegroundWindow(hwnd).as_bool();
        if tgt_tid != 0 && tgt_tid != cur_tid && tgt_tid != fg_tid {
            let _ = AttachThreadInput(cur_tid, tgt_tid, BOOL(0));
        }
        if fg_tid != 0 && fg_tid != cur_tid {
            let _ = AttachThreadInput(cur_tid, fg_tid, BOOL(0));
        }
        if !ok {
            // Standard Alt tap trick unlocks foreground focus transfer on Windows 10/11
            let tap = [
                INPUT {
                    r#type: INPUT_KEYBOARD,
                    Anonymous: INPUT_0 { ki: KEYBDINPUT { wVk: VIRTUAL_KEY(0x12), ..Default::default() } },
                },
                INPUT {
                    r#type: INPUT_KEYBOARD,
                    Anonymous: INPUT_0 {
                        ki: KEYBDINPUT { wVk: VIRTUAL_KEY(0x12), dwFlags: KEYEVENTF_KEYUP, ..Default::default() },
                    },
                },
            ];
            SendInput(&tap, std::mem::size_of::<INPUT>() as i32);
            let _ = BringWindowToTop(hwnd);
            ok = SetForegroundWindow(hwnd).as_bool();
        }
        if !ok {
            return Err("Windows denied SetForegroundWindow".into());
        }
    }
    Ok(())
}

#[cfg(windows)]
fn win_control_window(hwnd_val: u64, action: &str) -> Result<(), String> {
    use std::ffi::c_void;
    use windows::Win32::Foundation::{HWND, LPARAM, RECT, WPARAM};
    use windows::Win32::UI::WindowsAndMessaging::{
        PostMessageW, SetWindowPos, ShowWindow, SystemParametersInfoW, SPI_GETWORKAREA,
        SWP_NOZORDER, SWP_SHOWWINDOW, SW_MAXIMIZE, SW_MINIMIZE, SW_RESTORE, WM_CLOSE,
    };

    let hwnd = HWND(hwnd_val as *mut _);
    unsafe {
        match action {
            "focus" => return win_focus_window(hwnd_val),
            "minimize" => {
                let _ = ShowWindow(hwnd, SW_MINIMIZE);
            }
            "maximize" => {
                let _ = ShowWindow(hwnd, SW_MAXIMIZE);
                let _ = win_focus_window(hwnd_val);
            }
            "restore" => {
                let _ = ShowWindow(hwnd, SW_RESTORE);
                let _ = win_focus_window(hwnd_val);
            }
            "close" => {
                PostMessageW(hwnd, WM_CLOSE, WPARAM(0), LPARAM(0))
                    .map_err(|e| format!("PostMessageW(WM_CLOSE) failed: {e}"))?;
            }
            "snap_left" | "snap_right" => {
                let mut wa = RECT::default();
                let ok = SystemParametersInfoW(
                    SPI_GETWORKAREA,
                    0,
                    Some(&mut wa as *mut _ as *mut c_void),
                    Default::default(),
                )
                .is_ok();
                let (wx, wy, ww, wh) = if ok {
                    (wa.left, wa.top, (wa.right - wa.left).max(640), (wa.bottom - wa.top).max(480))
                } else {
                    let (sw, sh) = screen_size();
                    (0, 0, sw, sh)
                };
                let _ = ShowWindow(hwnd, SW_RESTORE);
                let half_w = ww / 2;
                let x = if action == "snap_left" { wx } else { wx + half_w };
                let _ = SetWindowPos(hwnd, HWND::default(), x, wy, half_w, wh, SWP_NOZORDER | SWP_SHOWWINDOW);
                let _ = win_focus_window(hwnd_val);
            }
            _ => return Err(format!("Unsupported window action: {action}")),
        }
    }
    Ok(())
}

#[cfg(windows)]
fn win_minimize_all() -> Result<(), String> {
    win_perform_input(&InputAction::Hotkey {
        keys: vec!["win".into(), "d".into()],
    })
    .map(|_| ())
}

#[cfg(windows)]
fn win_find_installed_app(query_lower: &str) -> Option<String> {
    fn search_dir(dir: &std::path::Path, query: &str, depth: u8, best: &mut Option<(i32, String)>) {
        if depth == 0 {
            return;
        }
        let Ok(entries) = std::fs::read_dir(dir) else { return };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                search_dir(&path, query, depth - 1, best);
                continue;
            }
            let ext = path
                .extension()
                .and_then(|s| s.to_str())
                .unwrap_or("")
                .to_ascii_lowercase();
            if ext != "lnk" && ext != "exe" {
                continue;
            }
            let stem = path
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("")
                .to_ascii_lowercase();
            if stem.is_empty() || stem.contains("uninstall") {
                continue;
            }
            let score = if stem == query {
                100
            } else if stem.starts_with(query) {
                80
            } else if stem.contains(query) {
                55
            } else {
                0
            };
            if score > 0 {
                let adj = score + if ext == "lnk" { 5 } else { 0 };
                if best.as_ref().map(|(bs, _)| adj > *bs).unwrap_or(true) {
                    *best = Some((adj, path.to_string_lossy().to_string()));
                }
            }
        }
    }

    let mut roots = Vec::new();
    if let Some(appdata) = std::env::var_os("APPDATA") {
        roots.push(std::path::PathBuf::from(appdata).join("Microsoft\\Windows\\Start Menu\\Programs"));
    }
    if let Some(progdata) = std::env::var_os("PROGRAMDATA") {
        roots.push(std::path::PathBuf::from(progdata).join("Microsoft\\Windows\\Start Menu\\Programs"));
    }
    if let Some(local) = std::env::var_os("LOCALAPPDATA") {
        roots.push(std::path::PathBuf::from(local).join("Programs"));
    }
    let mut best = None;
    for r in roots {
        search_dir(&r, query_lower, 3, &mut best);
    }
    best.map(|(_, p)| p)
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
                        "win" | "meta" | "super" => 0x5Bu16,
                        "enter" | "return" => 0x0Du16,
                        "esc" | "escape" => 0x1Bu16,
                        "tab" => 0x09u16,
                        "space" => 0x20u16,
                        "backspace" => 0x08u16,
                        "delete" | "del" => 0x2Eu16,
                        "insert" | "ins" => 0x2Du16,
                        "printscreen" | "prtsc" => 0x2Cu16,
                        "left" => 0x25u16,
                        "up" => 0x26u16,
                        "right" => 0x27u16,
                        "down" => 0x28u16,
                        "home" => 0x24u16,
                        "end" => 0x23u16,
                        "pageup" => 0x21u16,
                        "pagedown" => 0x22u16,
                        "volume_mute" | "mute" => 0xADu16,
                        "volume_down" | "vol_down" => 0xAEu16,
                        "volume_up" | "vol_up" => 0xAFu16,
                        "media_next" => 0xB0u16,
                        "media_prev" => 0xB1u16,
                        "media_play_pause" | "play_pause" => 0xB3u16,
                        "." | "period" => 0xBEu16,
                        "," | "comma" => 0xBCu16,
                        "/" | "slash" => 0xBFu16,
                        "-" | "minus" => 0xBDu16,
                        "=" | "equal" => 0xBBu16,
                        "[" => 0xDBu16,
                        "]" => 0xDDu16,
                        "\\" => 0xDCu16,
                        ";" => 0xBAu16,
                        "'" => 0xDEu16,
                        "`" => 0xC0u16,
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
                    let msg = format!("RegSetValueExW failed: {set_res:?}");
                    crate::log::warn("autostart", &msg);
                    return Err(msg);
                }
                crate::log::info("autostart", format!("enabled HKCU\\Run\\koko = {cmd_str}"));
            } else {
                let del_res = RegDeleteValueW(hkey, PCWSTR(val_name.as_ptr()));
                let _ = RegCloseKey(hkey);
                crate::log::info("autostart", format!("disabled HKCU\\Run\\koko (res={del_res:?})"));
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

pub fn autostart_command() -> Option<String> {
    #[cfg(windows)]
    {
        use windows::core::PCWSTR;
        use windows::Win32::System::Registry::{
            RegGetValueW, HKEY_CURRENT_USER, RRF_RT_REG_SZ,
        };
        let subkey: Vec<u16> = "Software\\Microsoft\\Windows\\CurrentVersion\\Run"
            .encode_utf16()
            .chain(std::iter::once(0))
            .collect();
        let val_name: Vec<u16> = "koko".encode_utf16().chain(std::iter::once(0)).collect();
        let mut buf_bytes: u32 = 0;
        unsafe {
            let sz_status = RegGetValueW(
                HKEY_CURRENT_USER,
                PCWSTR(subkey.as_ptr()),
                PCWSTR(val_name.as_ptr()),
                RRF_RT_REG_SZ,
                None,
                None,
                Some(&mut buf_bytes),
            );
            if sz_status.is_err() || buf_bytes < 2 {
                return None;
            }
            let mut wide = vec![0u16; (buf_bytes as usize).div_ceil(2)];
            let mut actual = (wide.len() * 2) as u32;
            let rd_status = RegGetValueW(
                HKEY_CURRENT_USER,
                PCWSTR(subkey.as_ptr()),
                PCWSTR(val_name.as_ptr()),
                RRF_RT_REG_SZ,
                None,
                Some(wide.as_mut_ptr() as *mut _),
                Some(&mut actual),
            );
            if rd_status.is_err() {
                return None;
            }
            let end = wide.iter().position(|&c| c == 0).unwrap_or(wide.len());
            let s = String::from_utf16_lossy(&wide[..end]).trim().to_string();
            return if s.is_empty() { None } else { Some(s) };
        }
    }
    #[cfg(not(windows))]
    {
        None
    }
}

pub fn is_autostart_enabled() -> bool {
    autostart_command().is_some()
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

    #[test]
    fn normalize_deck_coerces_loose_payloads_and_never_leaves_blank_cards() {
        // 1. Loose summary card using `type` + `points` array + `badge`
        let d1 = normalize_deck(json!({
            "topic": "Clause 4.2",
            "cards": [{ "type": "summary", "heading": "Auto-renew", "points": ["Locks 12 mo", "30d notice"], "badge": "+142%" }]
        }));
        assert_eq!(d1["cards"][0]["kind"], "takeaway");
        assert_eq!(d1["cards"][0]["title"], "Auto-renew");
        assert_eq!(d1["cards"][0]["accent"], "+142%");
        assert!(d1["cards"][0]["body"].as_str().unwrap().contains("• Locks 12 mo"));

        // 2. Empty diagram downgrades cleanly to takeaway instead of blank card
        let d2 = normalize_deck(json!({
            "topic": "Fallback Test",
            "say": "Readable takeaway text.",
            "cards": [{ "kind": "diagram", "title": "Empty Flow", "nodes": [] }]
        }));
        assert_eq!(d2["cards"][0]["kind"], "takeaway");
        assert_eq!(d2["cards"][0]["body"], "Readable takeaway text.");

        // 3. Empty cards array synthesizes 1 takeaway from topic + say
        let d3 = normalize_deck(json!({
            "topic": "Quick Tip",
            "say": "Use Promise.all to run uploads concurrently.",
            "cards": []
        }));
        assert_eq!(d3["cards"].as_array().unwrap().len(), 1);
        assert_eq!(d3["cards"][0]["kind"], "takeaway");

        // 4. Table stringifies numeric cells cleanly
        let d4 = normalize_deck(json!({
            "topic": "Pricing",
            "cards": [{ "columns": ["Tier", "Cost"], "rows": [["Pro", 29]] }]
        }));
        assert_eq!(d4["cards"][0]["kind"], "table");
        assert_eq!(d4["cards"][0]["rows"][0][1], "29");

        // 5. Missing kind infers code_diff from before/after
        let d5 = normalize_deck(json!({
            "topic": "Fix",
            "cards": [{ "title": "Parallel", "before": "for (x of xs) await f(x)", "after": "await Promise.all(xs.map(f))" }]
        }));
        assert_eq!(d5["cards"][0]["kind"], "code_diff");

        // 6. Preserves graph variant and anchor_x/anchor_y
        let d6 = normalize_deck(json!({
            "topic": "Architecture",
            "cards": [{
                "kind": "diagram",
                "variant": "graph",
                "title": "Pipeline",
                "anchor_x": 320,
                "anchor_y": 280,
                "nodes": [{ "id": "a", "label": "In" }, { "id": "b", "label": "Out", "highlight": true }]
            }]
        }));
        assert_eq!(d6["cards"][0]["variant"], "graph");
        assert_eq!(d6["cards"][0]["anchor_x"].as_f64(), Some(320.0));
        assert_eq!(d6["cards"][0]["anchor_y"].as_f64(), Some(280.0));
    }

    #[test]
    fn cli_safety_blocks_destructive_and_secret_paths() {
        assert!(is_safe_cli_command("Format-Volume -DriveLetter C").is_err());
        assert!(is_safe_cli_command("diskpart").is_err());
        assert!(is_safe_cli_command("rm -rf /").is_err());
        assert!(is_safe_cli_command("Remove-Item C:\\Windows\\System32\\foo").is_err());
        assert!(is_safe_cli_command("cat /opt/antigravity/tokens/github").is_err());
        assert!(is_safe_cli_command("Get-Process").is_ok());
        assert!(is_safe_cli_command("dir").is_ok());
    }

    #[test]
    fn resolve_open_target_handles_domains_settings_aliases_and_blocks_chains() {
        assert_eq!(resolve_open_target("youtube.com").unwrap(), "https://youtube.com");
        assert_eq!(
            resolve_open_target("https://example.com/a?b=1&c=2").unwrap(),
            "https://example.com/a?b=1&c=2"
        );
        assert_eq!(resolve_open_target("bluetooth settings").unwrap(), "ms-settings:bluetooth");
        assert_eq!(resolve_open_target("vscode").unwrap(), "code");
        assert!(resolve_open_target("notepad & calc").is_err());
        assert!(resolve_open_target("calc; whoami").is_err());
    }

    #[test]
    fn normalize_annotations_maps_kinds_generates_arrow_tail_and_snaps_uia() {
        let items = normalize_annotations(vec![
            json!({ "kind": "note", "x": 300, "y": 240, "text": "Reads from local cache" }),
            json!({ "kind": "pointer", "target": "Save", "title": "Save", "label": "Click here to save changes" }),
            json!({ "kind": "arrow", "x": 800, "y": 180, "label": "Menu" }),
        ]);
        assert_eq!(items.len(), 3);
        assert_eq!(items[0]["kind"], "text");
        assert_eq!(items[1]["kind"], "callout");
        // Mock UIA "Save" element is centered at (860, 120)
        assert_eq!(items[1]["x"], 860.0);
        assert_eq!(items[1]["y"], 120.0);
        // Arrow omitting x2/y2 treats supplied (x, y) as tip and generates a distinct tail
        // (since tip_y = 180 < 240, tail moves down to y = 275 so it doesn't clip off-screen top)
        assert_eq!(items[2]["kind"], "arrow");
        assert_eq!(items[2]["x2"], 800.0);
        assert_eq!(items[2]["y2"], 180.0);
        assert!(items[2]["x"].as_f64().unwrap() < 800.0);
        assert!(items[2]["y"].as_f64().unwrap() > 180.0);
    }

    #[test]
    fn execute_agent_tool_supports_v24_desktop_cli_and_memory_tools() {
        let state = AppState::new("tok".into());
        let (cw_blocked, _) = execute_agent_tool(
            &state,
            "control_window",
            &json!({ "action": "minimize", "window": "vscode" }),
            false,
        );
        assert_eq!(cw_blocked["ok"], false);

        let (cw_ok, _) = execute_agent_tool(
            &state,
            "control_window",
            &json!({ "action": "minimize", "window": "vscode" }),
            true,
        );
        assert_eq!(cw_ok["ok"], true);

        let (ui_ok, _) = execute_agent_tool(
            &state,
            "interact_ui",
            &json!({ "target": "Save", "action": "click" }),
            true,
        );
        assert_eq!(ui_ok["ok"], true);
        assert_eq!(ui_ok["element"]["name"], "Save");

        let (cli_ok, _) = execute_agent_tool(
            &state,
            "run_cli",
            &json!({ "command": "echo koko_v24_ok" }),
            true,
        );
        assert_eq!(cli_ok["ok"], true);
        assert!(cli_ok["stdout"].as_str().unwrap_or("").contains("koko_v24_ok"));

        let (cli_blocked, _) = execute_agent_tool(
            &state,
            "run_cli",
            &json!({ "command": "diskpart" }),
            true,
        );
        assert_eq!(cli_blocked["ok"], false);

        let (rem, _) = execute_agent_tool(
            &state,
            "remember_fact",
            &json!({ "fact": "Prefers concise summaries", "category": "preference" }),
            false,
        );
        assert_eq!(rem["ok"], true);

        let (rec, _) = execute_agent_tool(
            &state,
            "recall_memory",
            &json!({ "query": "concise" }),
            false,
        );
        assert_eq!(rec["ok"], true);
    }
}
