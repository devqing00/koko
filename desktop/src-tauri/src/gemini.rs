use crate::capture;
use crate::memory;
use crate::state::{AppState, ModelTier, VisualCache};
use crate::system_ctl;
use reqwest::Client;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::sync::atomic::Ordering;

/// Ultra-lean system prompt (~215 tokens) — strictly enforces crisp VisualDeck JSON with zero fluff!
pub const KOKO_SYSTEM_PROMPT: &str = r#"You are koko, a sharp, visual desktop companion on Windows.
Return ONLY valid JSON (no markdown fences) matching:
{"topic":"<=5 words","say":"1-2 short plain sentences","checked_by_code":bool,"cards":[...1 to 3 cards...]}

Card kinds (pick what communicates fastest; avoid walls of text):
1. {"kind":"takeaway","title":"<=4 words","body":"<=38 words","accent":"<=4 words or null"}
2. {"kind":"diagram","variant":"flow"|"timeline"|"bars","title":"<=4 words","nodes":[{"id":"1","label":"<=3 words","value":number|null,"detail":"<=18 words","highlight":bool}]}
3. {"kind":"table","title":"<=4 words","columns":["max 4 short cols"],"rows":[["cells"]],"highlight_row":index|null}
4. {"kind":"formula","title":"<=4 words","expression":"JS math using + - * / ^ ( ) sqrt exp sin cos log abs min max","display":"clean Unicode formula","unit":"string","vars":[{"name":"x","label":"short","min":0,"max":10,"step":0.1,"default":5,"unit":""}],"note":"<=18 words"}
5. {"kind":"code_diff","title":"<=4 words","lang":"ts|py|...","before":"<=8 lines","after":"<=8 lines","note":"<=18 words"}

If math/numbers/units need calculation, run code execution first and set checked_by_code:true. Otherwise omit fluff and keep every field tight."#;

const AGENT_SYSTEM_PROMPT: &str = r#"You are koko, a fast, sharp Windows desktop agent.
You see the user's live screen (with cursor pointer overlay), `cursor_norm`, `under_cursor`, active window UI Automation controls (`ui_elements`), and taskbar icons (`taskbar_elements`).
Coordinates for click_at/drag_mouse/move_koko/annotate_screen are normalized 0..1000 across the FULL active monitor INCLUDING the taskbar (top-left=0,0, bottom-right=1000,1000).
Act accurately on the first try:
- NEVER call `control_window(action: "close")` to close an in-app sidebar, drawer, modal, or message info pane — click its Close/Back button via `interact_ui` or press `Escape`! Only pass `confirm_whole_app: true` when the user explicitly asks to exit/quit the entire app.
- Use `control_window` for minimize/maximize/restore/snap/focus (or whole-app close with `confirm_whole_app: true`).
- Prefer `interact_ui` (exact native button/input/tab/menu/chat row name) over blind `click_at`.
- NEVER send blind `Ctrl+A` on whole web/Electron pages (like WhatsApp). Use `type_text` with `target` (or `x,y`) and `clear_first: false` unless explicitly replacing existing input text.
- For chat apps like WhatsApp: first click the specific chat row, then target the bottom message input (`Type a message`), never Koko's own overlay. Koko automatically hides in stealth mode during OS actions and returns as the compact Orb afterward.
- Use `drag_mouse` for dragging sliders, panes, or selections.
- Use `open_app_or_url` for apps, folders, Windows Settings pages, or websites.
- Use `run_cli` (PowerShell) for file, process, build, system, or CLI tasks.
- Every action returns `post_action` (active_window + cursor_norm + under_cursor + ui_elements + taskbar_elements + fresh screenshot) — verify it worked!
- For "where is / show me / explain on screen", use `annotate_screen` with `target` (UI element or taskbar icon name like "WhatsApp icon" or "Docker Desktop") or `box_2d: [ymin, xmin, ymax, xmax]` (0..1000) so the curved SVG arrow and reticle stop precisely at the target edge.
- Use `show_visual` with optional `anchor_x`/`anchor_y` to place smart cards beside the target area; use `remember_fact` / `recall_memory` for local memory.
Reply concisely in plain text describing what you verified."#;

