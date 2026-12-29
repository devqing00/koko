use crate::capture;
use crate::gemini::{extract_json_object, AskResponse, KOKO_SYSTEM_PROMPT};
use crate::memory;
use crate::state::{data_dir, AppState, VisualCache, BRIDGE_PORT};
use crate::system_ctl;
use base64::engine::general_purpose::STANDARD as B64;
use base64::Engine;
use serde::Serialize;
use serde_json::{json, Value};
use std::fs;
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::Arc;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, ChildStdin, ChildStdout, Command};

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

#[derive(Debug, Clone, Serialize)]
pub struct AgyStatus {
    pub installed: bool,
    pub path: Option<String>,
    pub version: Option<String>,
    pub mcp_config_path: String,
    pub mcp_connected: bool,
    pub bundled_mcp_path: Option<String>,
}

/// Persistent warm Antigravity CLI session using `--input-format stream-json --output-format stream-json`.
/// Avoids 3-5s cold-start per turn and preserves continuous multi-turn context!
pub struct AgyDaemon {
    child: Child,
    stdin: ChildStdin,
    stdout: BufReader<ChildStdout>,
    stderr_buf: Arc<std::sync::Mutex<String>>,
    config_sig: String,
    turn_count: u32,
}

fn extract_step_tool_name(v: &Value) -> Option<&str> {
    v["tool_name"]
        .as_str()
        .or_else(|| v["step_update"]["tool_name"].as_str())
        .or_else(|| v["step_update"]["tool_info"]["name"].as_str())
}

fn extract_step_text_delta(v: &Value) -> Option<&str> {
    v["text_delta"]
        .as_str()
        .or_else(|| v["step_update"]["text_delta"].as_str())
        .or_else(|| v["step_update"]["delta"].as_str())
}

fn extract_step_full_text(v: &Value) -> Option<&str> {
    let step_type = v["step_type"]
        .as_str()
        .or_else(|| v["step_update"]["step_type"].as_str())
        .unwrap_or("");
    if step_type == "agent_response" {
        return v["text"]
            .as_str()
            .or_else(|| v["response"].as_str())
            .or_else(|| v["step_update"]["text"].as_str())
            .or_else(|| v["step_update"]["response"].as_str())
            .or_else(|| v["step_update"]["content"].as_str());
    }
    None
}

fn extract_result_text(v: &Value) -> Option<String> {
    if let Some(s) = v["response"]
        .as_str()
        .or_else(|| v["result"]["response"].as_str())
        .or_else(|| v["output"].as_str())
        .or_else(|| v["text"].as_str())
        .filter(|s| !s.trim().is_empty())
    {
        return Some(s.to_string());
    }
    if let Some(obj) = v.get("structured_output").filter(|o| o.is_object()) {
        return Some(obj.to_string());
    }
    None
}

impl AgyDaemon {
    async fn spawn(bin: &PathBuf, agy_model: &str, allow_actions: bool) -> Result<Self, String> {
        let mut cmd = Command::new(bin);
        cmd.arg("--input-format")
            .arg("stream-json")
            .arg("--output-format")
            .arg("stream-json")
            .arg("--add-dir")
            .arg(data_dir())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());

        // Only emit --effort when no explicit --model is set (per agy CLI grammar)
        if agy_model.is_empty() {
            cmd.arg("--effort").arg("low");
        } else {
            cmd.arg("--model").arg(agy_model);
        }
        // In headless mode, allow screenshot reads & MCP calls without silent soft-denials
        if allow_actions {
            cmd.arg("--dangerously-skip-permissions");
        }
        #[cfg(windows)]
        {
            cmd.creation_flags(CREATE_NO_WINDOW);
        }

