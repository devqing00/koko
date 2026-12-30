//! Pure-Rust offline neural wake-word engine (`"Hey koko"` / `"Stop koko"`).
//!
//! Runs a 3.3M-parameter Zipformer2 + RNN-T keyword spotter (`tract-onnx`) fed directly by a
//! Win32 WASAPI microphone capture thread. Zero cloud traffic, zero WinRT/AppX capability traps,
//! zero WebView2 involvement, and works out of the box on Windows 10/11 (any locale!).

pub mod audio;
pub mod bpe;
pub mod fbank;
pub mod kws;
pub mod model;

pub use audio::{list_audio_inputs, AudioInputInfo};
pub use kws::{Detection, WakeKind, WakePhase};

use serde::Serialize;
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::{Arc, Mutex};
#[cfg(windows)]
use std::time::{Duration, Instant};

pub const START_PHRASES: &[&str] = &[
    "hey koko",
    "hey coco",
    "hey cocoa",
    "hi koko",
    "okay koko",
    "ok koko",
    "yo koko",
];

pub const SOLO_START_PHRASES: &[&str] = &[
    "koko",
    "coco",
    "cocoa",
];

pub const STOP_PHRASES: &[&str] = &[
    "stop koko",
    "stop coco",
    "bye koko",
    "sleep koko",
];

#[derive(Clone, Debug, Serialize)]
pub struct WakeStatus {
    /// off | loading | listening | error | unsupported
    pub state: String,
    pub detail: String,
    pub engine: String,
    pub mic_name: String,
    pub model_ready: bool,
    pub input_rms: f32,
    pub silent_warning: bool,
}