#[derive(Debug, Clone, Deserialize)]
pub struct AskRequest {
    pub prompt: String,
    pub mode: Option<String>, // "silent" | "voice"
    pub image_base64: Option<String>,
    pub dhash: Option<String>,
    pub needs_code: Option<bool>,
    pub force_model: Option<String>,
    pub skip_capture: Option<bool>,
}

#[derive(Debug, Clone, Serialize)]
pub struct AskResponse {
    pub deck: Value,
    pub model_used: String,
    pub cached: bool,
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub cost_usd: f64,
}

/// Detects direct desktop, window, spatial annotation, memory, or CLI commands so Koko switches cleanly to the multi-step tool loop.
pub fn should_act_on_screen(prompt: &str) -> bool {
    let p = format!("{} ", prompt.trim().to_ascii_lowercase());
    let triggers = [
        "click ", "double click ", "right click ", "open ", "launch ", "type ", "press ",
        "scroll ", "switch to ", "focus ", "go to ", "navigate ", "search for ",
        "close ", "play ", "pause ", "fill ", "submit ", "minimize", "maximize", "restore ",
        "snap ", "copy ", "paste ", "run ", "move to ", "point at ", "point to ",
        "where is ", "show me where ", "arrow ", "highlight ", "annotate ",
        "terminal", "powershell", "cli ", "kill ", "remember that ", "recall ",
    ];
    triggers.iter().any(|t| p.starts_with(t) || p.contains(&format!(" {t}")))
}

/// Lightweight heuristic detecting calculations, code debugging, or financial math
/// so 3.5 Flash-Lite handles everyday explanations and 3.8 Flash + code_execution handles precision math.
pub fn should_use_code_execution(prompt: &str, explicit_flag: Option<bool>) -> bool {
    if let Some(f) = explicit_flag {
        return f;
    }
    let p = prompt.to_ascii_lowercase();
    let triggers = [
        "calculate", "compute", "solve", "total", "save", "budget", "percent", "interest",
        "mortgage", "tax", "compound", "stress", "moment", "integral", "derivative", "equation",
        "verify", "check math", "check number", "how much", "3-year", "roi", "formula",
    ];
    triggers.iter().any(|t| p.contains(t))
}

pub fn pick_model(tier: &ModelTier, needs_code: bool, force_model: Option<&str>) -> String {
    if let Some(m) = force_model {
        let trimmed = m.trim();
        if !trimmed.is_empty() {
            return trimmed.to_string();
        }
    }
    match tier {
        ModelTier::Saver => {
            if needs_code {
                "gemini-3.8-flash".to_string()
            } else {
                tier.model_id().to_string()
            }
        }
        ModelTier::Balanced => tier.model_id().to_string(),
        ModelTier::Deep => tier.model_id().to_string(),
    }
}

/// Ordered, deduplicated Gemini fallback chain so transient 429/503s on preview models recover cleanly.
pub fn build_model_chain(preferred: &str) -> Vec<String> {
    let mut chain = Vec::new();
    let trimmed = preferred.trim();
    if !trimmed.is_empty() {
        chain.push(trimmed.to_string());
    }
    for fb in ["gemini-3.5-flash-lite", "gemini-2.5-flash", "gemini-2.5-flash-lite"] {
        if !chain.iter().any(|m| m == fb) {
            chain.push(fb.to_string());
        }
    }
    chain
}

fn unsupported_models() -> &'static std::sync::Mutex<std::collections::HashSet<String>> {
    static SET: std::sync::OnceLock<std::sync::Mutex<std::collections::HashSet<String>>> =
        std::sync::OnceLock::new();
    SET.get_or_init(|| std::sync::Mutex::new(std::collections::HashSet::new()))
}