        let mut child = cmd
            .spawn()
            .map_err(|e| format!("Failed launching warm Antigravity daemon (`agy`): {e}"))?;
        let stdin = child.stdin.take().ok_or("Failed to capture agy stdin")?;
        let stdout = child.stdout.take().ok_or("Failed to capture agy stdout")?;
        let stderr_buf = Arc::new(std::sync::Mutex::new(String::new()));
        if let Some(stderr) = child.stderr.take() {
            let buf_clone = stderr_buf.clone();
            tokio::spawn(async move {
                let mut reader = BufReader::new(stderr);
                let mut err_line = String::new();
                while let Ok(n) = reader.read_line(&mut err_line).await {
                    if n == 0 {
                        break;
                    }
                    if let Ok(mut g) = buf_clone.lock() {
                        g.push_str(&err_line);
                        if g.len() > 2048 {
                            let cut = g.len() - 1024;
                            g.drain(..cut);
                        }
                    }
                    err_line.clear();
                }
            });
        }
        let config_sig = format!("{agy_model}|{allow_actions}");

        Ok(Self {
            child,
            stdin,
            stdout: BufReader::new(stdout),
            stderr_buf,
            config_sig,
            turn_count: 0,
        })
    }

    fn is_alive(&mut self) -> bool {
        matches!(self.child.try_wait(), Ok(None))
    }

    fn recent_stderr(&self) -> String {
        self.stderr_buf
            .lock()
            .map(|s| s.trim().to_string())
            .unwrap_or_default()
    }

    async fn send_turn(&mut self, content: &str, state: &AppState) -> Result<String, String> {
        if let Ok(mut g) = self.stderr_buf.lock() {
            g.clear();
        }
        let user_line = json!({
            "event": "user",
            "message": { "content": content }
        })
        .to_string();
        self.stdin
            .write_all(format!("{user_line}\n").as_bytes())
            .await
            .map_err(|e| format!("Failed writing to warm agy daemon: {e}"))?;
        self.stdin
            .flush()
            .await
            .map_err(|e| format!("Failed flushing agy stdin: {e}"))?;

        let mut streamed_text = String::new();
        let mut last_agent_text = String::new();
        let mut line = String::new();

        loop {
            line.clear();
            let read_res = tokio::time::timeout(
                std::time::Duration::from_secs(90),
                self.stdout.read_line(&mut line),
            )
            .await
            .map_err(|_| "Antigravity stream timed out after 90s".to_string())?
            .map_err(|e| format!("Failed reading agy stream: {e}"))?;

            if read_res == 0 {
                let err_tail = self.recent_stderr();
                if !err_tail.is_empty() {
                    return Err(format!("Antigravity exited: {}", memory::truncate_chars(&err_tail, 180)));
                }
                return Err("Antigravity daemon exited unexpectedly (run `agy` in terminal to sign in)".into());
            }

            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }
            let Ok(v) = serde_json::from_str::<Value>(trimmed) else {
                continue;
            };

            let ev = v["event"].as_str().unwrap_or("");
            match ev {
                "init" => continue,
                "step_update" => {
                    if let Some(tool) = extract_step_tool_name(&v) {
                        state.emit_event(
                            "koko://agy-step",
                            json!({ "kind": "tool", "tool_name": tool, "label": format!("Antigravity · {tool}") }),
                        );
                    }
                    if let Some(delta) = extract_step_text_delta(&v) {
                        streamed_text.push_str(delta);
                        state.emit_event(
                            "koko://agy-step",
                            json!({ "kind": "delta", "label": "Antigravity · Streaming…" }),
                        );
                    }
                    if let Some(full) = extract_step_full_text(&v) {
                        if !full.trim().is_empty() {
                            last_agent_text = full.to_string();
                        }
                    }
                }
                "result" => {
                    self.turn_count += 1;
                    if let Some(err) = v["error"]
                        .as_str()
                        .or_else(|| v["result"]["error"].as_str())
                        .filter(|s| !s.is_empty())
                    {
                        return Err(format!("Antigravity error: {}", memory::truncate_chars(err, 180)));
                    }
                    let status = v["status"]
                        .as_str()
                        .or_else(|| v["result"]["status"].as_str())
                        .unwrap_or("ok");
                    if status.eq_ignore_ascii_case("error") || status.eq_ignore_ascii_case("failed") {
                        let err_tail = self.recent_stderr();
                        return Err(if err_tail.is_empty() {
                            format!("Antigravity turn failed ({status})")
                        } else {
                            format!("Antigravity failed ({status}): {}", memory::truncate_chars(&err_tail, 160))
                        });
                    }
                    if let Some(resp) = extract_result_text(&v) {
                        return Ok(resp);
                    }
                    if !streamed_text.trim().is_empty() {
                        return Ok(streamed_text);
                    }
                    if !last_agent_text.trim().is_empty() {
                        return Ok(last_agent_text);
                    }
                    return Ok(String::new());
                }
                _ => {
                    if let Some(err) = v["error"].as_str().filter(|s| !s.is_empty()) {
                        return Err(format!("Antigravity error: {}", memory::truncate_chars(err, 180)));
                    }
                }
            }
        }
    }
}

