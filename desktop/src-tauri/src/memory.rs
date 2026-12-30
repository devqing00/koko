//! 100% Local Brain & Episodic Memory (`%LOCALAPPDATA%\koko\brain.json` + `memory.jsonl`).
//! Learns user preferences, app launch paths, working UI controls, CLI lessons, and recalls
//! relevant history purely on-device with zero cloud vector DB or extra API calls.

use crate::state::data_dir;
use chrono::{Duration, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};

const MAX_FACTS: usize = 120;
const MAX_PLAYBOOKS: usize = 60;
const MAX_CONTROLS_PER_APP: usize = 24;
const MAX_LESSONS_PER_APP: usize = 16;
const MAX_RECALL_LINES: usize = 500;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MemoryTurn {
    pub ts: String,
    pub role: String, // "user" | "koko" | "mcp"
    pub text: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct UserFact {
    pub id: String,
    pub category: String, // "preference" | "workflow" | "project" | "identity" | "note"
    pub fact: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct LearnedControl {
    pub role: String,
    pub name: String,
    pub nx: i32,
    pub ny: i32,
    pub hits: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct AppPlaybook {
    pub app_key: String,
    pub display_name: String,
    pub launch_target: Option<String>,
    pub known_controls: Vec<LearnedControl>,
    pub lessons: Vec<String>,
    pub updated_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct LocalBrain {
    #[serde(default)]
    pub user_facts: Vec<UserFact>,
    #[serde(default)]
    pub app_playbooks: HashMap<String, AppPlaybook>,
}

fn memory_path() -> PathBuf {
    data_dir().join("memory.jsonl")
}

fn brain_path() -> PathBuf {
    data_dir().join("brain.json")
}

fn brain_lock() -> &'static Mutex<LocalBrain> {
    static BRAIN: OnceLock<Mutex<LocalBrain>> = OnceLock::new();
    BRAIN.get_or_init(|| Mutex::new(load_brain_from_disk()))
}

fn load_brain_from_disk() -> LocalBrain {
    fs::read_to_string(brain_path())
        .ok()
        .and_then(|s| serde_json::from_str::<LocalBrain>(&s).ok())
        .unwrap_or_default()
}

fn save_brain_to_disk(brain: &LocalBrain) -> Result<(), String> {
    let json = serde_json::to_string_pretty(brain).map_err(|e| e.to_string())?;
    fs::write(brain_path(), json).map_err(|e| e.to_string())
}

/// Normalizes an active window title like `"server.ts - koko - Visual Studio Code"` -> `"visual studio code"`.
pub fn normalize_app_key(title: &str) -> String {
    let trimmed = title.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let tail = trimmed
        .rsplit(" - ")
        .next()
        .unwrap_or(trimmed)
        .rsplit(" — ")
        .next()
        .unwrap_or(trimmed)
        .trim();
    let lower = tail.to_ascii_lowercase();
    if lower.contains("visual studio code") || lower == "vscode" || lower == "vs code" || lower == "code" {
        "visual studio code".into()
    } else if lower.contains("google chrome") || lower == "chrome" {
        "google chrome".into()
    } else if lower.contains("microsoft edge") || lower == "edge" {
        "microsoft edge".into()
    } else if lower.contains("file explorer") || lower == "explorer" {
        "file explorer".into()
    } else if lower.contains("powershell") {
        "powershell".into()
    } else if lower.contains("windows terminal") || lower == "terminal" {
        "terminal".into()
    } else {
        truncate_chars(&lower, 40)
    }
}

fn query_tokens(s: &str) -> Vec<String> {
    const STOP: &[&str] = &[
        "the", "and", "for", "that", "this", "with", "from", "what", "when", "where", "how",
        "can", "you", "your", "please", "just", "have", "about", "into", "koko", "hey",
    ];
    s.to_ascii_lowercase()
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|t| t.len() >= 2 && !STOP.contains(t))
        .map(|t| t.to_string())
        .collect()
}

fn score_text(haystack: &str, tokens: &[String], raw_query_l: &str) -> i32 {
    let h = haystack.to_ascii_lowercase();
    let mut score = 0i32;
    if !raw_query_l.is_empty() && h.contains(raw_query_l) {
        score += 40;
    }
    for t in tokens {
        if h.contains(t.as_str()) {
            score += 10;
        }
    }
    score
}

impl LocalBrain {
    fn touch_playbook(&mut self, app_title: &str) -> Option<&mut AppPlaybook> {
        let key = normalize_app_key(app_title);
        if key.is_empty() {
            return None;
        }
        if !self.app_playbooks.contains_key(&key) && self.app_playbooks.len() >= MAX_PLAYBOOKS {
            if let Some(oldest) = self
                .app_playbooks
                .iter()
                .min_by(|a, b| a.1.updated_at.cmp(&b.1.updated_at))
                .map(|(k, _)| k.clone())
            {
                self.app_playbooks.remove(&oldest);
            }
        }
        let now = Utc::now().to_rfc3339();
        let entry = self
            .app_playbooks
            .entry(key.clone())
            .or_insert_with(|| AppPlaybook {
                app_key: key.clone(),
                display_name: app_title
                    .rsplit(" - ")
                    .next()
                    .unwrap_or(app_title)
                    .trim()
                    .to_string(),
                updated_at: now.clone(),
                ..Default::default()
            });
        entry.updated_at = now;
        Some(entry)
    }

    pub fn add_fact(&mut self, fact: &str, category: &str) -> UserFact {
        let clean = truncate_chars(fact.trim(), 220);
        let cat = match category.trim().to_ascii_lowercase().as_str() {
            "preference" | "workflow" | "project" | "identity" => {
                category.trim().to_ascii_lowercase()
            }
            _ => "note".to_string(),
        };
        let now = Utc::now().to_rfc3339();
        if let Some(existing) = self
            .user_facts
            .iter_mut()
            .find(|f| f.fact.eq_ignore_ascii_case(&clean))
        {
            existing.category = cat;
            existing.updated_at = now;
            return existing.clone();
        }
        let item = UserFact {
            id: uuid::Uuid::new_v4().to_string(),
            category: cat,
            fact: clean,
            updated_at: now,
        };
        self.user_facts.push(item.clone());
        if self.user_facts.len() > MAX_FACTS {
            let drain = self.user_facts.len() - MAX_FACTS;
            self.user_facts.drain(0..drain);
        }
        item
    }

    pub fn remove_fact(&mut self, id: &str) -> bool {
        let before = self.user_facts.len();
        self.user_facts.retain(|f| f.id != id);
        self.user_facts.len() < before
    }

    /// Lightweight zero-API local learner extracting durable user preferences/facts from speech.
    pub fn observe_utterance(&mut self, text: &str) -> Option<UserFact> {
        let trimmed = text.trim();
        if trimmed.len() < 12 || trimmed.len() > 260 {
            return None;
        }
        let lower = trimmed.to_ascii_lowercase();
        let triggers: &[(&str, &str)] = &[
            ("remember that ", "note"),
            ("don't forget that ", "note"),
            ("note that ", "note"),
            ("i prefer ", "preference"),
            ("i always use ", "workflow"),
            ("i usually use ", "workflow"),
            ("i like to use ", "preference"),
            ("my favorite ", "preference"),
            ("my project is ", "project"),
            ("my repo is ", "project"),
            ("my folder is ", "project"),
            ("my name is ", "identity"),
            ("call me ", "identity"),
        ];
        for &(pat, cat) in triggers {
            if let Some(pos) = lower.find(pat) {
                let tail = trimmed[pos + pat.len()..].trim().trim_end_matches('.');
                if tail.len() >= 4 {
                    let stored = if pat.starts_with("remember") || pat.starts_with("don't") || pat.starts_with("note") {
                        tail.to_string()
                    } else {
                        trimmed[pos..].trim().trim_end_matches('.').to_string()
                    };
                    return Some(self.add_fact(&stored, cat));
                }
            }
        }
        None
    }

    pub fn record_launch(&mut self, alias: &str, resolved_target: &str) {
        let clean_alias = alias.trim().to_ascii_lowercase();
        let clean_target = resolved_target.trim();
        if clean_alias.is_empty() || clean_target.is_empty() {
            return;
        }
        let key = normalize_app_key(&clean_alias);
        if let Some(pb) = self.touch_playbook(&key) {
            pb.launch_target = Some(clean_target.to_string());
        }
    }

    pub fn lookup_launch(&self, alias: &str) -> Option<String> {
        let key = normalize_app_key(alias);
        self.app_playbooks
            .get(&key)
            .and_then(|pb| pb.launch_target.clone())
    }

    pub fn record_ui_control(&mut self, app_title: &str, role: &str, name: &str, nx: i32, ny: i32) {
        let clean_name = truncate_chars(name.trim(), 64);
        if clean_name.is_empty() {
            return;
        }
        let Some(pb) = self.touch_playbook(app_title) else {
            return;
        };
        if let Some(existing) = pb
            .known_controls
            .iter_mut()
            .find(|c| c.role == role && c.name.eq_ignore_ascii_case(&clean_name))
        {
            existing.nx = nx;
            existing.ny = ny;
            existing.hits = existing.hits.saturating_add(1);
        } else {
            pb.known_controls.push(LearnedControl {
                role: role.to_string(),
                name: clean_name,
                nx,
                ny,
                hits: 1,
            });
            pb.known_controls.sort_by(|a, b| b.hits.cmp(&a.hits));
            pb.known_controls.truncate(MAX_CONTROLS_PER_APP);
        }
    }

    pub fn record_lesson(&mut self, app_title: &str, lesson: &str) {
        let clean = truncate_chars(lesson.trim(), 160);
        if clean.is_empty() {
            return;
        }
        let Some(pb) = self.touch_playbook(app_title) else {
            return;
        };
        if !pb.lessons.iter().any(|l| l.eq_ignore_ascii_case(&clean)) {
            pb.lessons.push(clean);
            if pb.lessons.len() > MAX_LESSONS_PER_APP {
                let drain = pb.lessons.len() - MAX_LESSONS_PER_APP;
                pb.lessons.drain(0..drain);
            }
        }
    }

    pub fn build_context(&self, active_window: &str, query: &str, turns: &[MemoryTurn]) -> String {
        let mut sections: Vec<String> = Vec::new();
        let q_l = query.trim().to_ascii_lowercase();
        let tokens = query_tokens(query);

        if !self.user_facts.is_empty() {
            let mut scored: Vec<(i32, &UserFact)> = self
                .user_facts
                .iter()
                .map(|f| (score_text(&f.fact, &tokens, &q_l), f))
                .collect();
            // Sort by relevance first, falling back to most recent facts
            scored.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| b.1.updated_at.cmp(&a.1.updated_at)));
            let facts: Vec<String> = scored
                .into_iter()
                .take(5)
                .map(|(_, f)| format!("- [{}] {}", f.category, truncate_chars(&f.fact, 90)))
                .collect();
            if !facts.is_empty() {
                sections.push(format!("Known user facts:\n{}", facts.join("\n")));
            }
        }

        let app_key = normalize_app_key(active_window);
        if let Some(pb) = self.app_playbooks.get(&app_key) {
            let mut parts = Vec::new();
            if !pb.known_controls.is_empty() {
                let ctrls: Vec<String> = pb
                    .known_controls
                    .iter()
                    .take(5)
                    .map(|c| format!("{} '{}' @({},{})", c.role, c.name, c.nx, c.ny))
                    .collect();
                parts.push(format!("controls: {}", ctrls.join(", ")));
            }
            if !pb.lessons.is_empty() {
                let ls: Vec<String> = pb.lessons.iter().rev().take(2).cloned().collect();
                parts.push(format!("tips: {}", ls.join(" | ")));
            }
            if !parts.is_empty() {
                sections.push(format!("Learned for {}:\n- {}", pb.display_name, parts.join("\n- ")));
            }
        }

        if !tokens.is_empty() && !turns.is_empty() {
            let mut matches: Vec<(i32, &MemoryTurn)> = turns
                .iter()
                .rev()
                .take(MAX_RECALL_LINES)
                .filter_map(|t| {
                    let s = score_text(&t.text, &tokens, &q_l);
                    if s >= 10 {
                        Some((s, t))
                    } else {
                        None
                    }
                })
                .collect();
            matches.sort_by(|a, b| b.0.cmp(&a.0));
            let past: Vec<String> = matches
                .into_iter()
                .take(3)
                .map(|(_, t)| format!("- {}: {}", t.role, truncate_chars(&t.text, 90)))
                .collect();
            if !past.is_empty() {
                sections.push(format!("Relevant memory:\n{}", past.join("\n")));
            }
        }

        truncate_chars(&sections.join("\n"), 750)
    }

    pub fn recall(&self, query: &str, turns: &[MemoryTurn], limit: usize) -> Value {
        let cap = limit.clamp(1, 20);
        let q_l = query.trim().to_ascii_lowercase();
        let tokens = query_tokens(query);

        let mut facts: Vec<(i32, &UserFact)> = self
            .user_facts
            .iter()
            .filter_map(|f| {
                let s = if tokens.is_empty() { 1 } else { score_text(&f.fact, &tokens, &q_l) };
                if s > 0 { Some((s, f)) } else { None }
            })
            .collect();
        facts.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| b.1.updated_at.cmp(&a.1.updated_at)));

        let mut playbooks: Vec<(i32, &AppPlaybook)> = self
            .app_playbooks
            .values()
            .filter_map(|pb| {
                let blob = format!(
                    "{} {} {} {}",
                    pb.app_key,
                    pb.display_name,
                    pb.launch_target.as_deref().unwrap_or(""),
                    pb.lessons.join(" ")
                );
                let s = if tokens.is_empty() { 1 } else { score_text(&blob, &tokens, &q_l) };
                if s > 0 { Some((s, pb)) } else { None }
            })
            .collect();
        playbooks.sort_by(|a, b| b.0.cmp(&a.0));

        let mut history: Vec<(i32, &MemoryTurn)> = turns
            .iter()
            .rev()
            .take(MAX_RECALL_LINES)
            .filter_map(|t| {
                let s = if tokens.is_empty() { 1 } else { score_text(&t.text, &tokens, &q_l) };
                if s > 0 { Some((s, t)) } else { None }
            })
            .collect();
        history.sort_by(|a, b| b.0.cmp(&a.0));

        json!({
            "facts": facts.into_iter().take(cap).map(|(_, f)| f).collect::<Vec<_>>(),
            "playbooks": playbooks.into_iter().take(cap.min(6)).map(|(_, p)| p).collect::<Vec<_>>(),
            "turns": history.into_iter().take(cap).map(|(_, t)| t).collect::<Vec<_>>(),
        })
    }
}

