//! Native Windows UI Automation (`IUIAutomation`) grounding engine.
//! Gives koko exact semantic control names, roles, taskbar icons, cursor hit-tests,
//! and active-monitor-aligned normalized coordinates so clicks, typing, and SVG annotations
//! lock onto real buttons, inputs, chat rows, tabs, and taskbar icons on the first attempt.

use crate::system_ctl::{self, InputAction};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct UiElementInfo {
    pub role: String,       // "button" | "input" | "tab" | "menu" | "link" | "combo" | "check" | "item"
    pub name: String,       // Clean truncated label (<= 64 chars)
    pub nx: i32,            // 0..1000 normalized center X (active monitor)
    pub ny: i32,            // 0..1000 normalized center Y (active monitor)
    pub box_norm: [i32; 4], // [x, y, w, h] in 0..1000 (active monitor)
    pub rect_px: [i32; 4],  // [left, top, width, height] in physical screen pixels
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>, // "window" | "taskbar" | "cursor"
}

pub fn normalize_role(control_type_id: i32) -> Option<&'static str> {
    normalize_role_ext(control_type_id, false, 40)
}

pub fn normalize_role_ext(control_type_id: i32, is_focusable: bool, height_px: i32) -> Option<&'static str> {
    match control_type_id {
        50000 | 50031 => Some("button"), // Button | SplitButton
        50002 | 50015 => Some("check"),  // CheckBox | RadioButton
        50003 => Some("combo"),          // ComboBox
        50004 => Some("input"),          // Edit
        50005 => Some("link"),           // Hyperlink
        50007 | 50024 | 50029 => Some("item"), // ListItem | TreeItem | DataItem
        50011 => Some("menu"),           // MenuItem
        50019 => Some("tab"),            // TabItem
        50030 if is_focusable && height_px <= 240 => Some("input"), // Web/WhatsApp contenteditable Document
        50025 | 50026 if is_focusable && height_px <= 110 => Some("item"), // Custom/Group focusable row/icon
        _ => None,
    }
}

/// Converts PascalCase / snake_case automation IDs like `"SendButton"` into `"Send Button"`,
/// rejecting opaque numeric or GUID hashes.
#[allow(dead_code)]
fn humanize_automation_id(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.len() < 2 || trimmed.len() > 48 {
        return None;
    }
    let alpha_count = trimmed.chars().filter(|c| c.is_ascii_alphabetic()).count();
    let digit_count = trimmed.chars().filter(|c| c.is_ascii_digit()).count();
    if alpha_count < 3 || digit_count > alpha_count {
        return None;
    }
    if trimmed.contains('{') || trimmed.contains('}') {
        return None;
    }
    let mut out = String::with_capacity(trimmed.len() + 6);
    let chars: Vec<char> = trimmed.chars().collect();
    for (i, &ch) in chars.iter().enumerate() {
        if matches!(ch, '_' | '-' | '.') {
            if !out.ends_with(' ') && !out.is_empty() {
                out.push(' ');
            }
            continue;
        }
        if i > 0 && ch.is_ascii_uppercase() && chars[i - 1].is_ascii_lowercase() && !out.ends_with(' ') {
            out.push(' ');
        }
        out.push(ch);
    }
    let cleaned = out.trim().to_string();
    if cleaned.len() >= 2 { Some(cleaned) } else { None }
}

fn clean_tokens(s: &str) -> Vec<String> {
    s.to_ascii_lowercase()
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|t| !t.is_empty())
        .map(|t| t.to_string())
        .collect()
}