pub fn agy_mcp_config_path() -> PathBuf {
    let home = dirs::home_dir().unwrap_or_else(|| PathBuf::from("."));
    home.join(".gemini").join("config").join("mcp_config.json")
}

/// Finds bundled `koko-mcp.mjs` right next to `koko.exe` (or local dev `../mcp/dist/index.js`).
pub fn find_bundled_mcp_script() -> Option<PathBuf> {
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            let beside = dir.join("koko-mcp.mjs");
            if beside.exists() {
                return Some(beside);
            }
            let dev_rel = dir.join("..").join("..").join("..").join("..").join("mcp").join("dist").join("index.js");
            if dev_rel.exists() {
                return Some(dev_rel);
            }
        }
    }
    let fallback = PathBuf::from("koko-mcp.mjs");
    if fallback.exists() {
        return Some(fallback);
    }
    None
}

pub fn is_mcp_connected() -> bool {
    let p = agy_mcp_config_path();
    fs::read_to_string(p)
        .ok()
        .and_then(|s| serde_json::from_str::<Value>(&s).ok())
        .and_then(|v| v["mcpServers"].get("koko").cloned())
        .is_some()
}

/// Safely merges `"koko"` into an existing `mcp_config.json` without touching other servers.
pub fn merge_mcp_config_json(existing: Option<&str>, mcp_script: &str, bridge_url: &str) -> Result<String, String> {
    let mut root: Value = match existing {
        Some(raw) if !raw.trim().is_empty() => {
            serde_json::from_str(raw).map_err(|e| format!("Existing mcp_config.json is invalid JSON: {e}"))?
        }
        _ => json!({}),
    };
    if !root.is_object() {
        root = json!({});
    }
    let servers = root
        .as_object_mut()
        .unwrap()
        .entry("mcpServers")
        .or_insert_with(|| json!({}));
    if !servers.is_object() {
        *servers = json!({});
    }
    servers.as_object_mut().unwrap().insert(
        "koko".into(),
        json!({
            "command": "node",
            "args": [mcp_script],
            "env": {
                "KOKO_BRIDGE_URL": bridge_url
            }
        }),
    );
    serde_json::to_string_pretty(&root).map_err(|e| format!("Failed serializing mcp_config.json: {e}"))
}

#[derive(Debug, Clone, Serialize)]
pub struct ConnectMcpResult {
    pub ok: bool,
    pub config_path: String,
    pub mcp_script: String,
    pub message: String,
}

/// 1-click auto-setup: registers bundled `koko-mcp.mjs` into `~/.gemini/config/mcp_config.json`.
pub fn connect_koko_mcp() -> Result<ConnectMcpResult, String> {
    let script = find_bundled_mcp_script()
        .map(|p| p.to_string_lossy().to_string())
        .unwrap_or_else(|| "C:\\koko\\koko-mcp.mjs".to_string());
    let cfg_path = agy_mcp_config_path();
    if let Some(parent) = cfg_path.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("Could not create config dir: {e}"))?;
    }
    let existing = fs::read_to_string(&cfg_path).ok();
    let bridge_url = format!("http://127.0.0.1:{BRIDGE_PORT}");
    let merged = merge_mcp_config_json(existing.as_deref(), &script, &bridge_url)?;
    fs::write(&cfg_path, merged).map_err(|e| format!("Could not write {}: {e}", cfg_path.display()))?;
    let cfg_str = cfg_path.to_string_lossy().to_string();
    Ok(ConnectMcpResult {
        ok: true,
        message: format!("Saved `koko` MCP server into {cfg_str}"),
        config_path: cfg_str,
        mcp_script: script,
    })
}