/// Posts a generateContent request across a fallback chain with retry backoff on transient HTTP/network errors.
/// Immediately aborts on 401/403 (bad key); caches 404/unsupported models so later turns skip wasted roundtrips.
async fn post_gemini_with_fallback(
    api_key: &str,
    chain: &[String],
    body: &Value,
) -> Result<(Value, String), String> {
    if chain.is_empty() {
        return Err("No Gemini models configured".into());
    }
    let active_chain: Vec<String> = {
        let skipped = unsupported_models().lock().ok();
        let filtered: Vec<String> = chain
            .iter()
            .filter(|m| skipped.as_ref().map(|s| !s.contains(*m)).unwrap_or(true))
            .cloned()
            .collect();
        if filtered.is_empty() { chain.to_vec() } else { filtered }
    };

    let client = http_client();
    let mut last_err = String::from("Gemini unavailable");
    'models: for (mi, m) in active_chain.iter().enumerate() {
        let url = format!(
            "https://generativelanguage.googleapis.com/v1beta/models/{m}:generateContent"
        );
        let attempts = 2;
        for attempt in 0..attempts {
            let sent = client
                .post(&url)
                .header("x-goog-api-key", api_key)
                .json(body)
                .send()
                .await;
            let resp = match sent {
                Ok(r) => r,
                Err(e) => {
                    last_err = format!("Network error reaching Gemini ({m}): {e}");
                    crate::log::warn("gemini", &last_err);
                    if attempt + 1 < attempts {
                        tokio::time::sleep(std::time::Duration::from_millis(450)).await;
                    }
                    continue;
                }
            };
            let status = resp.status();
            let v: Value = resp.json().await.unwrap_or(Value::Null);
            if status.is_success() {
                if mi > 0 || attempt > 0 {
                    crate::log::info("gemini", &format!("Succeeded on {m} (chain idx {mi}, attempt {attempt})"));
                }
                return Ok((v, m.clone()));
            }
            let msg = v["error"]["message"].as_str().unwrap_or("Gemini API error").to_string();
            last_err = format!("HTTP {status} on {m}: {msg}");
            let code = status.as_u16();
            if matches!(code, 401 | 403) {
                crate::log::err("gemini", &last_err);
                break 'models;
            }
            let msg_l = msg.to_ascii_lowercase();
            if code == 404
                || (code == 400 && (msg_l.contains("not found") || msg_l.contains("not supported")))
            {
                if let Ok(mut set) = unsupported_models().lock() {
                    set.insert(m.clone());
                }
                crate::log::warn("gemini", &format!("Cached unsupported model {m}: {last_err}"));
                continue 'models;
            }
            let transient = matches!(code, 429 | 500 | 502 | 503 | 504);
            if !transient {
                crate::log::warn("gemini", &format!("Skipping {m} after {last_err}"));
                continue 'models;
            }
            crate::log::warn(
                "gemini",
                &format!("Transient error ({last_err}), retry {}/{}", attempt + 1, attempts),
            );
            if attempt + 1 < attempts {
                tokio::time::sleep(std::time::Duration::from_millis(450)).await;
            }
        }
    }
    Err(last_err)
}

/// Robustly extract a JSON object even if a code_execution turn wraps text around it.
pub fn extract_json_object(raw: &str) -> Result<Value, String> {
    let trimmed = raw.trim();
    if let Ok(v) = serde_json::from_str::<Value>(trimmed) {
        if v.is_object() {
            return Ok(v);
        }
    }
    let stripped = trimmed
        .strip_prefix("```json")
        .or_else(|| trimmed.strip_prefix("```"))
        .map(|s| s.trim_end().trim_end_matches("```").trim())
        .unwrap_or(trimmed);
    if let Ok(v) = serde_json::from_str::<Value>(stripped) {
        if v.is_object() {
            return Ok(v);
        }
    }
    let start = stripped.find('{').ok_or("No JSON object start found in model reply")?;
    let end = stripped.rfind('}').ok_or("No JSON object end found in model reply")?;
    serde_json::from_str::<Value>(&stripped[start..=end])
        .map_err(|e| format!("Invalid JSON in model reply: {e}"))
}