pub fn append_turn(role: &str, text: &str) {
    let clean = truncate_chars(text.trim(), 260);
    if clean.is_empty() {
        return;
    }
    if role == "user" {
        observe_user_utterance(&clean);
    }
    let turn = MemoryTurn {
        ts: Utc::now().to_rfc3339(),
        role: role.to_string(),
        text: clean,
    };
    if let Ok(line) = serde_json::to_string(&turn) {
        if let Ok(mut f) = OpenOptions::new().create(true).append(true).open(memory_path()) {
            let _ = writeln!(f, "{line}");
        }
    }
}

pub fn load_recent(hours: i64) -> Vec<MemoryTurn> {
    let cutoff = Utc::now() - Duration::hours(hours);
    let raw = fs::read_to_string(memory_path()).unwrap_or_default();
    let mut kept = Vec::new();
    let lines: Vec<&str> = raw.lines().collect();
    let start = lines.len().saturating_sub(MAX_RECALL_LINES);
    for line in &lines[start..] {
        if let Ok(t) = serde_json::from_str::<MemoryTurn>(line) {
            if let Ok(dt) = chrono::DateTime::parse_from_rfc3339(&t.ts) {
                if dt.with_timezone(&Utc) >= cutoff {
                    kept.push(t);
                }
            }
        }
    }
    kept
}