/// Extracts core matching tokens and infers implicit role preference from phrasing like
/// `"WhatsApp icon"` -> (`"whatsapp"`, prefers `button`/`item`/taskbar) or
/// `"message input"` -> (`"message"`, prefers `input`).
fn parse_query_intent(raw_query: &str, explicit_role: Option<&str>) -> (String, Vec<String>, Option<String>, bool) {
    let tokens = clean_tokens(raw_query);
    let mut core = Vec::with_capacity(tokens.len());
    let mut inferred_role: Option<&str> = None;
    let mut prefers_taskbar = false;

    for t in &tokens {
        match t.as_str() {
            "icon" | "shortcut" | "taskbar" => {
                prefers_taskbar = true;
                if inferred_role.is_none() {
                    inferred_role = Some("button");
                }
            }
            "button" | "btn" => {
                if inferred_role.is_none() {
                    inferred_role = Some("button");
                }
            }
            "input" | "field" | "box" | "textbox" | "bar" => {
                if inferred_role.is_none() {
                    inferred_role = Some("input");
                }
            }
            "tab" => {
                if inferred_role.is_none() {
                    inferred_role = Some("tab");
                }
            }
            "menu" => {
                if inferred_role.is_none() {
                    inferred_role = Some("menu");
                }
            }
            _ => core.push(t.clone()),
        }
    }

    let final_tokens = if core.is_empty() { tokens } else { core };
    let final_query = final_tokens.join(" ");
    let final_role = explicit_role
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| !s.is_empty())
        .or_else(|| inferred_role.map(|s| s.to_string()));

    (final_query, final_tokens, final_role, prefers_taskbar)
}

/// Fuzzy-scores interactive UIA elements against a human target label and optional role hint.
pub fn find_best_element(
    elements: &[UiElementInfo],
    query: &str,
    role_filter: Option<&str>,
) -> Option<UiElementInfo> {
    let q_raw = query.trim().to_ascii_lowercase();
    if q_raw.is_empty() {
        return None;
    }
    let (q, q_tokens, rf, prefers_taskbar) = parse_query_intent(&q_raw, role_filter);
    if q.is_empty() {
        return None;
    }

    let mut best: Option<(i32, &UiElementInfo)> = None;
    for el in elements {
        let name_l = el.name.trim().to_ascii_lowercase();
        if name_l.is_empty() {
            continue;
        }
        let n_tokens = clean_tokens(&name_l);

        let mut score = if name_l == q_raw || name_l == q {
            100
        } else if name_l.starts_with(&q) {
            82
        } else if n_tokens.iter().any(|t| t == &q) {
            68
        } else if name_l.contains(&q) {
            48
        } else if !q_tokens.is_empty() {
            let matched = q_tokens
                .iter()
                .filter(|qt| n_tokens.iter().any(|nt| nt == *qt || nt.contains(qt.as_str())))
                .count();
            if matched == 0 {
                0
            } else {
                ((matched * 34) / q_tokens.len()) as i32
            }
        } else {
            0
        };

        if score <= 0 {
            continue;
        }
        if let Some(ref want_role) = rf {
            if el.role.eq_ignore_ascii_case(want_role) {
                score += if role_filter.is_some() { 25 } else { 18 };
            }
        }
        if prefers_taskbar && el.source.as_deref() == Some("taskbar") {
            score += 12;
        }
        // Slight preference for common direct controls when tied
        if matches!(el.role.as_str(), "button" | "input" | "link" | "tab" | "menu") {
            score += 2;
        }

        if best.map(|(bs, _)| score > bs).unwrap_or(true) {
            best = Some((score, el));
        }
    }

    best.map(|(_, el)| el.clone())
}

/// Searches BOTH the active external window and the Windows Taskbar for annotation snapping.
pub fn find_element_for_annotation(query: &str) -> Option<UiElementInfo> {
    let mut elements = snapshot_window_elements(None, 80);
    elements.extend(snapshot_taskbar_elements(24));
    find_best_element(&elements, query, None)
}

