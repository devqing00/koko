//! Rolling diagnostics log written to `%LOCALAPPDATA%\koko\koko.log` (capped at 256 KB)
//! plus an in-memory ring buffer of the most recent 120 lines for Settings → Diagnostics.

use chrono::Local;
use std::collections::VecDeque;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};

const MAX_FILE_BYTES: u64 = 256 * 1024;
const MAX_RING_LINES: usize = 120;

static RING: OnceLock<Mutex<VecDeque<String>>> = OnceLock::new();
static FILE_LOCK: OnceLock<Mutex<()>> = OnceLock::new();

fn ring() -> &'static Mutex<VecDeque<String>> {
    RING.get_or_init(|| Mutex::new(VecDeque::with_capacity(MAX_RING_LINES)))
}

fn file_lock() -> &'static Mutex<()> {
    FILE_LOCK.get_or_init(|| Mutex::new(()))
}

pub fn log_path() -> PathBuf {
    crate::state::data_dir().join("koko.log")
}

pub fn init() {
    // Seed the ring buffer with the tail of any existing log file so users keep prior session context.
    let path = log_path();
    if let Ok(content) = fs::read_to_string(&path) {
        if let Ok(mut buf) = ring().lock() {
            let lines: Vec<&str> = content.lines().collect();
            let start = lines.len().saturating_sub(40);
            for line in &lines[start..] {
                if buf.len() >= MAX_RING_LINES {
                    buf.pop_front();
                }
                buf.push_back((*line).to_string());
            }
        }
    }
    info("app", format!("--- koko v{} starting ({}) ---", env!("CARGO_PKG_VERSION"), std::env::consts::OS));
}

fn write_line(level: &str, tag: &str, msg: &str) {
    let ts = Local::now().format("%H:%M:%S%.3f");
    let clean = msg.replace(['\r', '\n'], " ");
    let line = format!("{ts} [{level}] [{tag}] {clean}");

    if let Ok(mut buf) = ring().lock() {
        if buf.len() >= MAX_RING_LINES {
            buf.pop_front();
        }
        buf.push_back(line.clone());
    }

    if let Ok(_guard) = file_lock().lock() {
        let path = log_path();
        if let Ok(meta) = fs::metadata(&path) {
            if meta.len() > MAX_FILE_BYTES {
                // Keep the second half of the log file when rotating so recent history stays intact.
                if let Ok(existing) = fs::read_to_string(&path) {
                    let keep_from = existing.len() / 2;
                    let trimmed = existing
                        .get(keep_from..)
                        .and_then(|s| s.find('\n').map(|i| &s[i + 1..]))
                        .unwrap_or("");
                    let _ = fs::write(&path, trimmed);
                }
            }
        }
        if let Ok(mut f) = OpenOptions::new().create(true).append(true).open(&path) {
            let _ = writeln!(f, "{line}");
        }
    }
}

pub fn info(tag: &str, msg: impl AsRef<str>) {
    write_line("INFO", tag, msg.as_ref());
}

pub fn warn(tag: &str, msg: impl AsRef<str>) {
    write_line("WARN", tag, msg.as_ref());
}

pub fn err(tag: &str, msg: impl AsRef<str>) {
    write_line("ERR", tag, msg.as_ref());
}

pub fn recent_lines(limit: usize) -> Vec<String> {
    let cap = limit.min(MAX_RING_LINES);
    ring()
        .lock()
        .map(|buf| {
            let start = buf.len().saturating_sub(cap);
            buf.iter().skip(start).cloned().collect()
        })
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn logger_records_and_truncates_newlines() {
        info("test", "hello\nworld");
        let tail = recent_lines(5);
        assert!(tail.iter().any(|l| l.contains("[INFO] [test] hello world")));
    }
}
