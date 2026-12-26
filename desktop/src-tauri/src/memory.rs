use crate::state::data_dir;
use chrono::{Duration, Utc};
use serde::{Deserialize, Serialize};
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::PathBuf;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MemoryTurn {
    pub ts: String,
    pub role: String, // "user" | "koko" | "mcp"
    pub text: String,
}

fn memory_path() -> PathBuf {
    data_dir().join("memory.jsonl")
}

pub fn append_turn(role: &str, text: &str) {
    let clean = truncate_chars(text.trim(), 260);
    if clean.is_empty() {
        return;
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
    for line in raw.lines() {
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
}
