//! Offline Zipformer2 KWS model discovery and SHA-256 verified fallback download.
use anyhow::{bail, ensure, Context, Result};
use bzip2_rs::DecoderReader;
use sha2::{Digest, Sha256};
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

pub const MODEL_DIR_NAME: &str = "sherpa-onnx-kws-zipformer-gigaspeech-3.3M-2024-01-01";
pub const MODEL_ARCHIVE_URL: &str =
    "https://github.com/k2-fsa/sherpa-onnx/releases/download/kws-models/sherpa-onnx-kws-zipformer-gigaspeech-3.3M-2024-01-01.tar.bz2";
pub const MODEL_ARCHIVE_SHA256: &str =
    "f170013b4716e41b62b9bfd809687c207cef798ef9bc6534d524e17af9b6561a";

pub const ENCODER_FILE: &str = "encoder-epoch-12-avg-2-chunk-16-left-64.onnx";
pub const DECODER_FILE: &str = "decoder-epoch-12-avg-2-chunk-16-left-64.onnx";
pub const JOINER_FILE: &str = "joiner-epoch-12-avg-2-chunk-16-left-64.onnx";
pub const BPE_FILE: &str = "bpe.model";

#[derive(Clone, Debug)]
pub struct ModelFiles {
    pub dir: PathBuf,
    pub encoder: PathBuf,
    pub decoder: PathBuf,
    pub joiner: PathBuf,
    pub bpe_model: PathBuf,
}

impl ModelFiles {
    pub fn from_dir(dir: &Path) -> Result<Self> {
        let encoder = find_fp32_onnx(dir, "encoder", ENCODER_FILE)?;
        let decoder = find_fp32_onnx(dir, "decoder", DECODER_FILE)?;
        let joiner = find_fp32_onnx(dir, "joiner", JOINER_FILE)?;
        let bpe_model = dir.join(BPE_FILE);
        ensure!(bpe_model.is_file(), "Missing {BPE_FILE} in {}", dir.display());
        Ok(Self {
            dir: dir.to_path_buf(),
            encoder,
            decoder,
            joiner,
            bpe_model,
        })
    }
}

fn find_fp32_onnx(dir: &Path, prefix: &str, preferred: &str) -> Result<PathBuf> {
    let direct = dir.join(preferred);
    if direct.is_file() {
        return Ok(direct);
    }
    if let Ok(entries) = fs::read_dir(dir) {
        let mut candidates: Vec<PathBuf> = entries
            .flatten()
            .map(|e| e.path())
            .filter(|p| {
                p.is_file()
                    && p.file_name().and_then(|n| n.to_str()).is_some_and(|name| {
                        name.starts_with(prefix)
                            && name.ends_with(".onnx")
                            && !name.ends_with(".int8.onnx")
                    })
            })
            .collect();
        candidates.sort();
        if let Some(found) = candidates.into_iter().next() {
            return Ok(found);
        }
    }
    bail!("Missing {prefix} ONNX model ({preferred}) in {}", dir.display());
}

/// Search order:
/// 1. `KOKO_WAKE_MODEL_DIR` env var (tests / dev)
/// 2. `<exe_dir>/models/kws/` (bundled directly inside `koko-setup.exe` for offline first run)
/// 3. `%LOCALAPPDATA%\koko\models\kws/` (cached download fallback)
pub fn find_installed_model() -> Option<ModelFiles> {
    if let Ok(env_dir) = std::env::var("KOKO_WAKE_MODEL_DIR") {
        let p = PathBuf::from(env_dir.trim());
        if let Ok(files) = ModelFiles::from_dir(&p) {
            return Some(files);
        }
    }
    if let Ok(exe) = std::env::current_exe() {
        if let Some(parent) = exe.parent() {
            let bundled = parent.join("models").join("kws");
            if let Ok(files) = ModelFiles::from_dir(&bundled) {
                return Some(files);
            }
        }
    }
    let cache = cache_model_dir();
    if let Ok(files) = ModelFiles::from_dir(&cache) {
        return Some(files);
    }
    None
}

pub fn cache_model_dir() -> PathBuf {
    crate::state::data_dir().join("models").join("kws")
}

/// Locate the bundled model or download & SHA-256 verify it into `data_dir()/models/kws`.
pub fn ensure_model(on_progress: impl Fn(&str)) -> Result<ModelFiles> {
    if let Some(files) = find_installed_model() {
        return Ok(files);
    }

    on_progress("Downloading offline wake-word model (~16 MB, one time)…");
    let target = cache_model_dir();
    let parent = target.parent().unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(parent).context("Creating models directory")?;

    let tmp_dir = parent.join("kws-tmp");
    let _ = fs::remove_dir_all(&tmp_dir);
    fs::create_dir_all(&tmp_dir).context("Creating temp KWS extraction directory")?;

    let archive_path = parent.join("kws-download.tar.bz2");
    let client = reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(120))
        .build()
        .context("Building HTTP client for wake model download")?;

    let mut resp = client
        .get(MODEL_ARCHIVE_URL)
        .send()
        .context("Downloading wake-word model")?
        .error_for_status()
        .context("Wake-word model download rejected")?;

    let mut hasher = Sha256::new();
    let mut out_file = File::create(&archive_path).context("Creating temp archive file")?;
    let mut buf = [0u8; 32 * 1024];
    loop {
        let n = resp.read(&mut buf).context("Reading wake-word model bytes")?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
        out_file.write_all(&buf[..n]).context("Writing archive bytes")?;
    }
    out_file.flush()?;
    drop(out_file);

    let digest = hex::encode(hasher.finalize());
    if digest != MODEL_ARCHIVE_SHA256 {
        let _ = fs::remove_file(&archive_path);
        let _ = fs::remove_dir_all(&tmp_dir);
        bail!("Wake model SHA-256 mismatch: expected {MODEL_ARCHIVE_SHA256}, got {digest}");
    }

    on_progress("Extracting offline wake-word model…");
    let wanted = [ENCODER_FILE, DECODER_FILE, JOINER_FILE, BPE_FILE, "README.md"];
    let file = File::open(&archive_path).context("Opening downloaded archive")?;
    let bz = DecoderReader::new(file);
    let mut archive = tar::Archive::new(bz);
    for entry_res in archive.entries().context("Reading tar archive entries")? {
        let mut entry = entry_res.context("Reading tar entry")?;
        let path = entry.path().context("Reading entry path")?;
        let Some(name) = path.file_name().and_then(|n| n.to_str()).map(|s| s.to_string()) else {
            continue;
        };
        drop(path);
        if wanted.contains(&name.as_str()) {
            let dest = tmp_dir.join(&name);
            let mut out = File::create(&dest).with_context(|| format!("Creating {}", dest.display()))?;
            io::copy(&mut entry, &mut out).with_context(|| format!("Extracting {name}"))?;
        }
    }
    let _ = fs::remove_file(&archive_path);

    let _ = fs::remove_dir_all(&target);
    fs::rename(&tmp_dir, &target).context("Moving extracted KWS model into place")?;

    ModelFiles::from_dir(&target)
}
