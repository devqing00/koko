//! Pure Win32 WASAPI shared-mode microphone capture & device enumeration (zero WinRT / AppX).
//! Falls back cleanly from direct 16 kHz mono f32 (`AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM`) to the
//! endpoint's native mix format with downmixing + linear resampling.

use serde::Serialize;

#[derive(Clone, Debug, Serialize)]
pub struct AudioInputInfo {
    pub id: String,
    pub name: String,
    pub is_default: bool,
}

#[cfg(windows)]
mod imp {
    use super::AudioInputInfo;
    use std::ffi::c_void;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;
    use std::time::Duration;
    use windows::core::PCWSTR;
    use windows::Win32::Devices::FunctionDiscovery::PKEY_Device_FriendlyName;
    use windows::Win32::Media::Audio::{
        eCapture, eCommunications, eConsole, IAudioCaptureClient, IAudioClient, IMMDevice,
        IMMDeviceEnumerator, MMDeviceEnumerator, AUDCLNT_BUFFERFLAGS_SILENT,
        AUDCLNT_E_DEVICE_INVALIDATED, AUDCLNT_SHAREMODE_SHARED,
        AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM, AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY,
        DEVICE_STATE_ACTIVE, WAVEFORMATEX, WAVEFORMATEXTENSIBLE, WAVE_FORMAT_PCM,
    };
    use windows::Win32::Media::Multimedia::{
        KSDATAFORMAT_SUBTYPE_IEEE_FLOAT, WAVE_FORMAT_IEEE_FLOAT,
    };
    use windows::Win32::System::Com::{
        CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, CLSCTX_ALL,
        COINIT_MULTITHREADED, STGM_READ,
    };

    const TARGET_RATE: u32 = 16_000;
    const WAVE_FORMAT_EXTENSIBLE_TAG: u16 = 0xFFFE;
    // Standard Microsoft KSDATAFORMAT_SUBTYPE_PCM GUID (avoids pulling Win32_Media_KernelStreaming).
    const KSDATAFORMAT_SUBTYPE_PCM: windows::core::GUID =
        windows::core::GUID::from_u128(0x00000001_0000_0010_8000_00aa00389b71);

    struct ComGuard(bool);
    impl ComGuard {
        fn init_mta() -> Self {
            let hr = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
            // S_OK (0) or S_FALSE (1) mean COM was initialized by us and needs matching CoUninitialize.
            Self(hr.0 == 0 || hr.0 == 1)
        }
    }
    impl Drop for ComGuard {
        fn drop(&mut self) {
            if self.0 {
                unsafe { CoUninitialize() };
            }
        }
    }

    fn device_id(dev: &IMMDevice) -> Option<String> {
        unsafe {
            let pw = dev.GetId().ok()?;
            let s = pw.to_string().ok();
            CoTaskMemFree(Some(pw.0 as *const c_void));
            s
        }
    }

    fn device_name(dev: &IMMDevice) -> String {
        unsafe {
            if let Ok(store) = dev.OpenPropertyStore(STGM_READ) {
                if let Ok(val) = store.GetValue(&PKEY_Device_FriendlyName) {
                    let s = val.to_string();
                    if !s.trim().is_empty() {
                        return s.trim().to_string();
                    }
                }
            }
        }
        "Microphone".to_string()
    }