static AGY_BIN_CACHE: std::sync::OnceLock<Option<PathBuf>> = std::sync::OnceLock::new();

pub fn find_agy_binary() -> Option<PathBuf> {
    AGY_BIN_CACHE
        .get_or_init(|| {
            let mut candidates: Vec<PathBuf> = Vec::new();
            #[cfg(windows)]
            {
                if let Some(local) = dirs::data_local_dir() {
                    candidates.push(local.join("agy").join("bin").join("agy.exe"));
                    candidates.push(local.join("Programs").join("agy").join("agy.exe"));
                }
                candidates.push(PathBuf::from("agy.exe"));
                candidates.push(PathBuf::from("agy"));
            }
            #[cfg(not(windows))]
            {
                if let Some(home) = dirs::home_dir() {
                    candidates.push(home.join(".local").join("bin").join("agy"));
                }
                candidates.push(PathBuf::from("agy"));
            }

            for cand in candidates {
                if cand.is_absolute() {
                    if cand.exists() {
                        return Some(cand);
                    }
                    continue;
                }
                if run_version_with_timeout(&cand, 2000).is_some() {
                    return Some(cand);
                }
            }
            None
        })
        .clone()
}

fn run_version_with_timeout(bin: &PathBuf, timeout_ms: u64) -> Option<String> {
    let mut cmd = std::process::Command::new(bin);
    cmd.arg("--version")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    let mut child = cmd.spawn().ok()?;
    let deadline = std::time::Instant::now() + std::time::Duration::from_millis(timeout_ms);
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                if !status.success() {
                    return None;
                }
                let out = child.wait_with_output().ok()?;
                let s = String::from_utf8_lossy(&out.stdout).trim().to_string();
                return Some(s);
            }
            Ok(None) => {
                if std::time::Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    return None;
                }
                std::thread::sleep(std::time::Duration::from_millis(25));
            }
            Err(_) => return None,
        }
    }
}

pub fn detect_agy() -> AgyStatus {
    let mcp_config_path = agy_mcp_config_path().to_string_lossy().to_string();
    let mcp_connected = is_mcp_connected();
    let bundled_mcp_path = find_bundled_mcp_script().map(|p| p.to_string_lossy().to_string());
    let Some(bin) = find_agy_binary() else {
        return AgyStatus {
            installed: false,
            path: None,
            version: None,
            mcp_config_path,
            mcp_connected,
            bundled_mcp_path,
        };
    };
    let version = run_version_with_timeout(&bin, 2000).filter(|s| !s.is_empty());

    AgyStatus {
        installed: true,
        path: Some(bin.to_string_lossy().to_string()),
        version,
        mcp_config_path,
        mcp_connected,
        bundled_mcp_path,
    }
}

fn save_capture_for_agy(b64_jpeg: &str) -> Option<PathBuf> {
    let bytes = B64.decode(b64_jpeg.trim()).ok()?;
    let path = data_dir().join("last_capture.jpg");
    fs::write(&path, bytes).ok()?;
    Some(path)
}

pub fn parse_agy_output_to_deck(stdout: &str, fallback_topic: &str) -> Value {
    let trimmed = stdout.trim();
    let inner_text = if let Ok(env) = serde_json::from_str::<Value>(trimmed) {
        env["response"]
            .as_str()
            .or_else(|| env["result"].as_str())
            .or_else(|| env["text"].as_str())
            .or_else(|| env["output"].as_str())
            .map(|s| s.to_string())
            .unwrap_or_else(|| trimmed.to_string())
    } else {
        trimmed.to_string()
    };

    if let Ok(mut deck) = extract_json_object(&inner_text) {
        if deck.get("cards").and_then(|c| c.as_array()).is_some() {
            if let Some(obj) = deck.as_object_mut() {
                obj.entry("id").or_insert_with(|| json!(uuid::Uuid::new_v4().to_string()));
                obj.insert("source".into(), json!("mcp"));
            }
            return deck;
        }
    }

    let clean = inner_text.trim();
    let body = if clean.is_empty() {
        "Antigravity finished your request.".to_string()
    } else {
        memory::truncate_chars(clean, 260)
    };
    let say = memory::truncate_chars(clean.lines().next().unwrap_or(&body), 120);
    json!({
        "id": uuid::Uuid::new_v4().to_string(),
        "topic": memory::truncate_chars(fallback_topic, 42),
        "say": say,
        "source": "mcp",
        "cards": [{
            "kind": "takeaway",
            "title": "Antigravity",
            "body": body,
            "accent": "Quota · $0 API"
        }]
    })
}

