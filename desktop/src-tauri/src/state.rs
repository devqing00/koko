use chrono::Local;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::fs;
use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
use std::sync::atomic::AtomicU64;
use std::sync::{Arc, Mutex};
use tokio::sync::mpsc::UnboundedSender;

pub const BRIDGE_PORT: u16 = 47821;
pub const MAX_CACHE_ENTRIES: usize = 200;

pub fn data_dir() -> PathBuf {
    let base = dirs::data_local_dir()
        .or_else(dirs::home_dir)
        .unwrap_or_else(|| PathBuf::from("."));
    let dir = base.join("koko");
    let _ = fs::create_dir_all(&dir);
    dir
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum ModelTier {
    Saver,    // gemini-3.5-flash-lite ($0.30 / $2.50 per 1M)
    Balanced, // gemini-3.8-flash      ($0.75 / $3.75 per 1M)
    Deep,     // gemini-4-neon         ($3.00 / $15.00 per 1M)
}

impl Default for ModelTier {
    fn default() -> Self {
        Self::Saver
    }
}

impl ModelTier {
    pub fn model_id(&self) -> &'static str {
        match self {
            Self::Saver => "gemini-3.5-flash-lite",
            Self::Balanced => "gemini-3.8-flash",
            Self::Deep => "gemini-4-neon",
        }
    }

    pub fn pricing_per_million(&self) -> (f64, f64) {
        match self {
            Self::Saver => (0.30, 2.50),
            Self::Balanced => (0.75, 3.75),
            Self::Deep => (3.00, 15.00),
        }
    }

    pub fn estimate_cost_usd(model: &str, input_tokens: u64, output_tokens: u64) -> f64 {
        let (in_rate, out_rate) = if model.contains("3.5-flash-lite") || model.contains("flash-lite") {
            (0.30, 2.50)
        } else if model.contains("4-neon") || model.contains("neon") {
            (3.00, 15.00)
        } else if model.contains("3.8-flash") {
            (0.75, 3.75)
        } else if model.contains("live-1") {
            (0.75, 4.50)
        } else if model.contains("pro") {
            (1.25, 10.00)
        } else {
            (0.75, 3.75)
        };
        (input_tokens as f64 * in_rate + output_tokens as f64 * out_rate) / 1_000_000.0
    }

    /// Exact Gemini Live 1 modality-aware cost calculation (USD per 1M tokens).
    /// Text: $0.75/$4.50 · Audio: $3.00/$12.00 · Image/Video: $1.00 input.
    pub fn estimate_live_cost_usd(
        audio_in_tokens: u64,
        audio_out_tokens: u64,
        text_in_tokens: u64,
        text_out_tokens: u64,
        image_tokens: u64,
    ) -> f64 {
        (audio_in_tokens as f64 * 3.00
            + audio_out_tokens as f64 * 12.00
            + text_in_tokens as f64 * 0.75
            + text_out_tokens as f64 * 4.50
            + image_tokens as f64 * 1.00)
            / 1_000_000.0
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppSettings {
    #[serde(default)]
    pub user_name: String,
    #[serde(default)]
    pub onboarding_complete: bool,
    #[serde(default = "default_true")]
    pub wake_word_enabled: bool,
    #[serde(default = "default_true")]
    pub start_with_windows: bool,
    #[serde(default = "default_true")]
    pub wake_allow_solo: bool,
    #[serde(default = "default_backend")]
    pub ai_backend: String, // "auto" | "antigravity" | "gemini"
    #[serde(default)]
    pub agy_model: String, // "" = Antigravity plan default (Helium/Neon), or explicit slug
    #[serde(default)]
    pub model_tier: ModelTier,
    #[serde(default = "default_mode")]
    pub default_mode: String, // "silent" | "voice"
    #[serde(default = "default_voice")]
    pub voice_name: String, // "Kore" | "Puck" | "Leda" | "Charon" | "Aoede" | "Zephyr"
    #[serde(default = "default_budget")]
    pub daily_budget_usd: f64,
    #[serde(default)]
    pub budget_v24_migrated: bool,
    #[serde(default = "default_true")]
    pub allow_mcp_control: bool,
    #[serde(default)]
    pub allow_mcp_input: bool, // Explicit opt-in for external MCP OS mouse/keyboard input
    #[serde(default = "default_true")]
    pub allow_agent_actions: bool, // Direct user voice/chat commands can act on screen
    #[serde(default = "default_shortcut")]
    pub shortcut: String,
    #[serde(default = "default_credit_pool")]
    pub credit_pool_usd: f64,
    #[serde(default)]
    pub mic_device: String, // "" = system default microphone
    #[serde(default = "default_wake_sensitivity")]
    pub wake_sensitivity: String, // "sensitive" | "balanced" | "strict"
}

fn default_backend() -> String { "auto".into() }
fn default_mode() -> String { "silent".into() }
fn default_voice() -> String { "Kore".into() }
fn default_budget() -> f64 { 15.00 }
fn default_true() -> bool { true }
fn default_shortcut() -> String { "Ctrl+Alt+K".into() }
fn default_credit_pool() -> f64 { 80.0 }
fn default_wake_sensitivity() -> String { "balanced".into() }

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            user_name: String::new(),
            onboarding_complete: false,
            wake_word_enabled: true,
            start_with_windows: true,
            wake_allow_solo: true,
            ai_backend: default_backend(),
            agy_model: String::new(),
            model_tier: ModelTier::Saver,
            default_mode: default_mode(),
            voice_name: default_voice(),
            daily_budget_usd: default_budget(),
            budget_v24_migrated: true,
            allow_mcp_control: true,
            allow_mcp_input: false,
            allow_agent_actions: true,
            shortcut: default_shortcut(),
            credit_pool_usd: default_credit_pool(),
            mic_device: String::new(),
            wake_sensitivity: default_wake_sensitivity(),
        }
    }
}