/// Strictly bounded conversation context (~<=200 tokens regardless of session length).
pub fn compact_context(max_turns: usize, max_chars_per_turn: usize) -> String {
    let turns = load_recent(24);
    let start = turns.len().saturating_sub(max_turns);
    turns[start..]
        .iter()
        .map(|t| format!("{}: {}", t.role, truncate_chars(&t.text, max_chars_per_turn)))
        .collect::<Vec<_>>()
        .join("\n")
}

pub fn clear_memory() -> Result<(), String> {
    let p = memory_path();
    if p.exists() {
        fs::remove_file(p).map_err(|e| e.to_string())?;
    }
    Ok(())
}

pub fn get_brain_snapshot() -> LocalBrain {
    brain_lock().lock().map(|b| b.clone()).unwrap_or_default()
}

pub fn remember_fact(fact: &str, category: &str) -> Result<UserFact, String> {
    let mut b = brain_lock().lock().map_err(|_| "brain lock poisoned")?;
    let item = b.add_fact(fact, category);
    save_brain_to_disk(&b)?;
    Ok(item)
}

pub fn delete_fact(id: &str) -> Result<bool, String> {
    let mut b = brain_lock().lock().map_err(|_| "brain lock poisoned")?;
    let removed = b.remove_fact(id);
    if removed {
        save_brain_to_disk(&b)?;
    }
    Ok(removed)
}