/// Silently pre-warms the persistent `agy` stream-json daemon in the background so Turn 1 is instant!
/// MUST be spawned via `tauri::async_runtime::spawn(agy::prewarm_daemon(...))`.
pub async fn prewarm_daemon(state: Arc<AppState>) {
    tokio::time::sleep(std::time::Duration::from_millis(1400)).await;
    let (backend, agy_model, allow_actions) = match state.settings.lock() {
        Ok(s) => (s.ai_backend.clone(), s.agy_model.trim().to_string(), s.allow_agent_actions),
        Err(_) => return,
    };
    if backend == "gemini" {
        return;
    }
    let bin = match tokio::task::spawn_blocking(find_agy_binary).await {
        Ok(Some(b)) => b,
        _ => return,
    };
    let mut guard = state.agy_daemon.lock().await;
    if guard.is_none() {
        if let Ok(d) = AgyDaemon::spawn(&bin, &agy_model, allow_actions).await {
            *guard = Some(d);
        }
    }
}

pub async fn shutdown_daemon(state: &AppState) {
    let mut guard = state.agy_daemon.lock().await;
    if let Some(mut d) = guard.take() {
        drop(d.stdin);
        let _ = tokio::time::timeout(std::time::Duration::from_millis(500), d.child.wait()).await;
    }
}

/// Immediate non-blocking cleanup for synchronous exit callbacks (tray / shortcut / quit_app).
pub fn shutdown_daemon_now(state: &AppState) {
    if let Ok(mut guard) = state.agy_daemon.try_lock() {
        if let Some(mut d) = guard.take() {
            drop(d.stdin);
            let _ = d.child.start_kill();
        }
    }
}

/// Runs a turn on the warm persistent `agy --input-format stream-json --output-format stream-json` daemon.
pub async fn ask_antigravity(
    state: &AppState,
    prompt: &str,
    image_b64: Option<&str>,
    dhash: Option<&str>,
    skip_capture: bool,
) -> Result<AskResponse, String> {
    let bin = find_agy_binary().ok_or_else(|| {
        "AGY_NOT_FOUND: Install Antigravity CLI first (PowerShell: irm https://antigravity.google/cli/install.ps1 | iex) and sign in with `agy`."
            .to_string()
    })?;

    let dhash_key = if skip_capture { "text-only" } else { dhash.unwrap_or("agy-screen") };
    let cache_key = VisualCache::make_key(dhash_key, prompt, "antigravity", false);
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
                model_used: "antigravity-cache".into(),
                cached: true,
                input_tokens: 0,
                output_tokens: 0,
                cost_usd: 0.0,
            });
        }
    }

    let (agy_model, allow_actions) = {
        let s = state.settings.lock().map_err(|_| "settings lock poisoned")?;
        (s.agy_model.trim().to_string(), s.allow_agent_actions)
    };
    let sig = format!("{agy_model}|{allow_actions}");

    let img_owned = image_b64.filter(|s| !s.is_empty()).map(|s| s.to_string());
    let (capture_path, active_title) = tokio::task::spawn_blocking(move || {
        let cap = if skip_capture {
            None
        } else {
            match img_owned {
                Some(b64) => save_capture_for_agy(&b64),
                None => capture::capture_screen_compact(None, 896, 68)
                    .ok()
                    .and_then(|enc| save_capture_for_agy(&enc.base64_jpeg)),
            }
        };
        let title = system_ctl::active_window().map(|w| w.title).unwrap_or_default();
        (cap, title)
    })
    .await
    .unwrap_or((None, String::new()));

    let prev_deck_id = state
        .active_deck
        .lock()
        .ok()
        .and_then(|g| g.as_ref().and_then(|d| d["id"].as_str().map(|s| s.to_string())));

    // Ensure warm daemon is alive & matches settings
    let mut daemon_guard = state.agy_daemon.lock().await;
    let need_spawn = match daemon_guard.as_mut() {
        Some(d) => !d.is_alive() || d.config_sig != sig,
        None => true,
    };
    if need_spawn {
        if let Some(mut old) = daemon_guard.take() {
            drop(old.stdin);
            let _ = old.child.kill().await;
        }
        *daemon_guard = Some(AgyDaemon::spawn(&bin, &agy_model, allow_actions).await?);
    }

    let daemon = daemon_guard.as_mut().unwrap();
    let is_first_turn = daemon.turn_count == 0;