/// Captures interactive controls from the target HWND (or best non-Koko external window).
/// Uses priority bucketing (`input` first, then `button`/`tab`/`menu`, then links/items)
/// so bottom-of-screen chat inputs like WhatsApp's "Type a message" are never cut off!
pub fn snapshot_window_elements(hwnd_opt: Option<u64>, max_items: usize) -> Vec<UiElementInfo> {
    #[cfg(windows)]
    {
        win_snapshot_window_elements(hwnd_opt, max_items.clamp(1, 200), "window")
    }
    #[cfg(not(windows))]
    {
        let _ = hwnd_opt;
        let sample = vec![
            UiElementInfo {
                role: "input".into(),
                name: "Type a message".into(),
                nx: 620,
                ny: 890,
                box_norm: [380, 868, 480, 44],
                rect_px: [486, 694, 614, 35],
                source: Some("window".into()),
            },
            UiElementInfo {
                role: "input".into(),
                name: "Search".into(),
                nx: 420,
                ny: 85,
                box_norm: [260, 65, 320, 40],
                rect_px: [333, 52, 410, 32],
                source: Some("window".into()),
            },
            UiElementInfo {
                role: "button".into(),
                name: "Save".into(),
                nx: 860,
                ny: 120,
                box_norm: [820, 100, 80, 40],
                rect_px: [1050, 80, 102, 32],
                source: Some("window".into()),
            },
            UiElementInfo {
                role: "button".into(),
                name: "Run".into(),
                nx: 740,
                ny: 120,
                box_norm: [705, 100, 70, 40],
                rect_px: [902, 80, 90, 32],
                source: Some("window".into()),
            },
            UiElementInfo {
                role: "menu".into(),
                name: "Settings".into(),
                nx: 920,
                ny: 55,
                box_norm: [885, 36, 70, 38],
                rect_px: [1133, 29, 90, 30],
                source: Some("window".into()),
            },
        ];
        sample.into_iter().take(max_items).collect()
    }
}

/// Captures Windows Taskbar icons (`Shell_TrayWnd`) so Koko can accurately point at or click
/// pinned/running icons like WhatsApp, Docker Desktop, Start, or Search.
pub fn snapshot_taskbar_elements(max_items: usize) -> Vec<UiElementInfo> {
    #[cfg(windows)]
    {
        use windows::core::PCWSTR;
        use windows::Win32::UI::WindowsAndMessaging::FindWindowW;
        let cls: Vec<u16> = "Shell_TrayWnd".encode_utf16().chain(std::iter::once(0)).collect();
        let hwnd = unsafe { FindWindowW(PCWSTR(cls.as_ptr()), PCWSTR::null()) };
        if let Ok(h) = hwnd {
            if !h.0.is_null() {
                return win_snapshot_window_elements(Some(h.0 as u64), max_items.clamp(1, 40), "taskbar");
            }
        }
        Vec::new()
    }
    #[cfg(not(windows))]
    {
        let sample = vec![
            UiElementInfo {
                role: "button".into(),
                name: "WhatsApp".into(),
                nx: 520,
                ny: 976,
                box_norm: [504, 956, 32, 40],
                rect_px: [645, 765, 41, 32],
                source: Some("taskbar".into()),
            },
            UiElementInfo {
                role: "button".into(),
                name: "Docker Desktop".into(),
                nx: 564,
                ny: 976,
                box_norm: [548, 956, 32, 40],
                rect_px: [701, 765, 41, 32],
                source: Some("taskbar".into()),
            },
        ];
        sample.into_iter().take(max_items).collect()
    }
}