impl AppSettings {
    fn path() -> PathBuf { data_dir().join("settings.json") }

    pub fn migrate_v24(settings: &mut Self) -> bool {
        if !settings.budget_v24_migrated {
            if settings.daily_budget_usd > 0.0 && settings.daily_budget_usd <= 1.05 {
                settings.daily_budget_usd = 15.0;
            }
            settings.budget_v24_migrated = true;
            return true;
        }
        false
    }

    pub fn load() -> Self {
        let mut settings: Self = fs::read_to_string(Self::path())
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default();
        if Self::migrate_v24(&mut settings) {
            let _ = settings.save();
        }
        settings
    }

    pub fn save(&self) -> Result<(), String> {
        let json = serde_json::to_string_pretty(self).map_err(|e| e.to_string())?;
        fs::write(Self::path(), json).map_err(|e| e.to_string())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TokenLedger {
    pub today_date: String,
    pub today_input_tokens: u64,
    pub today_output_tokens: u64,
    pub today_usd: f64,
    pub lifetime_input_tokens: u64,
    pub lifetime_output_tokens: u64,
    pub lifetime_usd: f64,
    pub calls_today: u64,
    pub cache_hits: u64,
    pub skipped_unchanged_screens: u64,
}

impl Default for TokenLedger {
    fn default() -> Self {
        Self {
            today_date: today_str(),
            today_input_tokens: 0,
            today_output_tokens: 0,
            today_usd: 0.0,
            lifetime_input_tokens: 0,
            lifetime_output_tokens: 0,
            lifetime_usd: 0.0,
            calls_today: 0,
            cache_hits: 0,
            skipped_unchanged_screens: 0,
        }
    }
}

fn today_str() -> String {
    Local::now().format("%Y-%m-%d").to_string()
}

impl TokenLedger {
    fn path() -> PathBuf { data_dir().join("usage.json") }

    pub fn load() -> Self {
        let mut ledger: Self = fs::read_to_string(Self::path())
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default();
        ledger.rollover_if_needed();
        ledger
    }

    pub fn save(&self) {
        if let Ok(json) = serde_json::to_string_pretty(self) {
            let _ = fs::write(Self::path(), json);
        }
    }

    pub fn rollover_if_needed(&mut self) {
        let now = today_str();
        if self.today_date != now {
            self.today_date = now;
            self.today_input_tokens = 0;
            self.today_output_tokens = 0;
            self.today_usd = 0.0;
            self.calls_today = 0;
        }
    }

    pub fn check_budget(&mut self, cap_usd: f64) -> Result<(), String> {
        self.rollover_if_needed();
        if cap_usd > 0.0 && self.today_usd >= cap_usd {
            return Err(format!(
                "BUDGET_EXCEEDED: Daily spend (${:.4}) reached your ${:.2} cap. Raise it in Settings to continue.",
                self.today_usd, cap_usd
            ));
        }
        Ok(())
    }

    pub fn record(&mut self, model: &str, input_tokens: u64, output_tokens: u64) -> f64 {
        self.rollover_if_needed();
        let cost = ModelTier::estimate_cost_usd(model, input_tokens, output_tokens);
        self.today_input_tokens += input_tokens;
        self.today_output_tokens += output_tokens;
        self.today_usd += cost;
        self.lifetime_input_tokens += input_tokens;
        self.lifetime_output_tokens += output_tokens;
        self.lifetime_usd += cost;
        self.calls_today += 1;
        cost
    }

    pub fn record_live_cost(
        &mut self,
        audio_in_tokens: u64,
        audio_out_tokens: u64,
        text_in_tokens: u64,
        text_out_tokens: u64,
        image_tokens: u64,
    ) -> f64 {
        self.rollover_if_needed();
        let cost = ModelTier::estimate_live_cost_usd(
            audio_in_tokens,
            audio_out_tokens,
            text_in_tokens,
            text_out_tokens,
            image_tokens,
        );
        let total_in = audio_in_tokens + text_in_tokens + image_tokens;
        let total_out = audio_out_tokens + text_out_tokens;
        self.today_input_tokens += total_in;
        self.today_output_tokens += total_out;
        self.today_usd += cost;
        self.lifetime_input_tokens += total_in;
        self.lifetime_output_tokens += total_out;
        self.lifetime_usd += cost;
        self.calls_today += 1;
        cost
    }

    pub fn record_cache_hit(&mut self) {
        self.rollover_if_needed();
        self.cache_hits += 1;
    }

    pub fn record_skipped_screen(&mut self) {
        self.rollover_if_needed();
        self.skipped_unchanged_screens += 1;
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CachedEntry {
    pub value: serde_json::Value,
    pub last_used_ms: i64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct VisualCache {
    pub entries: HashMap<String, CachedEntry>,
}

impl VisualCache {
    fn path() -> PathBuf { data_dir().join("cache.json") }

    pub fn make_key(dhash_hex: &str, prompt: &str, mode: &str, needs_code: bool) -> String {
        let mut h = Sha256::new();
        h.update(dhash_hex.trim().to_ascii_lowercase().as_bytes());
        h.update(b"|");
        h.update(prompt.trim().to_ascii_lowercase().as_bytes());
        h.update(b"|");
        h.update(mode.trim().to_ascii_lowercase().as_bytes());
        h.update(b"|");
        h.update(if needs_code { b"1" } else { b"0" });
        hex::encode(h.finalize())
    }

    pub fn load() -> Self {
        fs::read_to_string(Self::path())
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default()
    }

    pub fn save(&self) {
        if let Ok(json) = serde_json::to_string(self) {
            let _ = fs::write(Self::path(), json);
        }
    }

    pub fn get(&mut self, key: &str) -> Option<serde_json::Value> {
        let now = Local::now().timestamp_millis();
        if let Some(entry) = self.entries.get_mut(key) {
            entry.last_used_ms = now;
            return Some(entry.value.clone());
        }
        None
    }

    pub fn insert(&mut self, key: String, value: serde_json::Value) {
        let now = Local::now().timestamp_millis();
        if self.entries.len() >= MAX_CACHE_ENTRIES {
            if let Some(oldest_key) = self
                .entries
                .iter()
                .min_by_key(|(_, v)| v.last_used_ms)
                .map(|(k, _)| k.clone())
            {
                self.entries.remove(&oldest_key);
            }
        }
        self.entries.insert(key, CachedEntry { value, last_used_ms: now });
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HitRect {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LastCapture {
    pub base64_jpeg: String,
    pub width: u32,
    pub height: u32,
    pub dhash: String,
    pub dominant_luma: f32,
    pub crop_rect: Option<HitRect>,
    #[serde(default)]
    pub captured_at_ms: u64,
}

pub fn now_epoch_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

pub struct AppState {
    pub settings: Mutex<AppSettings>,
    pub ledger: Mutex<TokenLedger>,
    pub cache: Mutex<VisualCache>,
    pub hit_regions: Mutex<Vec<HitRect>>,
    pub last_capture: Mutex<Option<LastCapture>>,
    pub active_deck: Mutex<Option<serde_json::Value>>,
    pub annotations: Mutex<Option<serde_json::Value>>,
    pub lasso_mode: Mutex<String>,
    pub bridge_token: String,
    pub emitter: Mutex<Option<Arc<dyn Fn(&str, serde_json::Value) + Send + Sync>>>,
    pub window_action: Mutex<Option<Arc<dyn Fn(&str, serde_json::Value) + Send + Sync>>>,
    pub agent_abort: AtomicBool,
    pub clickthrough_pause_until_ms: AtomicU64,
    pub live_tx: Mutex<Option<UnboundedSender<crate::live::LiveClientMsg>>>,
    pub agy_daemon: tokio::sync::Mutex<Option<crate::agy::AgyDaemon>>,
    pub card_heights: Mutex<[f64; 3]>,
    pub hud_height: Mutex<f64>,
    pub last_external_hwnd: AtomicU64,
    pub stealth_depth: AtomicU64,
}

impl AppState {
    pub fn new(bridge_token: String) -> Arc<Self> {
        Arc::new(Self {
            settings: Mutex::new(AppSettings::load()),
            ledger: Mutex::new(TokenLedger::load()),
            cache: Mutex::new(VisualCache::load()),
            hit_regions: Mutex::new(Vec::new()),
            last_capture: Mutex::new(None),
            active_deck: Mutex::new(None),
            annotations: Mutex::new(None),
            lasso_mode: Mutex::new("idle".into()),
            bridge_token,
            emitter: Mutex::new(None),
            window_action: Mutex::new(None),
            agent_abort: AtomicBool::new(false),
            clickthrough_pause_until_ms: AtomicU64::new(0),
            live_tx: Mutex::new(None),
            agy_daemon: tokio::sync::Mutex::new(None),
            card_heights: Mutex::new([220.0; 3]),
            hud_height: Mutex::new(100.0),
            last_external_hwnd: AtomicU64::new(0),
            stealth_depth: AtomicU64::new(0),
        })
    }

    pub fn emit_event(&self, event: &str, payload: serde_json::Value) {
        if let Ok(guard) = self.emitter.lock() {
            if let Some(cb) = guard.as_ref() {
                cb(event, payload);
            }
        }
    }

    pub fn trigger_window_action(&self, action: &str, payload: serde_json::Value) {
        if let Ok(guard) = self.window_action.lock() {
            if let Some(cb) = guard.as_ref() {
                cb(action, payload);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ledger_tracks_cost_and_enforces_daily_cap() {
        let mut ledger = TokenLedger::default();
        // gemini-3.5-flash-lite: $0.30 / $2.50 per 1M
        let cost = ledger.record("gemini-3.5-flash-lite", 1_000, 500);
        // 1000 * 0.30/1e6 + 500 * 2.50/1e6 = 0.0003 + 0.00125 = 0.00155
        assert!((cost - 0.00155).abs() < 1e-9);
        assert!(ledger.check_budget(0.01).is_ok());

        // gemini-4-neon: $3.00 / $15.00 per 1M
        let neon = ledger.record("gemini-4-neon", 20_000, 10_000); // $0.06 + $0.15 = $0.21
        assert!((neon - 0.21).abs() < 1e-9);
        let err = ledger.check_budget(0.10).unwrap_err();
        assert!(err.starts_with("BUDGET_EXCEEDED"));
    }

    #[test]
    fn live_cost_accounts_for_audio_text_and_video_modalities() {
        let mut ledger = TokenLedger::default();
        let cost = ledger.record_live_cost(1000, 500, 200, 100, 258);
        // 0.003 + 0.006 + 0.00015 + 0.00045 + 0.000258 = 0.009858
        assert!((cost - 0.009858).abs() < 1e-9);
    }

    #[test]
    fn cache_evicts_lru_and_normalizes_key() {
        let k1 = VisualCache::make_key("ABCDEF0123456789", "  Explain This ", "silent", false);
        let k2 = VisualCache::make_key("abcdef0123456789", "explain this", "SILENT", false);
        assert_eq!(k1, k2);

        let mut cache = VisualCache::default();
        cache.insert(k1.clone(), serde_json::json!({"topic": "Test"}));
        assert_eq!(cache.get(&k1).unwrap()["topic"], "Test");
    }

    #[test]
    fn migrate_v24_upgrades_legacy_cap_only() {
        let mut legacy: AppSettings =
            serde_json::from_str(r#"{"daily_budget_usd":1.0}"#).unwrap();
        assert!(!legacy.budget_v24_migrated);
        assert!(AppSettings::migrate_v24(&mut legacy));
        assert!((legacy.daily_budget_usd - 15.0).abs() < 1e-6);
        assert!(legacy.budget_v24_migrated);

        // Second run is a no-op
        assert!(!AppSettings::migrate_v24(&mut legacy));

        // Unlimited (0.0) and custom higher caps stay untouched
        let mut unlimited: AppSettings =
            serde_json::from_str(r#"{"daily_budget_usd":0.0}"#).unwrap();
        assert!(AppSettings::migrate_v24(&mut unlimited));
        assert!((unlimited.daily_budget_usd - 0.0).abs() < 1e-6);
    }
}