async fn run_oneshot_fallback(
    bin: &PathBuf,
    agy_model: &str,
    allow_actions: bool,
    turn_prompt: &str,
) -> Result<String, String> {
    let mut cmd = Command::new(bin);
    cmd.arg("-p")
        .arg(turn_prompt)
        .arg("--output-format")
        .arg("json")
        .arg("--add-dir")
        .arg(data_dir())
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if agy_model.is_empty() {
        cmd.arg("--effort").arg("low");
    } else {
        cmd.arg("--model").arg(agy_model);
    }
    if allow_actions {
        cmd.arg("--dangerously-skip-permissions");
    }
    #[cfg(windows)]
    {
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    let out = tokio::time::timeout(std::time::Duration::from_secs(75), cmd.output())
        .await
        .map_err(|_| "Antigravity fallback timed out".to_string())?
        .map_err(|e| format!("Failed running agy fallback: {e}"))?;
    let stdout = String::from_utf8_lossy(&out.stdout).trim().to_string();
    let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
    if !stdout.is_empty() {
        return Ok(stdout);
    }
    if !stderr.is_empty() {
        return Err(format!("Antigravity CLI error: {}", memory::truncate_chars(&stderr, 180)));
    }
    Err("Antigravity returned an empty reply — run `agy` once in PowerShell to verify login.".into())
}

    // On turn 0 include the compact Koko schema prompt once; subsequent warm turns stay ultra-lean!
    let mut turn_prompt = String::new();
    if is_first_turn {
        turn_prompt.push_str(KOKO_SYSTEM_PROMPT);
        turn_prompt.push_str(
            "\nOptional extras in your JSON: \"annotations\":[{\"kind\":\"arrow\"|\"circle\"|\"box\"|\"pin\",\"x\":0..1000,\"y\":0..1000,\"x2\":0..1000,\"y2\":0..1000,\"label\":\"short\"}] and \"actions\":[{\"name\":\"click_at\"|\"type_text\"|\"press_hotkey\"|\"scroll_screen\"|\"open_app_or_url\",\"args\":{...}}]. If `koko` MCP tools are available, you may call them directly; ALWAYS also return concise VisualDeck JSON.\n\n",
        );
    }
    if !active_title.is_empty() {
        turn_prompt.push_str(&format!("[Window: {active_title}] "));
    }
    if let Some(p) = &capture_path {
        turn_prompt.push_str(&format!("[Screen file: {}] ", p.to_string_lossy()));
    }
    turn_prompt.push_str(prompt);

    let (mut raw_reply, stderr_hint) = match daemon.send_turn(&turn_prompt, state).await {
        Ok(r) => (r, daemon.recent_stderr()),
        Err(e) => {
            if let Some(mut dead) = daemon_guard.take() {
                drop(dead.stdin);
                let _ = dead.child.kill().await;
            }
            // Retry once via one-shot `-p` before surfacing error
            match run_oneshot_fallback(&bin, &agy_model, allow_actions, &turn_prompt).await {
                Ok(fallback_text) => (fallback_text, String::new()),
                Err(_) => return Err(e),
            }
        }
    };
    drop(daemon_guard);

    let live_mcp_deck = state.active_deck.lock().ok().and_then(|g| {
        let d = g.as_ref()?;
        let id = d["id"].as_str().map(|s| s.to_string());
        if id != prev_deck_id { Some(d.clone()) } else { None }
    });

    // If stream-json returned empty AND MCP didn't push a deck, retry once with one-shot `agy -p`!
    if live_mcp_deck.is_none() && raw_reply.trim().is_empty() {
        raw_reply = match run_oneshot_fallback(&bin, &agy_model, allow_actions, &turn_prompt).await {
            Ok(txt) if !txt.trim().is_empty() => txt,
            Ok(_) => {
                if !stderr_hint.is_empty() {
                    return Err(format!("Antigravity returned empty: {}", memory::truncate_chars(&stderr_hint, 180)));
                }
                return Err("Antigravity returned an empty reply — run `agy` in PowerShell to confirm login & permissions.".into());
            }
            Err(e) => return Err(e),
        };
    }

    let deck = live_mcp_deck.unwrap_or_else(|| parse_agy_output_to_deck(&raw_reply, prompt));

    // Execute any optional spatial annotations or direct screen actions returned in the JSON deck!
    if let Some(annots) = deck.get("annotations").and_then(|a| a.as_array()) {
        if !annots.is_empty() {
            let payload = json!({ "items": annots, "ttl_sec": 12, "batch_id": crate::state::now_epoch_ms() });
            if let Ok(mut g) = state.annotations.lock() {
                *g = Some(payload.clone());
            }
            state.trigger_window_action("show_annotations", payload.clone());
            state.emit_event("koko://annotations", payload);
        }
    }
    if allow_actions {
        if let Some(actions) = deck.get("actions").and_then(|a| a.as_array()) {
            for act in actions.iter().take(4) {
                if let Some(name) = act["name"].as_str() {
                    let args = act.get("args").cloned().unwrap_or_else(|| json!({}));
                    let _ = system_ctl::execute_agent_tool(state, name, &args, true);
                }
            }
        }
    }

    if let Ok(mut cache) = state.cache.lock() {
        cache.insert(cache_key, deck.clone());
        cache.save();
    }
    memory::append_turn("user", prompt);
    if let Some(say) = deck["say"].as_str() {
        memory::append_turn("koko", say);
    }

    let model_label = if agy_model.is_empty() {
        "antigravity-warm".to_string()
    } else {
        format!("agy:{agy_model}")
    };

    Ok(AskResponse {
        deck,
        model_used: model_label,
        cached: false,
        input_tokens: 0,
        output_tokens: 0,
        cost_usd: 0.0,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_agy_output_extracts_embedded_visual_deck_json() {
        let raw = json!({
            "response": "{\"topic\":\"Clause 4.2\",\"say\":\"Cancel by Day 30.\",\"cards\":[{\"kind\":\"takeaway\",\"title\":\"Cutoff\",\"body\":\"30 days notice.\"}]}"
        })
        .to_string();
        let deck = parse_agy_output_to_deck(&raw, "fallback");
        assert_eq!(deck["topic"], "Clause 4.2");
        assert_eq!(deck["cards"].as_array().unwrap().len(), 1);
    }

    #[test]
    fn parse_agy_output_wraps_plain_text_into_clean_takeaway_card() {
        let raw = json!({ "response": "Done! Switched to VS Code and saved your file." }).to_string();
        let deck = parse_agy_output_to_deck(&raw, "Switch to VS Code");
        assert_eq!(deck["cards"][0]["kind"], "takeaway");
        assert_eq!(deck["cards"][0]["accent"], "Quota · $0 API");
    }

    #[test]
    fn merge_mcp_config_preserves_existing_servers_and_adds_koko() {
        let existing = r#"{ "mcpServers": { "github": { "command": "npx", "args": ["gh-mcp"] } } }"#;
        let out = merge_mcp_config_json(Some(existing), "C:\\koko\\koko-mcp.mjs", "http://127.0.0.1:47821").unwrap();
        let v: Value = serde_json::from_str(&out).unwrap();
        assert_eq!(v["mcpServers"]["github"]["command"], "npx");
        assert_eq!(v["mcpServers"]["koko"]["command"], "node");
        assert_eq!(v["mcpServers"]["koko"]["args"][0], "C:\\koko\\koko-mcp.mjs");
    }
}
