//! Self-healing dynamic loader for Microsoft `WebView2Loader.dll` on `x86_64-pc-windows-gnu`.
//!
//! When cross-compiling Tauri 2 with MinGW (`x86_64-pc-windows-gnu`), `webview2-com-sys`
//! links dynamically against `WebView2Loader.dll` (unlike MSVC which statically links
//! `WebView2LoaderStatic.lib`). If a user launches `koko.exe` standalone or antivirus
//! removes a loose DLL next to the binary, Windows' PE loader aborts before `main()`
//! with `WebView2Loader.dll was not found`.
//!
//! By exporting the 5 `WebView2Loader` entry points (and their `__imp_*` thunks) directly
//! from our binary, GNU `ld` resolves all references statically with zero `WebView2Loader.dll`
//! entry in the PE import table. At runtime, we load `WebView2Loader.dll` from:
//!   1. Next to `koko.exe` (fast path for normal NSIS installs)
//!   2. `%LOCALAPPDATA%\koko\WebView2Loader.dll` (cached/extracted official Microsoft DLL)
//!   3. `%TEMP%\koko-webview2\WebView2Loader.dll` (fallback extraction)
//!   4. Standard Windows DLL search path

#![cfg(all(windows, target_env = "gnu", feature = "desktop"))]

use std::ffi::c_void;
use std::path::PathBuf;
use std::sync::OnceLock;
use windows::core::{PCSTR, PCWSTR};
use windows::Win32::Foundation::HMODULE;
use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};

const EMBEDDED_WEBVIEW2_LOADER: &[u8] = include_bytes!("../vendor/WebView2Loader.dll");
const E_FAIL: i32 = 0x80004005u32 as i32;

static MODULE_HANDLE: OnceLock<usize> = OnceLock::new();

fn to_wide_null(path: &std::path::Path) -> Vec<u16> {
    use std::os::windows::ffi::OsStrExt;
    path.as_os_str().encode_wide().chain(std::iter::once(0)).collect()
}

fn try_load_path(path: &std::path::Path) -> Option<HMODULE> {
    if !path.is_file() {
        return None;
    }
    let wide = to_wide_null(path);
    unsafe { LoadLibraryW(PCWSTR(wide.as_ptr())).ok() }
}

fn ensure_and_load(dir: PathBuf) -> Option<HMODULE> {
    let dll_path = dir.join("WebView2Loader.dll");
    // Fast path: already extracted with exact expected byte length.
    if let Ok(meta) = std::fs::metadata(&dll_path) {
        if meta.len() == EMBEDDED_WEBVIEW2_LOADER.len() as u64 {
            if let Some(h) = try_load_path(&dll_path) {
                return Some(h);
            }
        }
    }
    let _ = std::fs::create_dir_all(&dir);
    let tmp_path = dir.join(format!("WebView2Loader.{}.tmp", std::process::id()));
    if std::fs::write(&tmp_path, EMBEDDED_WEBVIEW2_LOADER).is_ok() {
        if std::fs::rename(&tmp_path, &dll_path).is_err() {
            let _ = std::fs::write(&dll_path, EMBEDDED_WEBVIEW2_LOADER);
            let _ = std::fs::remove_file(&tmp_path);
        }
    }
    try_load_path(&dll_path)
}

fn load_webview2_module() -> Option<HMODULE> {
    let raw = *MODULE_HANDLE.get_or_init(|| {
        // 1. Next to koko.exe (normal NSIS install).
        if let Ok(exe) = std::env::current_exe() {
            if let Some(dir) = exe.parent() {
                let candidate = dir.join("WebView2Loader.dll");
                if let Some(h) = try_load_path(&candidate) {
                    crate::log::info(
                        "webview2",
                        format!("loaded WebView2Loader.dll from {}", candidate.display()),
                    );
                    return h.0 as usize;
                }
            }
        }
        // 2. Per-user app data dir (%LOCALAPPDATA%\koko\WebView2Loader.dll).
        if let Some(local) = dirs::data_local_dir() {
            let dir = local.join("koko");
            if let Some(h) = ensure_and_load(dir.clone()) {
                crate::log::info(
                    "webview2",
                    format!(
                        "loaded WebView2Loader.dll from {}",
                        dir.join("WebView2Loader.dll").display()
                    ),
                );
                return h.0 as usize;
            }
        }
        // 3. Fallback to %TEMP%\koko-webview2\WebView2Loader.dll.
        let tmp_dir = std::env::temp_dir().join("koko-webview2");
        if let Some(h) = ensure_and_load(tmp_dir.clone()) {
            crate::log::info(
                "webview2",
                format!(
                    "loaded WebView2Loader.dll from {}",
                    tmp_dir.join("WebView2Loader.dll").display()
                ),
            );
            return h.0 as usize;
        }
        // 4. Standard Windows DLL search path.
        let bare: Vec<u16> = "WebView2Loader.dll\0".encode_utf16().collect();
        if let Ok(h) = unsafe { LoadLibraryW(PCWSTR(bare.as_ptr())) } {
            crate::log::info(
                "webview2",
                "loaded WebView2Loader.dll from system search path",
            );
            return h.0 as usize;
        }
        crate::log::err(
            "webview2",
            "failed to load WebView2Loader.dll from all 4 locations",
        );
        0
    });
    if raw == 0 {
        None
    } else {
        Some(HMODULE(raw as *mut c_void))
    }
}