/// Multi-step direct screen-action agent (up to 8 turns) using `gemini-3.8-flash` function calling.
pub async fn run_agent_turn(state: &AppState, api_key: &str, req: AskRequest) -> Result<AskResponse, String> {
    state.agent_abort.store(false, Ordering::SeqCst);

    let (allow_actions, cap) = {
        let s = state.settings.lock().map_err(|_| "settings lock poisoned")?;
        (s.allow_agent_actions, s.daily_budget_usd)
    };
    let _stealth = if allow_actions {
        Some(system_ctl::ActionStealthGuard::enter(state))
    } else {
        system_ctl::restore_external_focus(state);
        None
    };

    let model_chain = build_model_chain("gemini-3.8-flash");
    let initial_img = match req.image_base64.clone().filter(|s| !s.is_empty()) {
        Some(b64) => Some(b64),
        None => capture::capture_screen_compact(None, 1024, 74).ok().map(|e| e.base64_jpeg),
    };
    let active_win = system_ctl::active_window();
    let active_title = active_win.as_ref().map(|w| w.title.clone()).unwrap_or_default();
    let target_hwnd = active_win
        .as_ref()
        .map(|w| w.hwnd)
        .or_else(|| system_ctl::best_external_hwnd(Some(state)));
    let ui_elements = crate::uia::snapshot_window_elements(target_hwnd, 64);
    let taskbar_elements = crate::uia::snapshot_taskbar_elements(20);
    let cursor_norm = system_ctl::cursor_norm();
    let under_cursor = crate::uia::element_under_cursor();
    let brain_ctx = memory::relevant_brain_context(&active_title, &req.prompt);

    let mut first_parts = Vec::new();
    if let Some(b64) = initial_img {
        first_parts.push(json!({
            "inline_data": { "mime_type": "image/jpeg", "data": b64 }
        }));
    }
    let ui_json = serde_json::to_string(&ui_elements).unwrap_or_else(|_| "[]".into());
    let taskbar_json = serde_json::to_string(&taskbar_elements).unwrap_or_else(|_| "[]".into());
    let cursor_json = serde_json::to_string(&cursor_norm).unwrap_or_else(|_| "null".into());
    let under_cursor_json = serde_json::to_string(&under_cursor).unwrap_or_else(|_| "null".into());
    let prompt_block = if brain_ctx.is_empty() {
        format!(
            "Active window: {active_title}\nCursor (0..1000): {cursor_json}\nUnder cursor: {under_cursor_json}\nUI elements: {ui_json}\nTaskbar elements: {taskbar_json}\nUser command: {}",
            req.prompt
        )
    } else {
        format!(
            "Active window: {active_title}\nCursor (0..1000): {cursor_json}\nUnder cursor: {under_cursor_json}\nUI elements: {ui_json}\nTaskbar elements: {taskbar_json}\nLocal memory:\n{brain_ctx}\nUser command: {}",
            req.prompt
        )
    };
    first_parts.push(json!({ "text": prompt_block }));

    let mut contents = vec![json!({ "role": "user", "parts": first_parts })];
    let tools = json!([{ "functionDeclarations": system_ctl::agent_tool_declarations(allow_actions, false) }]);

    let mut total_in = 0u64;
    let mut total_out = 0u64;
    let mut total_cost = 0.0f64;
    let mut action_log: Vec<String> = Vec::new();
    let mut visual_pushed = false;
    let mut final_text = String::new();
    let mut last_model_used = model_chain[0].clone();

    for _step in 0..8 {
        if state.agent_abort.load(Ordering::SeqCst) {
            final_text = "Stopped action sequence.".into();
            break;
        }
        {
            let mut ledger = state.ledger.lock().map_err(|_| "ledger lock poisoned")?;
            ledger.check_budget(cap)?;
        }

        let body = json!({
            "system_instruction": { "parts": [{ "text": AGENT_SYSTEM_PROMPT }] },
            "contents": contents,
            "tools": tools,
            "generationConfig": { "maxOutputTokens": 600 }
        });

        let (payload, used_model) = post_gemini_with_fallback(api_key, &model_chain, &body).await?;
        last_model_used = used_model.clone();

        let in_tok = payload["usageMetadata"]["promptTokenCount"].as_u64().unwrap_or(0);
        let out_tok = payload["usageMetadata"]["candidatesTokenCount"].as_u64().unwrap_or(0);
        total_in += in_tok;
        total_out += out_tok;
        {
            let mut ledger = state.ledger.lock().map_err(|_| "ledger lock poisoned")?;
            total_cost += ledger.record(&used_model, in_tok, out_tok);
            ledger.save();
            state.emit_event("koko://usage", serde_json::to_value(&*ledger).unwrap_or(Value::Null));
        }

        let candidate_content = payload["candidates"][0]["content"].clone();
        let cparts = candidate_content["parts"].as_array().cloned().unwrap_or_default();
        contents.push(candidate_content);

        let mut fn_calls = Vec::new();
        for p in &cparts {
            if let Some(fc) = p.get("functionCall") {
                fn_calls.push(fc.clone());
            } else if let Some(t) = p["text"].as_str() {
                final_text.push_str(t);
            }
        }

        if fn_calls.is_empty() {
            break;
        }

        let mut response_parts = Vec::new();
        let mut did_os_input = false;
        let mut fresh_jpeg: Option<String> = None;

        for fc in fn_calls {
            let name = fc["name"].as_str().unwrap_or("");
            let args = fc.get("args").cloned().unwrap_or_else(|| json!({}));
            if name == "show_visual" {
                visual_pushed = true;
            }
            if matches!(
                name,
                "click_at"
                    | "drag_mouse"
                    | "interact_ui"
                    | "control_window"
                    | "type_text"
                    | "press_hotkey"
                    | "scroll_screen"
                    | "open_app_or_url"
                    | "focus_window"
            ) {
                did_os_input = true;
            }
            action_log.push(name.to_string());
            let (result, maybe_jpg) = system_ctl::execute_agent_tool(state, name, &args, allow_actions);
            if maybe_jpg.is_some() {
                fresh_jpeg = maybe_jpg;
            }
            response_parts.push(json!({
                "functionResponse": {
                    "name": name,
                    "response": result
                }
            }));
        }

        if did_os_input {
            tokio::time::sleep(std::time::Duration::from_millis(240)).await;
        }
        if let Some(jpg) = fresh_jpeg {
            response_parts.push(json!({
                "inline_data": { "mime_type": "image/jpeg", "data": jpg }
            }));
        }
        contents.push(json!({ "role": "user", "parts": response_parts }));
    }

    let summary = if !final_text.trim().is_empty() {
        final_text.trim().to_string()
    } else if !action_log.is_empty() {
        format!("Done: {}", action_log.join(" → "))
    } else {
        "Done.".to_string()
    };

    memory::append_turn("user", &req.prompt);
    memory::append_turn("koko", &summary);

    let deck = if visual_pushed {
        state
            .active_deck
            .lock()
            .ok()
            .and_then(|g| g.clone())
            .unwrap_or_else(|| json!({ "id": uuid::Uuid::new_v4().to_string(), "topic": "Action Complete", "say": summary, "source": "gemini", "cards": [] }))
    } else {
        json!({
            "id": uuid::Uuid::new_v4().to_string(),
            "topic": "Action Done",
            "say": memory::truncate_chars(&summary, 110),
            "source": "gemini",
            "cards": [{
                "kind": "takeaway",
                "title": "Action summary",
                "body": memory::truncate_chars(&summary, 220),
                "accent": if action_log.is_empty() { Value::Null } else { json!(format!("{} steps", action_log.len())) }
            }]
        })
    };

    Ok(AskResponse {
        deck,
        model_used: last_model_used,
        cached: false,
        input_tokens: total_in,
        output_tokens: total_out,
        cost_usd: total_cost,
    })
}

