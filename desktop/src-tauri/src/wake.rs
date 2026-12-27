//! Native "Hey koko" wake word.
//!
//! WebView2 has no usable `webkitSpeechRecognition`, so wake-word detection lives here, in Rust,
//! on its own thread, using the built-in Windows speech recognizer with a tiny closed grammar
//! (a handful of wake phrases). That runs on-device: no audio leaves the machine, no tokens are
//! spent, and the UI thread is never involved.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

/// Phrases accepted as the wake word (the recognizer only ever matches inside this list).
pub const WAKE_PHRASES: &[&str] = &[
    "hey koko",
    "hey coco",
    "hi koko",
    "okay koko",
    "ok koko",
    "hey kokoh",
    "koko",
];

#[derive(Clone, Debug, serde::Serialize)]
pub struct WakeStatus {
    /// off | starting | listening | error | unsupported
    pub state: String,
    pub detail: String,
}

impl Default for WakeStatus {
    fn default() -> Self {
        Self { state: "off".into(), detail: String::new() }
    }
}

static STOP: Mutex<Option<Arc<AtomicBool>>> = Mutex::new(None);
static STATUS: Mutex<Option<WakeStatus>> = Mutex::new(None);

pub fn status() -> WakeStatus {
    STATUS.lock().ok().and_then(|g| g.clone()).unwrap_or_default()
}

fn set_status(state: &str, detail: impl Into<String>, notify: &(dyn Fn(&WakeStatus) + Send + Sync)) {
    let s = WakeStatus { state: state.into(), detail: detail.into() };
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
}

/// Starts (or restarts) the listener. `on_heard(text)` fires whenever a wake phrase is recognized.
pub fn start(
    on_heard: Arc<dyn Fn(String) + Send + Sync>,
    on_status: Arc<dyn Fn(&WakeStatus) + Send + Sync>,
) {
    stop();
    let flag = Arc::new(AtomicBool::new(false));
    if let Ok(mut g) = STOP.lock() {
        *g = Some(flag.clone());
    }
    set_status("starting", "Starting the on-device recognizer…", &*on_status);
    imp::run(flag, on_heard, on_status);
}

pub fn shutdown(on_status: &(dyn Fn(&WakeStatus) + Send + Sync)) {
    stop();
    set_status("off", "", on_status);
}

#[cfg(windows)]
mod imp {
    use super::*;
    use std::time::{Duration, Instant};
    use windows::core::{Interface, HSTRING};
    use windows::Foundation::TypedEventHandler;
    use windows::Media::SpeechRecognition::{
        ISpeechRecognitionConstraint, SpeechContinuousRecognitionCompletedEventArgs,
        SpeechContinuousRecognitionResultGeneratedEventArgs, SpeechContinuousRecognitionSession,
        SpeechRecognitionConfidence, SpeechRecognitionGrammarFileConstraint,
        SpeechRecognitionResultStatus, SpeechRecognizer,
    };
    use windows::Storage::StorageFile;
    use windows::Win32::System::WinRT::{RoInitialize, RO_INIT_MULTITHREADED};

    fn friendly(e: &windows::core::Error) -> String {
        let code = e.code().0 as u32;
        match code {
            0x80045509 => "Turn on “Online speech recognition” in Windows Settings → Privacy & security → Speech, then restart koko.".into(),
            0x80070005 => "Windows blocked the microphone. Open Settings → Privacy & security → Microphone and allow desktop apps.".into(),
            0x8004503A | 0x800455A0 => "No speech language pack found. Add one in Settings → Time & language → Speech.".into(),
            _ => format!("Speech recognizer unavailable ({:#010x}). Use Ctrl+Alt+K instead.", code),
        }
    }

    fn grammar_xml(lang: &str) -> String {
        let mut items = String::new();
        for p in WAKE_PHRASES {
            items.push_str(&format!("<item>{p}</item>"));
        }
        format!(
            r#"<?xml version="1.0" encoding="utf-8"?>
<grammar version="1.0" xml:lang="{lang}" root="wake" tag-format="semantics/1.0" xmlns="http://www.w3.org/2001/06/grammar">
  <rule id="wake" scope="public"><one-of>{items}</one-of></rule>
</grammar>"#
        )
    }