/// Returns the semantic UI element currently directly beneath the global cursor (excluding Koko).
pub fn element_under_cursor() -> Option<UiElementInfo> {
    #[cfg(windows)]
    {
        use windows::Win32::Foundation::POINT;
        use windows::Win32::System::Com::{
            CoCreateInstance, CoInitializeEx, CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED,
        };
        use windows::Win32::UI::Accessibility::{CUIAutomation, IUIAutomation};

        let (cx, cy) = system_ctl::get_cursor_pos()?;
        let (mon_x, mon_y, mon_w, mon_h) = system_ctl::active_monitor_rect();
        let sw_f = (mon_w - 1).max(1) as f64;
        let sh_f = (mon_h - 1).max(1) as f64;

        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            let automation: IUIAutomation =
                CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER).ok()?;
            let el = automation.ElementFromPoint(POINT { x: cx, y: cy }).ok()?;
            if let Ok(hwnd) = el.CurrentNativeWindowHandle() {
                if hwnd.0 as u64 != 0 && system_ctl::is_own_process_hwnd(hwnd.0 as u64) {
                    return None;
                }
            }
            let ctype = el.CurrentControlType().ok()?;
            let rc = el.CurrentBoundingRectangle().ok()?;
            let h = rc.bottom - rc.top;
            let focusable = el.CurrentIsKeyboardFocusable().map(|b| b.as_bool()).unwrap_or(false);
            let role = normalize_role_ext(ctype.0, focusable, h).unwrap_or("item");
            let raw_name = el.CurrentName().map(|b| b.to_string()).unwrap_or_default();
            let trimmed = raw_name.trim();
            if trimmed.is_empty() {
                return None;
            }
            let left = (rc.left - mon_x).clamp(0, mon_w - 1);
            let top = (rc.top - mon_y).clamp(0, mon_h - 1);
            let right = (rc.right - mon_x).clamp(left + 1, mon_w);
            let bottom = (rc.bottom - mon_y).clamp(top + 1, mon_h);
            let cw = right - left;
            let ch = bottom - top;
            let nx = (((left + cw / 2) as f64 / sw_f) * 1000.0).round().clamp(0.0, 1000.0) as i32;
            let ny = (((top + ch / 2) as f64 / sh_f) * 1000.0).round().clamp(0.0, 1000.0) as i32;
            let bx = ((left as f64 / sw_f) * 1000.0).round().clamp(0.0, 1000.0) as i32;
            let by = ((top as f64 / sh_f) * 1000.0).round().clamp(0.0, 1000.0) as i32;
            let bw = ((cw as f64 / sw_f) * 1000.0).round().clamp(1.0, 1000.0) as i32;
            let bh = ((ch as f64 / sh_f) * 1000.0).round().clamp(1.0, 1000.0) as i32;
            Some(UiElementInfo {
                role: role.to_string(),
                name: crate::memory::truncate_chars(trimmed, 64),
                nx,
                ny,
                box_norm: [bx, by, bw, bh],
                rect_px: [mon_x + left, mon_y + top, cw, ch],
                source: Some("cursor".into()),
            })
        }
    }
    #[cfg(not(windows))]
    {
        None
    }
}

/// Focus-safe clearing helper: tries `IUIAutomationValuePattern::SetValue("")` first, and only
/// falls back to `Ctrl+A` + `Backspace` when the focused control is a real `Edit` or compact input
/// (height < 200px) — NEVER sends `Ctrl+A` on a whole page or `Document`!
pub fn safe_clear_focused_input() -> bool {
    #[cfg(windows)]
    {
        use windows::core::BSTR;
        use windows::Win32::System::Com::{
            CoCreateInstance, CoInitializeEx, CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED,
        };
        use windows::Win32::UI::Accessibility::{
            CUIAutomation, IUIAutomation, IUIAutomationValuePattern, UIA_ValuePatternId,
        };

        let safe_for_ctrl_a = unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            let Ok(automation): Result<IUIAutomation, _> =
                CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER)
            else {
                return false;
            };
            let Ok(focused) = automation.GetFocusedElement() else {
                return false;
            };
            if let Ok(vp) = focused.GetCurrentPatternAs::<IUIAutomationValuePattern>(UIA_ValuePatternId) {
                if vp.SetValue(&BSTR::from("")).is_ok() {
                    return true;
                }
            }
            let ctype = focused.CurrentControlType().map(|c| c.0).unwrap_or(0);
            let h = focused
                .CurrentBoundingRectangle()
                .map(|r| r.bottom - r.top)
                .unwrap_or(999);
            ctype == 50004 || (ctype == 50030 && h > 0 && h < 200)
        };
        if safe_for_ctrl_a {
            let _ = system_ctl::perform_input(&InputAction::Hotkey {
                keys: vec!["ctrl".into(), "a".into()],
            });
            let _ = system_ctl::perform_input(&InputAction::Hotkey {
                keys: vec!["backspace".into()],
            });
            return true;
        }
        false
    }
    #[cfg(not(windows))]
    {
        true
    }
}

