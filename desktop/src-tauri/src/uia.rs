//! Native Windows UI Automation (`IUIAutomation`) grounding engine.
//! Gives koko exact semantic control names, roles, and pixel/normalized coordinates
//! so clicks, typing, and SVG annotations lock onto real buttons, inputs, tabs, and menus
//! on the very first attempt instead of guessing from pixels.

use crate::system_ctl::{self, InputAction};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct UiElementInfo {
    pub role: String,       // "button" | "input" | "tab" | "menu" | "link" | "combo" | "check" | "item"
    pub name: String,       // Clean truncated label (<= 64 chars)
    pub nx: i32,            // 0..1000 normalized center X
    pub ny: i32,            // 0..1000 normalized center Y
    pub box_norm: [i32; 4], // [x, y, w, h] in 0..1000
    pub rect_px: [i32; 4],  // [left, top, width, height] in physical screen pixels
}

pub fn normalize_role(control_type_id: i32) -> Option<&'static str> {
    match control_type_id {
        50000 | 50031 => Some("button"), // Button | SplitButton
        50002 | 50015 => Some("check"),  // CheckBox | RadioButton
        50003 => Some("combo"),          // ComboBox
        50004 => Some("input"),          // Edit
        50005 => Some("link"),           // Hyperlink
        50007 | 50024 => Some("item"),   // ListItem | TreeItem
        50011 => Some("menu"),           // MenuItem
        50019 => Some("tab"),            // TabItem
        _ => None,
    }
}

fn clean_tokens(s: &str) -> Vec<String> {
    s.to_ascii_lowercase()
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|t| !t.is_empty())
        .map(|t| t.to_string())
        .collect()
}