    pub fn run(
        flag: Arc<AtomicBool>,
        on_heard: Arc<dyn Fn(String) + Send + Sync>,
        on_status: Arc<dyn Fn(&WakeStatus) + Send + Sync>,
    ) {
        std::thread::Builder::new()
            .name("koko-wake".into())
            .spawn(move || {
                unsafe {
                    let _ = RoInitialize(RO_INIT_MULTITHREADED);
                }
                let mut backoff = 1u64;
                while !flag.load(Ordering::SeqCst) {
                    match session(&flag, &on_heard, &on_status) {
                        Ok(()) => backoff = 1,
                        Err(e) => {
                            set_status("error", friendly(&e), &*on_status);
                            // Permission/policy problems will not fix themselves quickly.
                            let wait = (backoff * 4).min(60);
                            backoff = (backoff * 2).min(16);
                            for _ in 0..wait {
                                if flag.load(Ordering::SeqCst) {
                                    return;
                                }
                                std::thread::sleep(Duration::from_secs(1));
                            }
                        }
                    }
                }
            })
            .ok();
    }

    fn session(
        flag: &Arc<AtomicBool>,
        on_heard: &Arc<dyn Fn(String) + Send + Sync>,
        on_status: &Arc<dyn Fn(&WakeStatus) + Send + Sync>,
    ) -> windows::core::Result<()> {
        let recognizer = SpeechRecognizer::new()?;
        let lang = SpeechRecognizer::SystemSpeechLanguage()
            .and_then(|l| l.LanguageTag())
            .map(|t| t.to_string())
            .unwrap_or_else(|_| "en-US".into());

        let dir = std::env::temp_dir();
        let path = dir.join("koko-wake-grammar.xml");
        std::fs::write(&path, grammar_xml(&lang)).map_err(|_| windows::core::Error::from_win32())?;
        let file = StorageFile::GetFileFromPathAsync(&HSTRING::from(path.to_string_lossy().as_ref()))?.get()?;
        let constraint = SpeechRecognitionGrammarFileConstraint::Create(&file)?;
        recognizer
            .Constraints()?
            .Append(&constraint.cast::<ISpeechRecognitionConstraint>()?)?;

        let compiled = recognizer.CompileConstraintsAsync()?.get()?;
        if compiled.Status()? != SpeechRecognitionResultStatus::Success {
            return Err(windows::core::Error::new(
                windows::core::HRESULT(0x8004503Au32 as i32),
                "grammar compile failed",
            ));
        }

        let sess: SpeechContinuousRecognitionSession = recognizer.ContinuousRecognitionSession()?;
        let (done_tx, done_rx) = std::sync::mpsc::channel::<()>();

        let heard = on_heard.clone();
        let last_fire = Arc::new(Mutex::new(Instant::now() - Duration::from_secs(10)));
        sess.ResultGenerated(&TypedEventHandler::new(
            move |_s: &Option<SpeechContinuousRecognitionSession>,
                  a: &Option<SpeechContinuousRecognitionResultGeneratedEventArgs>| {
                if let Some(args) = a {
                    if let Ok(res) = args.Result() {
                        let conf = res.Confidence().unwrap_or(SpeechRecognitionConfidence::Rejected);
                        if conf != SpeechRecognitionConfidence::Rejected {
                            let text = res.Text().map(|t| t.to_string()).unwrap_or_default();
                            let mut lf = last_fire.lock().unwrap();
                            if lf.elapsed() > Duration::from_millis(1500) {
                                *lf = Instant::now();
                                heard(text);
                            }
                        }
                    }
                }
                Ok(())
            },
        ))?;
        sess.Completed(&TypedEventHandler::new(
            move |_s: &Option<SpeechContinuousRecognitionSession>,
                  _a: &Option<SpeechContinuousRecognitionCompletedEventArgs>| {
                let _ = done_tx.send(());
                Ok(())
            },
        ))?;

        sess.StartAsync()?.get()?;
        set_status("listening", "Say “Hey koko”", &**on_status);

        loop {
            if flag.load(Ordering::SeqCst) {
                let _ = sess.StopAsync().and_then(|a| a.get());
                return Ok(());
            }
            // Windows ends continuous sessions after a silence timeout: just open a new one.
            if done_rx.recv_timeout(Duration::from_millis(300)).is_ok() {
                let _ = sess.StopAsync().and_then(|a| a.get());
                return Ok(());
            }
        }
    }
}

#[cfg(not(windows))]
mod imp {
    use super::*;
    pub fn run(
        _flag: Arc<AtomicBool>,
        _on_heard: Arc<dyn Fn(String) + Send + Sync>,
        on_status: Arc<dyn Fn(&WakeStatus) + Send + Sync>,
    ) {
        set_status("unsupported", "Wake word needs Windows.", &*on_status);
    }
}