/// Grounded semantic UI interaction: optionally focuses `window`, searches active window + taskbar
/// via UIA, then clicks, double-clicks, right-clicks, or safely enters text (`set_value` / `type`).
pub fn interact_element(
    target: &str,
    role: Option<&str>,
    window: Option<&str>,
    action: &str,
    value: Option<&str>,
    clear_first: bool,
    press_enter: bool,
) -> Result<UiElementInfo, String> {
    let mut hwnd_opt = None;
    if let Some(w_query) = window.map(str::trim).filter(|s| !s.is_empty()) {
        let win = system_ctl::focus_window(None, Some(w_query))?;
        hwnd_opt = Some(win.hwnd);
        #[cfg(windows)]
        std::thread::sleep(std::time::Duration::from_millis(90));
    }

    let mut elements = snapshot_window_elements(hwnd_opt, 120);
    if hwnd_opt.is_none() {
        elements.extend(snapshot_taskbar_elements(24));
    }
    let el = find_best_element(&elements, target, role)
        .ok_or_else(|| format!("UI control matching '{target}' not found in active window or taskbar"))?;

    let cx = el.rect_px[0] + el.rect_px[2] / 2;
    let cy = el.rect_px[1] + el.rect_px[3] / 2;

    match action.trim().to_ascii_lowercase().as_str() {
        "double_click" => {
            system_ctl::perform_input(&InputAction::DoubleClick { x: cx, y: cy })?;
        }
        "right_click" => {
            system_ctl::perform_input(&InputAction::RightClick { x: cx, y: cy })?;
        }
        "set_value" | "type" => {
            system_ctl::perform_input(&InputAction::Click { x: cx, y: cy })?;
            #[cfg(windows)]
            std::thread::sleep(std::time::Duration::from_millis(75));
            if clear_first {
                let _ = safe_clear_focused_input();
            }
            if let Some(text) = value {
                if !text.is_empty() {
                    system_ctl::smart_enter_text(text)?;
                }
            }
            if press_enter {
                #[cfg(windows)]
                std::thread::sleep(std::time::Duration::from_millis(40));
                system_ctl::perform_input(&InputAction::Hotkey {
                    keys: vec!["enter".into()],
                })?;
            }
        }
        _ => {
            system_ctl::perform_input(&InputAction::Click { x: cx, y: cy })?;
            if press_enter {
                #[cfg(windows)]
                std::thread::sleep(std::time::Duration::from_millis(45));
                system_ctl::perform_input(&InputAction::Hotkey {
                    keys: vec!["enter".into()],
                })?;
            }
        }
    }

    Ok(el)
}