/// Fuzzy-scores interactive UIA elements against a human target label and optional role hint.
pub fn find_best_element(
    elements: &[UiElementInfo],
    query: &str,
    role_filter: Option<&str>,
) -> Option<UiElementInfo> {
    let q = query.trim().to_ascii_lowercase();
    if q.is_empty() {
        return None;
    }
    let q_tokens = clean_tokens(&q);
    let rf = role_filter
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| !s.is_empty());

    let mut best: Option<(i32, &UiElementInfo)> = None;
    for el in elements {
        let name_l = el.name.trim().to_ascii_lowercase();
        if name_l.is_empty() {
            continue;
        }
        let n_tokens = clean_tokens(&name_l);

        let mut score = if name_l == q {
            100
        } else if name_l.starts_with(&q) {
            80
        } else if n_tokens.iter().any(|t| t == &q) {
            65
        } else if name_l.contains(&q) {
            45
        } else if !q_tokens.is_empty() {
            let matched = q_tokens
                .iter()
                .filter(|qt| n_tokens.iter().any(|nt| nt == *qt || nt.contains(qt.as_str())))
                .count();
            if matched == 0 {
                0
            } else {
                let ratio = (matched * 30) / q_tokens.len();
                ratio as i32
            }
        } else {
            0
        };

        if score <= 0 {
            continue;
        }
        if let Some(ref want_role) = rf {
            if el.role.eq_ignore_ascii_case(want_role) {
                score += 25;
            }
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

pub fn find_element_for_annotation(query: &str) -> Option<UiElementInfo> {
    let elements = snapshot_window_elements(None, 120);
    find_best_element(&elements, query, None)
}

/// Captures interactive controls from the target HWND (or foreground non-Koko window).
pub fn snapshot_window_elements(hwnd_opt: Option<u64>, max_items: usize) -> Vec<UiElementInfo> {
    #[cfg(windows)]
    {
        win_snapshot_window_elements(hwnd_opt, max_items.clamp(1, 200))
    }
    #[cfg(not(windows))]
    {
        let _ = hwnd_opt;
        let sample = vec![
            UiElementInfo {
                role: "button".into(),
                name: "Save".into(),
                nx: 860,
                ny: 120,
                box_norm: [820, 100, 80, 40],
                rect_px: [1050, 80, 102, 32],
            },
            UiElementInfo {
                role: "button".into(),
                name: "Run".into(),
                nx: 740,
                ny: 120,
                box_norm: [705, 100, 70, 40],
                rect_px: [902, 80, 90, 32],
            },
            UiElementInfo {
                role: "input".into(),
                name: "Search".into(),
                nx: 420,
                ny: 85,
                box_norm: [260, 65, 320, 40],
                rect_px: [333, 52, 410, 32],
            },
            UiElementInfo {
                role: "menu".into(),
                name: "Settings".into(),
                nx: 920,
                ny: 55,
                box_norm: [885, 36, 70, 38],
                rect_px: [1133, 29, 90, 30],
            },
        ];
        sample.into_iter().take(max_items).collect()
    }
}

/// Grounded semantic UI interaction: optionally focuses `window`, locates `target` via UIA,
/// then clicks, double-clicks, right-clicks, or replaces text (`set_value`).
pub fn interact_element(
    target: &str,
    role: Option<&str>,
    window: Option<&str>,
    action: &str,
    value: Option<&str>,
    press_enter: bool,
) -> Result<UiElementInfo, String> {
    let mut hwnd_opt = None;
    if let Some(w_query) = window.map(str::trim).filter(|s| !s.is_empty()) {
        let win = system_ctl::focus_window(None, Some(w_query))?;
        hwnd_opt = Some(win.hwnd);
        #[cfg(windows)]
        std::thread::sleep(std::time::Duration::from_millis(80));
    }

    let elements = snapshot_window_elements(hwnd_opt, 120);
    let el = find_best_element(&elements, target, role)
        .ok_or_else(|| format!("UI control matching '{target}' not found in active window"))?;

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
            std::thread::sleep(std::time::Duration::from_millis(45));
            system_ctl::perform_input(&InputAction::Hotkey {
                keys: vec!["ctrl".into(), "a".into()],
            })?;
            system_ctl::perform_input(&InputAction::Hotkey {
                keys: vec!["backspace".into()],
            })?;
            if let Some(text) = value {
                if !text.is_empty() {
                    system_ctl::perform_input(&InputAction::TypeText {
                        text: text.to_string(),
                    })?;
                }
            }
            if press_enter {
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
fn win_snapshot_window_elements(hwnd_opt: Option<u64>, max_items: usize) -> Vec<UiElementInfo> {
    use std::collections::HashSet;
    use windows::Win32::Foundation::HWND;
    use windows::Win32::System::Com::{
        CoCreateInstance, CoInitializeEx, CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED,
    };
    use windows::Win32::UI::Accessibility::{
        CUIAutomation, IUIAutomation, TreeScope_Descendants, UIA_BoundingRectanglePropertyId,
        UIA_ControlTypePropertyId, UIA_IsOffscreenPropertyId, UIA_NamePropertyId,
    };
    use windows::Win32::UI::WindowsAndMessaging::GetForegroundWindow;

    let hwnd = match hwnd_opt {
        Some(raw) if raw != 0 => HWND(raw as *mut _),
        _ => {
            let fg = unsafe { GetForegroundWindow() };
            if fg.0.is_null() {
                return Vec::new();
            }
            fg
        }
    };

    let (sw, sh) = system_ctl::screen_size();
    let sw_f = (sw - 1).max(1) as f64;
    let sh_f = (sh - 1).max(1) as f64;

    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let Ok(automation): Result<IUIAutomation, _> =
            CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER)
        else {
            return Vec::new();
        };
        let Ok(root) = automation.ElementFromHandle(hwnd) else {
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

        let Ok(arr) = root.FindAllBuildCache(TreeScope_Descendants, &true_cond, &cache_req) else {
            return Vec::new();
        };
        let len = arr.Length().unwrap_or(0).clamp(0, 800);
        let mut seen = HashSet::new();
        let mut out = Vec::with_capacity(max_items.min(64));

        for i in 0..len {
            if out.len() >= max_items {
                break;
            }
            let Ok(el) = arr.GetElement(i) else { continue };
            if el.CachedIsOffscreen().map(|b| b.as_bool()).unwrap_or(false) {
                continue;
            }
            let Ok(ctype) = el.CachedControlType() else { continue };
            let Some(role) = normalize_role(ctype.0) else { continue };
            let raw_name = el
                .CachedName()
                .map(|b| b.to_string())
                .unwrap_or_default();
            let trimmed = raw_name.trim();
            if trimmed.is_empty() {
                continue;
            }
            let Ok(rc) = el.CachedBoundingRectangle() else { continue };
            let w = rc.right - rc.left;
            let h = rc.bottom - rc.top;
            if w < 8 || h < 8 {
                continue;
            }
            if rc.right <= 0 || rc.bottom <= 0 || rc.left >= sw || rc.top >= sh {
                continue;
            }

            let left = rc.left.clamp(0, sw - 1);
            let top = rc.top.clamp(0, sh - 1);
            let right = rc.right.clamp(left + 1, sw);
            let bottom = rc.bottom.clamp(top + 1, sh);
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

            let name = crate::memory::truncate_chars(trimmed, 64);
            let key = (role, name.to_ascii_lowercase(), nx / 12, ny / 12);
            if !seen.insert(key) {
                continue;
            }
            out.push(UiElementInfo {
                role: role.to_string(),
                name,
                nx,
                ny,
                box_norm: [bx, by, bw, bh],
                rect_px: [left, top, cw, ch],
            });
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
            },
            UiElementInfo {
                role: "button".into(),
                name: "Save".into(),
                nx: 200,
                ny: 100,
                box_norm: [180, 90, 40, 20],
                rect_px: [180, 90, 40, 20],
            },
            UiElementInfo {
                role: "input".into(),
                name: "Address and search bar".into(),
                nx: 500,
                ny: 50,
                box_norm: [200, 30, 600, 40],
                rect_px: [200, 30, 600, 40],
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
}