    pub fn list_audio_inputs() -> Vec<AudioInputInfo> {
        let _com = ComGuard::init_mta();
        let mut out = Vec::new();
        unsafe {
            let Ok(enumerator): Result<IMMDeviceEnumerator, _> =
                CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)
            else {
                return out;
            };
            let default_id = enumerator
                .GetDefaultAudioEndpoint(eCapture, eConsole)
                .ok()
                .and_then(|d| device_id(&d));
            let Ok(coll) = enumerator.EnumAudioEndpoints(eCapture, DEVICE_STATE_ACTIVE) else {
                return out;
            };
            let count = coll.GetCount().unwrap_or(0);
            for i in 0..count {
                if let Ok(dev) = coll.Item(i) {
                    if let Some(id) = device_id(&dev) {
                        let is_default = default_id.as_deref() == Some(id.as_str());
                        let name = device_name(&dev);
                        out.push(AudioInputInfo {
                            id,
                            name,
                            is_default,
                        });
                    }
                }
            }
        }
        out.sort_by_key(|d| (!d.is_default, d.name.to_ascii_lowercase()));
        out
    }

    #[derive(Clone, Copy)]
    enum SampleFmt {
        F32,
        I16,
        I32,
    }

    struct MixInfo {
        rate: u32,
        channels: usize,
        fmt: SampleFmt,
        block_align: usize,
    }

    fn inspect_format(pwfx: *const WAVEFORMATEX) -> Option<MixInfo> {
        unsafe {
            let wf = &*pwfx;
            let fmt = if wf.wFormatTag == WAVE_FORMAT_IEEE_FLOAT as u16 && wf.wBitsPerSample == 32 {
                SampleFmt::F32
            } else if wf.wFormatTag == WAVE_FORMAT_PCM as u16 && wf.wBitsPerSample == 16 {
                SampleFmt::I16
            } else if wf.wFormatTag == WAVE_FORMAT_PCM as u16 && wf.wBitsPerSample == 32 {
                SampleFmt::I32
            } else if wf.wFormatTag == WAVE_FORMAT_EXTENSIBLE_TAG && wf.cbSize >= 22 {
                let ext = &*(pwfx as *const WAVEFORMATEXTENSIBLE);
                let sub = std::ptr::addr_of!(ext.SubFormat).read_unaligned();
                if sub == KSDATAFORMAT_SUBTYPE_IEEE_FLOAT && wf.wBitsPerSample == 32 {
                    SampleFmt::F32
                } else if sub == KSDATAFORMAT_SUBTYPE_PCM && wf.wBitsPerSample == 16 {
                    SampleFmt::I16
                } else if sub == KSDATAFORMAT_SUBTYPE_PCM && wf.wBitsPerSample == 32 {
                    SampleFmt::I32
                } else {
                    return None;
                }
            } else {
                return None;
            };
            Some(MixInfo {
                rate: wf.nSamplesPerSec.max(8_000),
                channels: (wf.nChannels as usize).max(1),
                fmt,
                block_align: (wf.nBlockAlign as usize).max(1),
            })
        }
    }

    fn open_device(preferred_id: &str) -> Result<(IMMDevice, String), String> {
        unsafe {
            let enumerator: IMMDeviceEnumerator =
                CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)
                    .map_err(|e| format!("WASAPI enumerator unavailable ({:#x})", e.code().0 as u32))?;
            if !preferred_id.trim().is_empty() {
                let wide: Vec<u16> = preferred_id
                    .trim()
                    .encode_utf16()
                    .chain(std::iter::once(0))
                    .collect();
                if let Ok(dev) = enumerator.GetDevice(PCWSTR(wide.as_ptr())) {
                    let name = device_name(&dev);
                    return Ok((dev, name));
                }
            }
            let dev = enumerator
                .GetDefaultAudioEndpoint(eCapture, eConsole)
                .or_else(|_| enumerator.GetDefaultAudioEndpoint(eCapture, eCommunications))
                .map_err(|e| {
                    let code = e.code().0 as u32;
                    if code == 0x80070490 {
                        "No microphone detected. Plug one in or check Windows Sound settings.".into()
                    } else {
                        format!("No default microphone ({code:#010x}).")
                    }
                })?;
            let name = device_name(&dev);
            Ok((dev, name))
        }
    }

    fn decode_to_mono_16k(
        data: *const u8,
        frames: usize,
        flags: u32,
        mix: &MixInfo,
        resample_pos: &mut f64,
        mono_scratch: &mut Vec<f32>,
        out: &mut Vec<f32>,
    ) {
        mono_scratch.clear();
        if (flags & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32) != 0 || data.is_null() {
            mono_scratch.resize(frames, 0.0);
        } else {
            let bytes = unsafe { std::slice::from_raw_parts(data, frames * mix.block_align) };
            mono_scratch.reserve(frames);
            let ch_scale = 1.0 / mix.channels as f32;
            for i in 0..frames {
                let base = i * mix.block_align;
                let mut sum = 0.0f32;
                for c in 0..mix.channels {
                    match mix.fmt {
                        SampleFmt::F32 => {
                            let off = base + c * 4;
                            if off + 4 <= bytes.len() {
                                sum += f32::from_le_bytes([
                                    bytes[off],
                                    bytes[off + 1],
                                    bytes[off + 2],
                                    bytes[off + 3],
                                ]);
                            }
                        }
                        SampleFmt::I16 => {
                            let off = base + c * 2;
                            if off + 2 <= bytes.len() {
                                sum += f32::from(i16::from_le_bytes([bytes[off], bytes[off + 1]]))
                                    / 32768.0;
                            }
                        }
                        SampleFmt::I32 => {
                            let off = base + c * 4;
                            if off + 4 <= bytes.len() {
                                sum += i32::from_le_bytes([
                                    bytes[off],
                                    bytes[off + 1],
                                    bytes[off + 2],
                                    bytes[off + 3],
                                ]) as f32
                                    / 2_147_483_648.0;
                            }
                        }
                    }
                }
                mono_scratch.push((sum * ch_scale).clamp(-1.0, 1.0));
            }
        }

        if mix.rate == TARGET_RATE {
            out.extend_from_slice(mono_scratch);
            return;
        }
        let step = f64::from(mix.rate) / f64::from(TARGET_RATE);
        let len = mono_scratch.len();
        if len == 0 {
            return;
        }
        while *resample_pos < len as f64 {
            let idx = resample_pos.floor() as usize;
            let frac = (*resample_pos - idx as f64) as f32;
            let a = mono_scratch[idx.min(len - 1)];
            let b = mono_scratch[(idx + 1).min(len - 1)];
            out.push(a + (b - a) * frac);
            *resample_pos += step;
        }
        *resample_pos -= len as f64;
        if *resample_pos < 0.0 {
            *resample_pos = 0.0;
        }
    }

    pub fn friendly_wasapi_err(hr: u32) -> String {
        match hr {
            0x80070005 => "Microphone access blocked. Allow desktop apps in Windows Settings → Privacy & security → Microphone.".into(),
            0x8889000A => "Another app has exclusive control of your microphone.".into(),
            0x88890004 => "Microphone was unplugged or changed. Reconnecting…".into(),
            0x80070490 => "No microphone found. Check Windows Sound settings.".into(),
            _ => format!("WASAPI audio error ({hr:#010x}). Check your microphone in Settings."),
        }
    }

    /// Runs a single WASAPI capture session until `stop` is set or an error occurs.
    /// Returns `Ok(())` on clean stop or device invalidation (caller should reopen).
    pub fn run_capture_session(
        preferred_id: &str,
        stop: &Arc<AtomicBool>,
        on_opened: &impl Fn(&str),
        on_samples: &mut impl FnMut(&[f32]),
    ) -> Result<(), String> {
        let _com = ComGuard::init_mta();
        let (device, mic_name) = open_device(preferred_id)?;

        unsafe {
            let mut audio_client: IAudioClient = device
                .Activate(CLSCTX_ALL, None)
                .map_err(|e| friendly_wasapi_err(e.code().0 as u32))?;

            let target_fmt = WAVEFORMATEX {
                wFormatTag: WAVE_FORMAT_IEEE_FLOAT as u16,
                nChannels: 1,
                nSamplesPerSec: TARGET_RATE,
                nAvgBytesPerSec: TARGET_RATE * 4,
                nBlockAlign: 4,
                wBitsPerSample: 32,
                cbSize: 0,
            };

            // 100 ms shared buffer in 100-ns units
            let hns_duration = 1_000_000i64;
            let (mix, mode_label) = if audio_client
                .Initialize(
                    AUDCLNT_SHAREMODE_SHARED,
                    AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY,
                    hns_duration,
                    0,
                    &target_fmt,
                    None,
                )
                .is_ok()
            {
                (
                    MixInfo {
                        rate: TARGET_RATE,
                        channels: 1,
                        fmt: SampleFmt::F32,
                        block_align: 4,
                    },
                    "autoconvert-16k-f32",
                )
            } else {
                // Some Realtek/Bluetooth drivers refuse a second Initialize() on the same IAudioClient.
                audio_client = device
                    .Activate(CLSCTX_ALL, None)
                    .map_err(|e| friendly_wasapi_err(e.code().0 as u32))?;
                let mix_ptr = audio_client
                    .GetMixFormat()
                    .map_err(|e| friendly_wasapi_err(e.code().0 as u32))?;
                let info = inspect_format(mix_ptr);
                let init_res = audio_client.Initialize(
                    AUDCLNT_SHAREMODE_SHARED,
                    0,
                    hns_duration,
                    0,
                    mix_ptr,
                    None,
                );
                CoTaskMemFree(Some(mix_ptr as *const c_void));
                init_res.map_err(|e| friendly_wasapi_err(e.code().0 as u32))?;
                (
                    info.ok_or_else(|| "Unsupported microphone sample format.".to_string())?,
                    "native-mix-resample",
                )
            };

            let capture: IAudioCaptureClient = audio_client
                .GetService()
                .map_err(|e| friendly_wasapi_err(e.code().0 as u32))?;

            audio_client
                .Start()
                .map_err(|e| friendly_wasapi_err(e.code().0 as u32))?;
            let fmt_name = match mix.fmt {
                SampleFmt::F32 => "f32",
                SampleFmt::I16 => "i16",
                SampleFmt::I32 => "i32",
            };
            crate::log::info(
                "wake",
                format!(
                    "WASAPI opened '{mic_name}' ({mode_label}, {} Hz, {} ch, {fmt_name})",
                    mix.rate, mix.channels
                ),
            );
            on_opened(&mic_name);

            let mut resample_pos = 0.0f64;
            let mut mono_scratch = Vec::with_capacity(2048);
            let mut out_16k = Vec::with_capacity(2048);

            while !stop.load(Ordering::SeqCst) {
                std::thread::sleep(Duration::from_millis(20));
                loop {
                    let next_frames = match capture.GetNextPacketSize() {
                        Ok(n) => n,
                        Err(e) if e.code() == AUDCLNT_E_DEVICE_INVALIDATED => {
                            let _ = audio_client.Stop();
                            return Err("Microphone changed — reconnecting…".into());
                        }
                        Err(e) => {
                            let _ = audio_client.Stop();
                            return Err(friendly_wasapi_err(e.code().0 as u32));
                        }
                    };
                    if next_frames == 0 {
                        break;
                    }
                    let mut pdata: *mut u8 = std::ptr::null_mut();
                    let mut frames_read = 0u32;
                    let mut flags = 0u32;
                    match capture.GetBuffer(&mut pdata, &mut frames_read, &mut flags, None, None) {
                        Ok(()) => {
                            out_16k.clear();
                            if frames_read > 0 {
                                decode_to_mono_16k(
                                    pdata,
                                    frames_read as usize,
                                    flags,
                                    &mix,
                                    &mut resample_pos,
                                    &mut mono_scratch,
                                    &mut out_16k,
                                );
                            }
                            let _ = capture.ReleaseBuffer(frames_read);
                            if !out_16k.is_empty() {
                                on_samples(&out_16k);
                            }
                        }
                        Err(e) if e.code() == AUDCLNT_E_DEVICE_INVALIDATED => {
                            let _ = audio_client.Stop();
                            return Err("Microphone changed — reconnecting…".into());
                        }
                        Err(e) => {
                            let _ = audio_client.Stop();
                            return Err(friendly_wasapi_err(e.code().0 as u32));
                        }
                    }
                }
            }

            let _ = audio_client.Stop();
        }
        Ok(())
    }
}

#[cfg(not(windows))]
mod imp {
    use super::AudioInputInfo;
    use std::sync::atomic::AtomicBool;
    use std::sync::Arc;

    pub fn list_audio_inputs() -> Vec<AudioInputInfo> {
        vec![AudioInputInfo {
            id: String::new(),
            name: "Default Microphone".into(),
            is_default: true,
        }]
    }

    pub fn run_capture_session(
        _preferred_id: &str,
        _stop: &Arc<AtomicBool>,
        _on_opened: &impl Fn(&str),
        _on_samples: &mut impl FnMut(&[f32]),
    ) -> Result<(), String> {
        Err("Live microphone capture requires Windows WASAPI.".into())
    }
}

pub use imp::{list_audio_inputs, run_capture_session};