#[cfg(windows)]
fn win_snapshot_window_elements(
    hwnd_opt: Option<u64>,
    max_items: usize,
    source_tag: &str,
) -> Vec<UiElementInfo> {
    use std::collections::HashSet;
    use windows::Win32::Foundation::HWND;
    use windows::Win32::System::Com::{
        CoCreateInstance, CoInitializeEx, CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED,
    };
    use windows::Win32::UI::Accessibility::{
        CUIAutomation, IUIAutomation, TreeScope_Descendants, UIA_AutomationIdPropertyId,
        UIA_BoundingRectanglePropertyId, UIA_ControlTypePropertyId, UIA_HelpTextPropertyId,
        UIA_IsKeyboardFocusablePropertyId, UIA_IsOffscreenPropertyId, UIA_NamePropertyId,
    };

    let target_hwnd = match hwnd_opt {
        Some(raw) if raw != 0 && (source_tag == "taskbar" || !system_ctl::is_own_process_hwnd(raw)) => {
            HWND(raw as *mut _)
        }
        _ => match system_ctl::best_external_hwnd(None) {
            Some(h) if h != 0 => HWND(h as *mut _),
            _ => return Vec::new(),
        },
    };

    let (mon_x, mon_y, mon_w, mon_h) = system_ctl::active_monitor_rect();
    let sw_f = (mon_w - 1).max(1) as f64;
    let sh_f = (mon_h - 1).max(1) as f64;

    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let Ok(automation): Result<IUIAutomation, _> =
            CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER)
        else {
            return Vec::new();
        };
        let Ok(root) = automation.ElementFromHandle(target_hwnd) else {
            return Vec::new();
        };
        let Ok(true_cond) = automation.CreateTrueCondition() else {
            return Vec::new();
        };
        let Ok(cache_req) = automation.CreateCacheRequest() else {
            return Vec::new();
        };
        let _ = cache_req.AddProperty(UIA_NamePropertyId);
        let _ = cache_req.AddProperty(UIA_ControlTypePropertyId);
        let _ = cache_req.AddProperty(UIA_BoundingRectanglePropertyId);
        let _ = cache_req.AddProperty(UIA_IsOffscreenPropertyId);
        let _ = cache_req.AddProperty(UIA_AutomationIdPropertyId);
        let _ = cache_req.AddProperty(UIA_HelpTextPropertyId);
        let _ = cache_req.AddProperty(UIA_IsKeyboardFocusablePropertyId);

        let Ok(arr) = root.FindAllBuildCache(TreeScope_Descendants, &true_cond, &cache_req) else {
            return Vec::new();
        };
        let len = arr.Length().unwrap_or(0).clamp(0, 1200);
        let mut seen = HashSet::new();
        let mut inputs = Vec::new();
        let mut primaries = Vec::new();
        let mut others = Vec::new();

        for i in 0..len {
            let Ok(el) = arr.GetElement(i) else { continue };
            if el.CachedIsOffscreen().map(|b| b.as_bool()).unwrap_or(false) {
                continue;
            }
            let Ok(rc) = el.CachedBoundingRectangle() else { continue };
            let w = rc.right - rc.left;
            let h = rc.bottom - rc.top;
            if w < 8 || h < 8 {
                continue;
            }
            if rc.right <= mon_x || rc.bottom <= mon_y || rc.left >= mon_x + mon_w || rc.top >= mon_y + mon_h {
                continue;
            }
            let Ok(ctype) = el.CachedControlType() else { continue };
            let focusable = el
                .CachedIsKeyboardFocusable()
                .map(|b| b.as_bool())
                .unwrap_or(false);
            let Some(role) = normalize_role_ext(ctype.0, focusable, h) else { continue };

            let name_opt = el
                .CachedName()
                .ok()
                .map(|b| b.to_string())
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty());
            let recovered = name_opt
                .or_else(|| {
                    el.CachedHelpText()
                        .ok()
                        .map(|b| b.to_string())
                        .map(|s| s.trim().to_string())
                        .filter(|s| !s.is_empty())
                })
                .or_else(|| {
                    el.CachedAutomationId()
                        .ok()
                        .and_then(|b| humanize_automation_id(&b.to_string()))
                });
            let Some(trimmed) = recovered else { continue };

            let left = (rc.left - mon_x).clamp(0, mon_w - 1);
            let top = (rc.top - mon_y).clamp(0, mon_h - 1);
            let right = (rc.right - mon_x).clamp(left + 1, mon_w);
            let bottom = (rc.bottom - mon_y).clamp(top + 1, mon_h);
            let cw = right - left;
            let ch = bottom - top;
            let cx = left + cw / 2;
            let cy = top + ch / 2;
            let nx = ((cx as f64 / sw_f) * 1000.0).round().clamp(0.0, 1000.0) as i32;
            let ny = ((cy as f64 / sh_f) * 1000.0).round().clamp(0.0, 1000.0) as i32;
            let bx = ((left as f64 / sw_f) * 1000.0).round().clamp(0.0, 1000.0) as i32;
            let by = ((top as f64 / sh_f) * 1000.0).round().clamp(0.0, 1000.0) as i32;
            let bw = ((cw as f64 / sw_f) * 1000.0).round().clamp(1.0, 1000.0) as i32;
            let bh = ((ch as f64 / sh_f) * 1000.0).round().clamp(1.0, 1000.0) as i32;

            let name = crate::memory::truncate_chars(&trimmed, 64);
            let key = (role, name.to_ascii_lowercase(), nx / 12, ny / 12);
            if !seen.insert(key) {
                continue;
            }
            let info = UiElementInfo {
                role: role.to_string(),
                name,
                nx,
                ny,
                box_norm: [bx, by, bw, bh],
                rect_px: [mon_x + left, mon_y + top, cw, ch],
                source: Some(source_tag.to_string()),
            };
            match role {
                "input" => inputs.push(info),
                "button" | "tab" | "menu" => primaries.push(info),
                _ => others.push(info),
            }
        }

        let mut out = Vec::with_capacity(max_items);
        for item in inputs.into_iter().chain(primaries).chain(others) {
            if out.len() >= max_items {
                break;
            }
            out.push(item);
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn find_best_element_ranks_exact_prefix_tokens_and_role() {
        let els = vec![
            UiElementInfo {
                role: "menu".into(),
                name: "Save As...".into(),
                nx: 100,
                ny: 100,
                box_norm: [80, 90, 40, 20],
                rect_px: [80, 90, 40, 20],
                source: Some("window".into()),
            },
            UiElementInfo {
                role: "button".into(),
                name: "Save".into(),
                nx: 200,
                ny: 100,
                box_norm: [180, 90, 40, 20],
                rect_px: [180, 90, 40, 20],
                source: Some("window".into()),
            },
            UiElementInfo {
                role: "input".into(),
                name: "Address and search bar".into(),
                nx: 500,
                ny: 50,
                box_norm: [200, 30, 600, 40],
                rect_px: [200, 30, 600, 40],
                source: Some("window".into()),
            },
        ];

        assert_eq!(find_best_element(&els, "save", None).unwrap().name, "Save");
        assert_eq!(
            find_best_element(&els, "save", Some("menu")).unwrap().name,
            "Save As..."
        );
        assert_eq!(
            find_best_element(&els, "search bar", Some("input"))
                .unwrap()
                .name,
            "Address and search bar"
        );
        assert!(find_best_element(&els, "nonexistent control", None).is_none());
    }

    #[test]
    fn role_words_and_taskbar_lookup_snap_accurately() {
        let wa = find_element_for_annotation("WhatsApp icon").unwrap();
        assert_eq!(wa.name, "WhatsApp");
        assert_eq!(wa.source.as_deref(), Some("taskbar"));
        assert_eq!(wa.ny, 976);

        let docker = find_element_for_annotation("Docker Desktop icon").unwrap();
        assert_eq!(docker.name, "Docker Desktop");
        assert_eq!(docker.source.as_deref(), Some("taskbar"));

        let els = vec![
            UiElementInfo {
                role: "item".into(),
                name: "User said message input is broken".into(),
                nx: 500,
                ny: 400,
                box_norm: [300, 380, 400, 40],
                rect_px: [384, 304, 512, 32],
                source: Some("window".into()),
            },
            UiElementInfo {
                role: "input".into(),
                name: "Type a message".into(),
                nx: 620,
                ny: 890,
                box_norm: [380, 868, 480, 44],
                rect_px: [486, 694, 614, 35],
                source: Some("window".into()),
            },
        ];
        assert_eq!(find_best_element(&els, "message input", None).unwrap().name, "Type a message");
        assert_eq!(normalize_role_ext(50030, true, 48), Some("input"));
        assert_eq!(normalize_role_ext(50030, true, 600), None);
        assert_eq!(humanize_automation_id("SendButton").as_deref(), Some("Send Button"));
    }
}