pub async fn ask_visual(state: &AppState, api_key: &str, req: AskRequest) -> Result<AskResponse, String> {
    let allow_actions = state.settings.lock().map(|s| s.allow_agent_actions).unwrap_or(false);
    let skip_capture = req.skip_capture.unwrap_or(false);
    if !skip_capture && allow_actions && should_act_on_screen(&req.prompt) {
        return run_agent_turn(state, api_key, req).await;
    }

    let mode = req.mode.clone().unwrap_or_else(|| "silent".into());
    let needs_code = should_use_code_execution(&req.prompt, req.needs_code);
    let dhash_key = req.dhash.as_deref().unwrap_or("no-image");

    // 1. Check LRU visual cache FIRST -> 0 tokens spent on repeat questions / same screen!
    let cache_key = VisualCache::make_key(dhash_key, &req.prompt, &mode, needs_code);
    if let Ok(mut cache) = state.cache.lock() {
        if let Some(hit) = cache.get(&cache_key) {
            cache.save();
            if let Ok(mut ledger) = state.ledger.lock() {
                ledger.record_cache_hit();
                ledger.save();
                state.emit_event("koko://usage", serde_json::to_value(&*ledger).unwrap_or(Value::Null));
            }
            return Ok(AskResponse {
                deck: hit,
                model_used: "cache".into(),
                cached: true,
                input_tokens: 0,
                output_tokens: 0,
                cost_usd: 0.0,
            });
        }
    }

    // 2. Enforce daily $ budget cap before making any paid API call
    let (tier, cap) = {
        let s = state.settings.lock().map_err(|_| "settings lock poisoned")?;
        (s.model_tier.clone(), s.daily_budget_usd)
    };
    {
        let mut ledger = state.ledger.lock().map_err(|_| "ledger lock poisoned")?;
        ledger.check_budget(cap)?;
    }

    let model = pick_model(&tier, needs_code, req.force_model.as_deref());
    let ctx = memory::compact_context(4, 140);
    let active_title = system_ctl::active_window().map(|w| w.title).unwrap_or_default();
    let brain_ctx = memory::relevant_brain_context(&active_title, &req.prompt);

    let mut parts = Vec::new();
    if let Some(b64) = &req.image_base64 {
        if !b64.is_empty() {
            parts.push(json!({
                "inline_data": {
                    "mime_type": "image/jpeg",
                    "data": b64
                }
            }));
        }
    }

    let mut prompt_sections = Vec::new();
    if !brain_ctx.is_empty() {
        prompt_sections.push(format!("Local memory:\n{brain_ctx}"));
    }
    if !ctx.is_empty() {
        prompt_sections.push(format!("Recent:\n{ctx}"));
    }
    prompt_sections.push(format!("Request: {}", req.prompt));
    let prompt_text = prompt_sections.join("\n\n");
    parts.push(json!({ "text": prompt_text }));

    let mut body = json!({
        "system_instruction": { "parts": [{ "text": KOKO_SYSTEM_PROMPT }] },
        "contents": [{ "role": "user", "parts": parts }],
        "generationConfig": {
            "maxOutputTokens": if needs_code { 1200 } else { 700 }
        }
    });

    if needs_code {
        body["tools"] = json!([{ "code_execution": {} }]);
    } else {
        body["generationConfig"]["responseMimeType"] = json!("application/json");
    }

    // Resilient call: preview models are frequently overloaded (HTTP 503/429). Retry with a short
    // backoff, then fall through to stable models so the user never sees "too much traffic".
    let chain = build_model_chain(&model);
    let (payload, model) = post_gemini_with_fallback(api_key, &chain, &body).await?;

    let input_tokens = payload["usageMetadata"]["promptTokenCount"].as_u64().unwrap_or(0);
    let output_tokens = payload["usageMetadata"]["candidatesTokenCount"].as_u64().unwrap_or(0);

    let mut text_buf = String::new();
    let mut code_ran = false;
    if let Some(cparts) = payload["candidates"][0]["content"]["parts"].as_array() {
        for p in cparts {
            if p.get("executableCode").is_some() || p.get("codeExecutionResult").is_some() {
                code_ran = true;
            }
            if let Some(t) = p["text"].as_str() {
                text_buf.push_str(t);
            }
        }
    }

    let mut deck = system_ctl::normalize_deck(extract_json_object(&text_buf)?);
    if let Some(obj) = deck.as_object_mut() {
        obj.entry("id").or_insert_with(|| json!(uuid::Uuid::new_v4().to_string()));
        obj.insert("source".into(), json!("gemini"));
        if code_ran {
            obj.insert("checked_by_code".into(), json!(true));
        }
    }

    let cost_usd = {
        let mut ledger = state.ledger.lock().map_err(|_| "ledger lock poisoned")?;
        let c = ledger.record(&model, input_tokens, output_tokens);
        ledger.save();
        state.emit_event("koko://usage", serde_json::to_value(&*ledger).unwrap_or(Value::Null));
        c
    };

    if let Ok(mut cache) = state.cache.lock() {
        cache.insert(cache_key, deck.clone());
        cache.save();
    }

    memory::append_turn("user", &req.prompt);
    if let Some(say) = deck["say"].as_str() {
        memory::append_turn("koko", say);
    }

    Ok(AskResponse {
        deck,
        model_used: model,
        cached: false,
        input_tokens,
        output_tokens,
        cost_usd,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn smart_escalation_routes_math_to_3_8_flash_and_default_to_3_5_flash_lite() {
        assert!(!should_use_code_execution("explain this paragraph simply", None));
        assert!(should_use_code_execution("calculate the 3-year total cost", None));
        assert_eq!(pick_model(&ModelTier::Saver, false, None), "gemini-3.5-flash-lite");
        assert_eq!(pick_model(&ModelTier::Saver, true, None), "gemini-3.8-flash");
        assert_eq!(pick_model(&ModelTier::Balanced, false, None), "gemini-3.8-flash");
        assert_eq!(pick_model(&ModelTier::Deep, false, None), "gemini-4-neon");
    }

    #[test]
    fn action_intent_detector_distinguishes_commands_from_explanations() {
        assert!(should_act_on_screen("click the blue Send button"));
        assert!(should_act_on_screen("open notepad and type hello"));
        assert!(should_act_on_screen("scroll down please"));
        assert!(!should_act_on_screen("explain this contract clause"));
        assert!(!should_act_on_screen("what is wrong with this loop"));
    }

    #[test]
    fn extract_json_object_handles_fences_and_surrounding_prose() {
        let raw = "Sure!\n```json\n{\"topic\":\"Test\",\"say\":\"Hi\",\"checked_by_code\":true,\"cards\":[]}\n```\n";
        let v = extract_json_object(raw).unwrap();
        assert_eq!(v["topic"], "Test");
        assert_eq!(v["checked_by_code"], true);
    }

    #[test]
    fn build_model_chain_deduplicates_and_orders_fallbacks() {
        let c1 = build_model_chain("gemini-3.8-flash");
        assert_eq!(
            c1,
            vec![
                "gemini-3.8-flash",
                "gemini-3.5-flash-lite",
                "gemini-2.5-flash",
                "gemini-2.5-flash-lite"
            ]
        );
        let c2 = build_model_chain("gemini-3.5-flash-lite");
        assert_eq!(
            c2,
            vec!["gemini-3.5-flash-lite", "gemini-2.5-flash", "gemini-2.5-flash-lite"]
        );
        let c3 = build_model_chain("");
        assert_eq!(
            c3,
            vec!["gemini-3.5-flash-lite", "gemini-2.5-flash", "gemini-2.5-flash-lite"]
        );
    }
}

fn http_client() -> Client {
    use std::sync::OnceLock;
    static C: OnceLock<Client> = OnceLock::new();
    C.get_or_init(|| {
        Client::builder()
            .timeout(std::time::Duration::from_secs(45))
            .pool_idle_timeout(std::time::Duration::from_secs(60))
            .build()
            .unwrap_or_else(|_| Client::new())
    })
    .clone()
}