unsafe fn resolve_proc(name: &'static [u8]) -> Option<*const c_void> {
    let h = load_webview2_module()?;
    GetProcAddress(h, PCSTR(name.as_ptr())).map(|f| f as *const c_void)
}

#[no_mangle]
pub unsafe extern "system" fn CompareBrowserVersions(
    version1: *const u16,
    version2: *const u16,
    result: *mut i32,
) -> i32 {
    type FnTy = unsafe extern "system" fn(*const u16, *const u16, *mut i32) -> i32;
    match resolve_proc(b"CompareBrowserVersions\0") {
        Some(ptr) => {
            let f: FnTy = std::mem::transmute(ptr);
            f(version1, version2, result)
        }
        None => E_FAIL,
    }
}

#[no_mangle]
pub unsafe extern "system" fn CreateCoreWebView2Environment(
    environment_created_handler: *mut c_void,
) -> i32 {
    type FnTy = unsafe extern "system" fn(*mut c_void) -> i32;
    match resolve_proc(b"CreateCoreWebView2Environment\0") {
        Some(ptr) => {
            let f: FnTy = std::mem::transmute(ptr);
            f(environment_created_handler)
        }
        None => E_FAIL,
    }
}

#[no_mangle]
pub unsafe extern "system" fn CreateCoreWebView2EnvironmentWithOptions(
    browser_executable_folder: *const u16,
    user_data_folder: *const u16,
    environment_options: *mut c_void,
    environment_created_handler: *mut c_void,
) -> i32 {
    type FnTy =
        unsafe extern "system" fn(*const u16, *const u16, *mut c_void, *mut c_void) -> i32;
    match resolve_proc(b"CreateCoreWebView2EnvironmentWithOptions\0") {
        Some(ptr) => {
            let f: FnTy = std::mem::transmute(ptr);
            f(
                browser_executable_folder,
                user_data_folder,
                environment_options,
                environment_created_handler,
            )
        }
        None => E_FAIL,
    }
}

#[no_mangle]
pub unsafe extern "system" fn GetAvailableCoreWebView2BrowserVersionString(
    browser_executable_folder: *const u16,
    version_info: *mut *mut u16,
) -> i32 {
    type FnTy = unsafe extern "system" fn(*const u16, *mut *mut u16) -> i32;
    match resolve_proc(b"GetAvailableCoreWebView2BrowserVersionString\0") {
        Some(ptr) => {
            let f: FnTy = std::mem::transmute(ptr);
            f(browser_executable_folder, version_info)
        }
        None => E_FAIL,
    }
}

#[no_mangle]
pub unsafe extern "system" fn GetAvailableCoreWebView2BrowserVersionStringWithOptions(
    browser_executable_folder: *const u16,
    environment_options: *mut c_void,
    version_info: *mut *mut u16,
) -> i32 {
    type FnTy = unsafe extern "system" fn(*const u16, *mut c_void, *mut *mut u16) -> i32;
    match resolve_proc(b"GetAvailableCoreWebView2BrowserVersionStringWithOptions\0") {
        Some(ptr) => {
            let f: FnTy = std::mem::transmute(ptr);
            f(browser_executable_folder, environment_options, version_info)
        }
        None => E_FAIL,
    }
}

// Also provide `__imp_*` function pointer slots so MinGW `ld` resolves any `dllimport`
// references statically without pulling `WebView2Loader.dll` into the PE import directory.
#[used]
#[no_mangle]
pub static __imp_CompareBrowserVersions: unsafe extern "system" fn(
    *const u16,
    *const u16,
    *mut i32,
) -> i32 = CompareBrowserVersions;

#[used]
#[no_mangle]
pub static __imp_CreateCoreWebView2Environment: unsafe extern "system" fn(*mut c_void) -> i32 =
    CreateCoreWebView2Environment;

#[used]
#[no_mangle]
pub static __imp_CreateCoreWebView2EnvironmentWithOptions: unsafe extern "system" fn(
    *const u16,
    *const u16,
    *mut c_void,
    *mut c_void,
) -> i32 = CreateCoreWebView2EnvironmentWithOptions;

#[used]
#[no_mangle]
pub static __imp_GetAvailableCoreWebView2BrowserVersionString: unsafe extern "system" fn(
    *const u16,
    *mut *mut u16,
) -> i32 = GetAvailableCoreWebView2BrowserVersionString;

#[used]
#[no_mangle]
pub static __imp_GetAvailableCoreWebView2BrowserVersionStringWithOptions: unsafe extern "system" fn(
    *const u16,
    *mut c_void,
    *mut *mut u16,
) -> i32 = GetAvailableCoreWebView2BrowserVersionStringWithOptions;