impl Default for WakeStatus {
    fn default() -> Self {
        Self {
            state: "off".into(),
            detail: String::new(),
            engine: "Zipformer KWS (offline)".into(),
            mic_name: String::new(),
            model_ready: model::find_installed_model().is_some(),
            input_rms: 0.0,
            silent_warning: false,
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct WakeConfig {
    pub mic_device: String,
    pub sensitivity: String,
    pub allow_solo: bool,
}

static STOP: Mutex<Option<Arc<AtomicBool>>> = Mutex::new(None);
static STATUS: Mutex<Option<WakeStatus>> = Mutex::new(None);
static PHASE: AtomicU8 = AtomicU8::new(0); // 0 = Standby, 1 = Active
static LEVEL_STREAM: AtomicBool = AtomicBool::new(false);
static ACTIVE_SIG: Mutex<Option<String>> = Mutex::new(None);

fn encode_phase(p: WakePhase) -> u8 {
    match p {
        WakePhase::Standby => 0,
        WakePhase::Active => 1,
    }
}

#[cfg(windows)]
fn decode_phase(v: u8) -> WakePhase {
    if v == 0 {
        WakePhase::Standby
    } else {
        WakePhase::Active
    }
}

pub fn status() -> WakeStatus {
    STATUS
        .lock()
        .ok()
        .and_then(|g| g.clone())
        .unwrap_or_default()
}

pub fn set_phase(phase: WakePhase) {
    PHASE.store(encode_phase(phase), Ordering::SeqCst);
}

pub fn set_level_streaming(enabled: bool) {
    LEVEL_STREAM.store(enabled, Ordering::SeqCst);
}

pub fn config_sig(cfg: &WakeConfig) -> String {
    format!(
        "{}|{}|{}",
        cfg.mic_device.trim(),
        cfg.sensitivity.trim().to_ascii_lowercase(),
        if cfg.allow_solo { "solo1" } else { "solo0" }
    )
}

pub fn is_running_with(cfg: &WakeConfig) -> bool {
    let stop_active = STOP
        .lock()
        .ok()
        .and_then(|g| g.as_ref().map(|f| !f.load(Ordering::SeqCst)))
        .unwrap_or(false);
    if !stop_active {
        return false;
    }
    ACTIVE_SIG
        .lock()
        .ok()
        .and_then(|g| g.as_deref().map(|s| s == config_sig(cfg)))
        .unwrap_or(false)
}

fn set_status(
    state: &str,
    detail: impl Into<String>,
    mic_name: &str,
    model_ready: bool,
    notify: &(dyn Fn(&WakeStatus) + Send + Sync),
) {
    set_status_full(state, detail, mic_name, model_ready, 0.0, false, notify);
}

fn set_status_full(
    state: &str,
    detail: impl Into<String>,
    mic_name: &str,
    model_ready: bool,
    input_rms: f32,
    silent_warning: bool,
    notify: &(dyn Fn(&WakeStatus) + Send + Sync),
) {
    let d = detail.into();
    let s = WakeStatus {
        state: state.into(),
        detail: d.clone(),
        engine: "Zipformer KWS (offline)".into(),
        mic_name: mic_name.into(),
        model_ready,
        input_rms,
        silent_warning,
    };
    crate::log::info(
        "wake",
        format!("state={state} mic='{mic_name}' model={model_ready} silent={silent_warning} {d}"),
    );
    if let Ok(mut g) = STATUS.lock() {
        *g = Some(s.clone());
    }
    notify(&s);
}

pub fn stop() {
    if let Ok(mut g) = STOP.lock() {
        if let Some(flag) = g.take() {
            flag.store(true, Ordering::SeqCst);
        }
    }
    if let Ok(mut sig) = ACTIVE_SIG.lock() {
        *sig = None;
    }
}

pub fn shutdown(on_status: &(dyn Fn(&WakeStatus) + Send + Sync)) {
    stop();
    set_status("off", "Paused", "", model::find_installed_model().is_some(), on_status);
}

pub fn start(
    cfg: WakeConfig,
    on_detected: Arc<dyn Fn(Detection) + Send + Sync>,
    on_status: Arc<dyn Fn(&WakeStatus) + Send + Sync>,
    on_level: Arc<dyn Fn(f32) + Send + Sync>,
) {
    stop();
    let flag = Arc::new(AtomicBool::new(false));
    if let Ok(mut g) = STOP.lock() {
        *g = Some(flag.clone());
    }
    if let Ok(mut sig) = ACTIVE_SIG.lock() {
        *sig = Some(config_sig(&cfg));
    }

    let model_already = model::find_installed_model().is_some();
    set_status("loading", "Loading offline wake model…", "", model_already, &*on_status);

    #[cfg(not(windows))]
    {
        // Keep model status truthful on non-Windows while avoiding fake mic capture errors.
        let _ = (cfg, on_detected, on_level);
        std::thread::Builder::new()
            .name("koko-wake".into())
            .spawn(move || {
                if !flag.load(Ordering::SeqCst) {
                    set_status(
                        "unsupported",
                        "Always-on wake word runs on Windows WASAPI.",
                        "",
                        model_already,
                        &*on_status,
                    );
                }
            })
            .ok();
        return;
    }

    #[cfg(windows)]
    {
        std::thread::Builder::new()
            .name("koko-wake".into())
            .spawn(move || {
                let files = match model::ensure_model(|msg| {
                    set_status("loading", msg, "", false, &*on_status);
                }) {
                    Ok(f) => f,
                    Err(e) => {
                        crate::log::err("wake", format!("model unavailable: {e:#}"));
                        set_status(
                            "error",
                            format!("Wake model unavailable: {e}"),
                            "",
                            false,
                            &*on_status,
                        );
                        return;
                    }
                };
                if flag.load(Ordering::SeqCst) {
                    return;
                }

                let threshold = kws::threshold_for_sensitivity(&cfg.sensitivity);
                let solo_threshold = (threshold + 0.08).max(0.24);
                let mut start_entries: Vec<(String, f32)> = START_PHRASES
                    .iter()
                    .map(|s| ((*s).to_string(), threshold))
                    .collect();
                if cfg.allow_solo {
                    start_entries.extend(
                        SOLO_START_PHRASES
                            .iter()
                            .map(|s| ((*s).to_string(), solo_threshold)),
                    );
                }
                let stop_threshold = (threshold + 0.16).max(0.32);
                let stop_entries: Vec<(String, f32)> = STOP_PHRASES
                    .iter()
                    .map(|s| ((*s).to_string(), stop_threshold))
                    .collect();

                let mut spotter = match kws::KeywordSpotter::load_weighted(
                    &files,
                    &start_entries,
                    &stop_entries,
                ) {
                    Ok(s) => s,
                    Err(e) => {
                        crate::log::err("wake", format!("KWS load failed: {e:#}"));
                        set_status(
                            "error",
                            format!("Could not initialize wake engine: {e}"),
                            "",
                            true,
                            &*on_status,
                        );
                        return;
                    }
                };

                let prompt_hint = if cfg.allow_solo {
                    "Say “Hey koko” or “koko” anytime"
                } else {
                    "Say “Hey koko” anytime"
                };
                let mut last_fire = Instant::now() - Duration::from_secs(10);
                let mut current_mic = String::new();
                let mut rms_sq = 0.0f64;
                let mut rms_n = 0usize;
                let mut backoff_sec = 1u64;

                while !flag.load(Ordering::SeqCst) {
                    let on_status_ref = on_status.clone();
                    let mic_seen = Mutex::new(String::new());
                    let session_start = Instant::now();
                    let mut peak_rms = 0.0f32;
                    let mut warned_silent = false;
                    let mut last_diag = Instant::now();

                    let res = audio::run_capture_session(
                        &cfg.mic_device,
                        &flag,
                        &|mic_name| {
                            if let Ok(mut g) = mic_seen.lock() {
                                *g = mic_name.to_string();
                            }
                            set_status(
                                "listening",
                                prompt_hint,
                                mic_name,
                                true,
                                &*on_status_ref,
                            );
                        },
                        &mut |samples| {
                            let mut chunk_sq = 0.0f64;
                            for &s in samples {
                                chunk_sq += f64::from(s * s);
                            }
                            let chunk_rms = (chunk_sq / samples.len().max(1) as f64).sqrt() as f32;
                            if chunk_rms > peak_rms {
                                peak_rms = chunk_rms;
                            }

                            if !warned_silent
                                && session_start.elapsed() >= Duration::from_secs(4)
                                && peak_rms < 0.00015
                            {
                                warned_silent = true;
                                let mic_label = mic_seen
                                    .lock()
                                    .map(|g| g.clone())
                                    .unwrap_or_default();
                                crate::log::warn(
                                    "wake",
                                    format!("mic '{mic_label}' stayed near-silent (peak_rms={peak_rms:.6}) for 4s"),
                                );
                                set_status_full(
                                    "listening",
                                    "Mic appears muted or silent — check Input Microphone in Settings",
                                    &mic_label,
                                    true,
                                    peak_rms,
                                    true,
                                    &*on_status_ref,
                                );
                            } else if warned_silent && chunk_rms > 0.001 {
                                warned_silent = false;
                                let mic_label = mic_seen
                                    .lock()
                                    .map(|g| g.clone())
                                    .unwrap_or_default();
                                set_status_full(
                                    "listening",
                                    prompt_hint,
                                    &mic_label,
                                    true,
                                    chunk_rms,
                                    false,
                                    &*on_status_ref,
                                );
                            }

                            if last_diag.elapsed() >= Duration::from_secs(15) {
                                last_diag = Instant::now();
                                if let Ok(mut g) = STATUS.lock() {
                                    if let Some(st) = g.as_mut() {
                                        st.input_rms = chunk_rms;
                                    }
                                }
                                crate::log::info(
                                    "wake",
                                    format!(
                                        "mic health: raw_rms={chunk_rms:.5} peak_rms={peak_rms:.5} agc_gain={:.2}x",
                                        spotter.current_gain()
                                    ),
                                );
                            }

                            if LEVEL_STREAM.load(Ordering::Relaxed) {
                                rms_sq += chunk_sq;
                                rms_n += samples.len();
                                if rms_n >= 800 {
                                    let rms = (rms_sq / rms_n as f64).sqrt() as f32;
                                    rms_sq = 0.0;
                                    rms_n = 0;
                                    on_level((rms * 9.0).min(1.0));
                                }
                            } else {
                                rms_sq = 0.0;
                                rms_n = 0;
                            }

                            spotter.set_phase(decode_phase(PHASE.load(Ordering::Relaxed)));
                            match spotter.accept_samples(samples) {
                                Ok(Some(det)) => {
                                    if last_fire.elapsed() >= Duration::from_millis(1500) {
                                        last_fire = Instant::now();
                                        crate::log::info(
                                            "wake",
                                            format!(
                                                "TRIGGERED kind={:?} phrase='{}' score={:.3} (gain={:.2}x)",
                                                det.kind,
                                                det.phrase,
                                                det.score,
                                                spotter.current_gain()
                                            ),
                                        );
                                        on_detected(det);
                                    }
                                }
                                Ok(None) => {}
                                Err(e) => {
                                    crate::log::warn("wake", format!("inference error: {e:#}"));
                                }
                            }
                        },
                    );

                    if let Ok(seen) = mic_seen.lock() {
                        if !seen.is_empty() {
                            current_mic = seen.clone();
                        }
                    }
                    if flag.load(Ordering::SeqCst) {
                        break;
                    }
                    match res {
                        Ok(()) => backoff_sec = 1,
                        Err(e) => {
                            set_status("error", e, &current_mic, true, &*on_status);
                            let wait = backoff_sec.min(10);
                            backoff_sec = (backoff_sec * 2).min(10);
                            for _ in 0..(wait * 5) {
                                if flag.load(Ordering::SeqCst) {
                                    return;
                                }
                                std::thread::sleep(Duration::from_millis(200));
                            }
                        }
                    }
                    let _ = spotter.reset_all();
                }
            })
            .ok();
    }
}