pub fn clear_brain() -> Result<(), String> {
    let mut b = brain_lock().lock().map_err(|_| "brain lock poisoned")?;
    *b = LocalBrain::default();
    let p = brain_path();
    if p.exists() {
        fs::remove_file(p).map_err(|e| e.to_string())?;
    }
    Ok(())
}

pub fn observe_user_utterance(text: &str) {
    if let Ok(mut b) = brain_lock().lock() {
        if b.observe_utterance(text).is_some() {
            let _ = save_brain_to_disk(&b);
        }
    }
}

pub fn record_app_launch(alias: &str, resolved_target: &str) {
    if let Ok(mut b) = brain_lock().lock() {
        b.record_launch(alias, resolved_target);
        let _ = save_brain_to_disk(&b);
    }
}

pub fn lookup_learned_app(alias: &str) -> Option<String> {
    brain_lock().lock().ok()?.lookup_launch(alias)
}

pub fn record_ui_success(app_title: &str, role: &str, name: &str, nx: i32, ny: i32) {
    if let Ok(mut b) = brain_lock().lock() {
        b.record_ui_control(app_title, role, name, nx, ny);
        let _ = save_brain_to_disk(&b);
    }
}

pub fn record_action_lesson(app_title: &str, lesson: &str) {
    if let Ok(mut b) = brain_lock().lock() {
        b.record_lesson(app_title, lesson);
        let _ = save_brain_to_disk(&b);
    }
}

