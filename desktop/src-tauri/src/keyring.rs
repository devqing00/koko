use crate::state::data_dir;
use std::fs;
use std::path::PathBuf;

#[cfg_attr(not(windows), allow(dead_code))]
const CRED_TARGET: &str = "koko-gemini-api-key";

fn fallback_key_path() -> PathBuf {
    data_dir().join(".api_key")
}

pub fn get_api_key() -> Option<String> {
    if let Ok(env_key) = std::env::var("GEMINI_API_KEY") {
        let trimmed = env_key.trim();
        if !trimmed.is_empty() {
            return Some(trimmed.to_string());
        }
    }

    #[cfg(windows)]
    {
        if let Some(k) = win_cred_read(CRED_TARGET) {
            return Some(k);
        }
    }

    fs::read_to_string(fallback_key_path())
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

pub fn save_api_key(key: &str) -> Result<(), String> {
    let trimmed = key.trim();
    if trimmed.is_empty() {
        return delete_api_key();
    }

    #[cfg(windows)]
    {
        win_cred_write(CRED_TARGET, trimmed)?;
        // Remove any legacy fallback file if Windows Credential Manager succeeded
        let _ = fs::remove_file(fallback_key_path());
        return Ok(());
    }

    #[cfg(not(windows))]
    {
        fs::write(fallback_key_path(), trimmed).map_err(|e| e.to_string())
    }
}

pub fn delete_api_key() -> Result<(), String> {
    #[cfg(windows)]
    {
        let _ = win_cred_delete(CRED_TARGET);
    }
    let p = fallback_key_path();
    if p.exists() {
        let _ = fs::remove_file(p);
    }
    Ok(())
}

#[cfg(windows)]
fn to_wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

#[cfg(windows)]
fn win_cred_write(target: &str, secret: &str) -> Result<(), String> {
    use windows::core::PWSTR;
    use windows::Win32::Foundation::FILETIME;
    use windows::Win32::Security::Credentials::{
        CredWriteW, CREDENTIALW, CRED_PERSIST_LOCAL_MACHINE, CRED_TYPE_GENERIC,
    };

    let mut target_w = to_wide(target);
    let mut user_w = to_wide("koko");
    let mut blob = secret.as_bytes().to_vec();

    let cred = CREDENTIALW {
        Flags: windows::Win32::Security::Credentials::CRED_FLAGS(0),
        Type: CRED_TYPE_GENERIC,
        TargetName: PWSTR(target_w.as_mut_ptr()),
        Comment: PWSTR::null(),
        LastWritten: FILETIME::default(),
        CredentialBlobSize: blob.len() as u32,
        CredentialBlob: blob.as_mut_ptr(),
        Persist: CRED_PERSIST_LOCAL_MACHINE,
        AttributeCount: 0,
        Attributes: std::ptr::null_mut(),
        TargetAlias: PWSTR::null(),
        UserName: PWSTR(user_w.as_mut_ptr()),
    };

    unsafe { CredWriteW(&cred, 0) }.map_err(|e| format!("Credential Manager write failed: {e}"))
}

#[cfg(windows)]
fn win_cred_read(target: &str) -> Option<String> {
    use windows::core::PCWSTR;
    use windows::Win32::Security::Credentials::{CredFree, CredReadW, CREDENTIALW, CRED_TYPE_GENERIC};

    let target_w = to_wide(target);
    let mut ptr: *mut CREDENTIALW = std::ptr::null_mut();
    unsafe {
        CredReadW(PCWSTR(target_w.as_ptr()), CRED_TYPE_GENERIC, 0, &mut ptr).ok()?;
        let cred = &*ptr;
        let slice = std::slice::from_raw_parts(cred.CredentialBlob, cred.CredentialBlobSize as usize);
        let value = String::from_utf8(slice.to_vec()).ok();
        CredFree(ptr as *const _);
        value
    }
}

#[cfg(windows)]
fn win_cred_delete(target: &str) -> Result<(), String> {
    use windows::core::PCWSTR;
    use windows::Win32::Security::Credentials::{CredDeleteW, CRED_TYPE_GENERIC};

    let target_w = to_wide(target);
    unsafe { CredDeleteW(PCWSTR(target_w.as_ptr()), CRED_TYPE_GENERIC, 0) }
        .map_err(|e| format!("Credential Manager delete failed: {e}"))
}