pub fn record_cli_outcome(command: &str, ok: bool, summary: &str) {
    let short_cmd = truncate_chars(command.trim(), 56);
    let short_sum = truncate_chars(summary.trim(), 70);
    let lesson = if ok {
        format!("CLI ok: `{short_cmd}`")
    } else {
        format!("CLI failed: `{short_cmd}` ({short_sum})")
    };
    record_action_lesson("powershell", &lesson);
}

pub fn recall_query(query: &str, limit: usize) -> Value {
    let turns = load_recent(24 * 30);
    brain_lock()
        .lock()
        .map(|b| b.recall(query, &turns, limit))
        .unwrap_or_else(|_| json!({ "facts": [], "playbooks": [], "turns": [] }))
}

pub fn relevant_brain_context(active_window: &str, query: &str) -> String {
    let turns = if query.trim().is_empty() {
        Vec::new()
    } else {
        load_recent(24 * 30)
    };
    brain_lock()
        .lock()
        .map(|b| b.build_context(active_window, query, &turns))
        .unwrap_or_default()
}

pub fn truncate_chars(s: &str, max_chars: usize) -> String {
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i >= max_chars {
            out.push('…');
            break;
        }
        out.push(c);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn truncate_chars_preserves_unicode_safely() {
        let s = "σ = M·y / I — stress in MPa";
        assert_eq!(truncate_chars(s, 7), "σ = M·y…");
    }

    #[test]
    fn local_brain_dedups_observes_learns_and_recalls() {
        let mut brain = LocalBrain::default();
        let f1 = brain.add_fact("I prefer concise bullet points", "preference");
        let f2 = brain.add_fact("i prefer concise bullet points", "workflow");
        assert_eq!(f1.id, f2.id);
        assert_eq!(brain.user_facts.len(), 1);
        assert_eq!(brain.user_facts[0].category, "workflow");

        let obs = brain
            .observe_utterance("Hey koko remember that my main repo is in C:\\dev\\koko.")
            .unwrap();
        assert!(obs.fact.contains("my main repo"));
        assert_eq!(brain.user_facts.len(), 2);

        brain.record_launch("VS Code", "C:\\Program Files\\Microsoft VS Code\\Code.exe");
        assert_eq!(
            brain.lookup_launch("visual studio code").as_deref(),
            Some("C:\\Program Files\\Microsoft VS Code\\Code.exe")
        );

        brain.record_ui_control("server.ts - Visual Studio Code", "button", "Run", 740, 120);
        brain.record_ui_control("server.ts - Visual Studio Code", "button", "Run", 742, 120);
        brain.record_lesson("Visual Studio Code", "Use Ctrl+Shift+P for command palette");

        let turns = vec![MemoryTurn {
            ts: Utc::now().to_rfc3339(),
            role: "user".into(),
            text: "How do I run my koko repo tests?".into(),
        }];
        let ctx = brain.build_context("index.ts - Visual Studio Code", "koko repo", &turns);
        assert!(ctx.contains("concise bullet points"));
        assert!(ctx.contains("Run"));
        assert!(ctx.contains("Ctrl+Shift+P"));
        assert!(ctx.len() <= 755);

        let rec = brain.recall("repo", &turns, 5);
        assert!(!rec["facts"].as_array().unwrap().is_empty());
        assert!(!rec["turns"].as_array().unwrap().is_empty());
    }
}
