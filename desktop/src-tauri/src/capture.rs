use crate::state::HitRect;
use base64::engine::general_purpose::STANDARD as B64;
use base64::Engine;
use image::codecs::jpeg::JpegEncoder;
use image::imageops::FilterType;
use image::{DynamicImage, GenericImageView, Rgba, RgbaImage};
use std::io::Cursor;

#[derive(Debug, Clone)]
pub struct EncodedCapture {
    pub base64_jpeg: String,
    pub width: u32,
    pub height: u32,
    pub dhash: String,
    pub dominant_luma: f32,
    pub approx_vision_tokens: u32,
    pub signature: ScreenSignature,
}

/// Fine-grained perceptual screen signature combining 64-bit dHash, a 32x18 luminance grid
/// (576 cells), and the active external HWND so Live vision catches small local UI changes
/// (chat switches, popups, input focus, cursor moves) while sending zero frames when static.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ScreenSignature {
    pub dhash: String,
    pub grid_32x18: Vec<u8>,
    pub active_hwnd: u64,
}

/// 64-bit perceptual difference hash (dHash) over a 9x8 grayscale downsample.
pub fn compute_dhash(img: &DynamicImage) -> u64 {
    let small = img.resize_exact(9, 8, FilterType::Triangle).to_luma8();
    let mut hash = 0u64;
    let mut bit = 0;
    for y in 0..8 {
        for x in 0..8 {
            let left = small.get_pixel(x, y)[0];
            let right = small.get_pixel(x + 1, y)[0];
            if left > right {
                hash |= 1u64 << bit;
            }
            bit += 1;
        }
    }
    hash
}

pub fn dhash_hex(hash: u64) -> String {
    format!("{:016x}", hash)
}

pub fn hamming_distance_hex(a: &str, b: &str) -> Option<u32> {
    let ha = u64::from_str_radix(a.trim(), 16).ok()?;
    let hb = u64::from_str_radix(b.trim(), 16).ok()?;
    Some((ha ^ hb).count_ones())
}

pub fn is_same_screen(a: &str, b: &str) -> bool {
    hamming_distance_hex(a, b).map(|d| d <= 3).unwrap_or(false)
}

pub fn compute_signature(img: &DynamicImage, active_hwnd: u64) -> ScreenSignature {
    let dhash = dhash_hex(compute_dhash(img));
    let grid = img.resize_exact(32, 18, FilterType::Triangle).to_luma8();
    ScreenSignature {
        dhash,
        grid_32x18: grid.into_raw(),
        active_hwnd,
    }
}

pub fn has_meaningful_screen_change(prev: &ScreenSignature, next: &ScreenSignature) -> bool {
    if prev.grid_32x18.len() != next.grid_32x18.len() {
        return true;
    }
    if prev.active_hwnd != next.active_hwnd {
        return true;
    }
    if !is_same_screen(&prev.dhash, &next.dhash) {
        return true;
    }
    let mut mod_cells = 0usize;
    for (&a, &b) in prev.grid_32x18.iter().zip(next.grid_32x18.iter()) {
        let diff = a.abs_diff(b);
        if diff >= 34 {
            return true;
        }
        if diff >= 16 {
            mod_cells += 1;
            if mod_cells >= 2 {
                return true;
            }
        }
    }
    false
}

/// Compute average luminance (0.0 = dark IDE, 1.0 = white document) so Koko's eyes adapt cleanly.
pub fn compute_dominant_luma(img: &DynamicImage) -> f32 {
    let small = img.resize_exact(16, 16, FilterType::Nearest).to_luma8();
    let sum: u64 = small.as_raw().iter().map(|&p| p as u64).sum();
    (sum as f32) / (256.0 * 255.0)
}

/// Draws a crisp high-contrast 14px cursor pointer with a vermilion hotspot dot onto `img`
/// because GDI `BitBlt(..., SRCCOPY)` omits the hardware cursor.
fn draw_cursor_overlay(img: &mut RgbaImage, hx: i32, hy: i32) {
    // Classic arrow polygon vertices relative to hotspot (0, 0)
    let w = img.width() as i32;
    let h = img.height() as i32;
    if hx < -4 || hy < -4 || hx >= w + 4 || hy >= h + 4 {
        return;
    }
    let put = |buf: &mut RgbaImage, x: i32, y: i32, col: Rgba<u8>| {
        if x >= 0 && y >= 0 && x < w && y < h {
            buf.put_pixel(x as u32, y as u32, col);
        }
    };
    let dark = Rgba([17, 16, 14, 255]);
    let white = Rgba([255, 255, 255, 255]);
    let vermilion = Rgba([255, 77, 28, 255]);

    // 14px crisp cursor silhouette scanlines: row dy -> max dx filled
    let rows: &[(i32, i32)] = &[
        (0, 1),
        (1, 2),
        (2, 3),
        (3, 4),
        (4, 5),
        (5, 6),
        (6, 7),
        (7, 8),
        (8, 9),
        (9, 10),
        (10, 6),
        (11, 5),
        (12, 4),
        (13, 2),
    ];
    for &(dy, max_dx) in rows {
        for dx in 0..=max_dx {
            let is_edge = dx == 0 || dx == max_dx || dy == 0 || dy == 13 || (dy == 10 && dx >= 5);
            put(img, hx + dx, hy + dy, if is_edge { dark } else { white });
        }
    }
    // High-visibility vermilion dot at exact hotspot so vision models locate the pointer precisely
    for dy in -1i32..=1 {
        for dx in -1i32..=1 {
            if dx.abs() + dy.abs() <= 1 {
                put(img, hx + dx, hy + dy, vermilion);
            }
        }
    }
}

/// Aggressive token-saving JPEG encoder:
/// - Downscales proportionally to `max_edge` (default 896 crop / 1280 full)
/// - Encodes clean JPEG (default q=74..78) to stay compact for Gemini vision & MCP
pub fn encode_image_compact(img: DynamicImage, max_edge: u32, quality: u8) -> Result<EncodedCapture, String> {
    encode_image_compact_with_hwnd(img, max_edge, quality, 0)
}

pub fn encode_image_compact_with_hwnd(
    img: DynamicImage,
    max_edge: u32,
    quality: u8,
    active_hwnd: u64,
) -> Result<EncodedCapture, String> {
    let (w, h) = img.dimensions();
    let cap = max_edge.clamp(256, 1920);
    let resized = if w > cap || h > cap {
        img.resize(cap, cap, FilterType::Triangle)
    } else {
        img
    };

    let signature = compute_signature(&resized, active_hwnd);
    let dhash = signature.dhash.clone();
    let dominant_luma = compute_dominant_luma(&resized);

    let (rw, rh) = resized.dimensions();
    let rgb = resized.to_rgb8();
    let mut bytes = Vec::new();
    let mut cursor = Cursor::new(&mut bytes);
    let mut encoder = JpegEncoder::new_with_quality(&mut cursor, quality.clamp(35, 92));
    encoder
        .encode(rgb.as_raw(), rw, rh, image::ColorType::Rgb8.into())
        .map_err(|e| format!("JPEG encode failed: {e}"))?;

    // Gemini charges ~258 tokens per 768x768 tile (or 258 base for <=384px)
    let tiles_x = ((rw as f32) / 768.0).ceil().max(1.0) as u32;
    let tiles_y = ((rh as f32) / 768.0).ceil().max(1.0) as u32;
    let approx_vision_tokens = if rw <= 384 && rh <= 384 {
        258
    } else {
        tiles_x * tiles_y * 258
    };

    Ok(EncodedCapture {
        base64_jpeg: B64.encode(bytes),
        width: rw,
        height: rh,
        dhash,
        dominant_luma,
        approx_vision_tokens,
        signature,
    })
}

pub fn capture_screen_compact(
    crop: Option<HitRect>,
    max_width: u32,
    quality: u8,
) -> Result<EncodedCapture, String> {
    let draw_cursor = crop.is_none();
    let (raw, active_hwnd) = capture_active_display(draw_cursor)?;
    let img = if let Some(rect) = crop {
        let (dw, dh) = raw.dimensions();
        let x = (rect.x.max(0.0) as u32).min(dw.saturating_sub(1));
        let y = (rect.y.max(0.0) as u32).min(dh.saturating_sub(1));
        let w = (rect.w.max(1.0) as u32).min(dw.saturating_sub(x));
        let h = (rect.h.max(1.0) as u32).min(dh.saturating_sub(y));
        DynamicImage::ImageRgba8(raw.view(x, y, w, h).to_image())
    } else {
        DynamicImage::ImageRgba8(raw)
    };
    encode_image_compact_with_hwnd(img, max_width, quality, active_hwnd)
}

#[cfg(windows)]
fn capture_active_display(draw_cursor: bool) -> Result<(RgbaImage, u64), String> {
    use windows::Win32::Graphics::Gdi::{
        BitBlt, CreateCompatibleBitmap, CreateCompatibleDC, DeleteDC, DeleteObject, GetDC,
        GetDIBits, ReleaseDC, SelectObject, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS,
        SRCCOPY,
    };

    let (mon_x, mon_y, mon_w, mon_h) = crate::system_ctl::active_monitor_rect();
    if mon_w <= 0 || mon_h <= 0 {
        return Err("Invalid active monitor dimensions".into());
    }
    let active_hwnd = crate::system_ctl::active_window().map(|w| w.hwnd).unwrap_or(0);

    unsafe {
        let hdc_screen = GetDC(None);
        let hdc_mem = CreateCompatibleDC(hdc_screen);
        let hbmp = CreateCompatibleBitmap(hdc_screen, mon_w, mon_h);
        let old = SelectObject(hdc_mem, hbmp);

        let blt_ok = BitBlt(hdc_mem, 0, 0, mon_w, mon_h, hdc_screen, mon_x, mon_y, SRCCOPY);
        if blt_ok.is_err() {
            SelectObject(hdc_mem, old);
            let _ = DeleteObject(hbmp);
            let _ = DeleteDC(hdc_mem);
            let _ = ReleaseDC(None, hdc_screen);
            return Err("BitBlt screen capture failed".into());
        }

        let mut bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: mon_w,
                biHeight: -mon_h, // top-down DIB
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };

        let mut buf = vec![0u8; (mon_w as usize) * (mon_h as usize) * 4];
        let lines = GetDIBits(
            hdc_mem,
            hbmp,
            0,
            mon_h as u32,
            Some(buf.as_mut_ptr() as *mut _),
            &mut bmi,
            DIB_RGB_COLORS,
        );

        SelectObject(hdc_mem, old);
        let _ = DeleteObject(hbmp);
        let _ = DeleteDC(hdc_mem);
        let _ = ReleaseDC(None, hdc_screen);

        if lines == 0 {
            return Err("GetDIBits failed".into());
        }

        // Convert BGRA -> RGBA in place
        for px in buf.chunks_exact_mut(4) {
            px.swap(0, 2);
            px[3] = 255;
        }

        let mut img = RgbaImage::from_raw(mon_w as u32, mon_h as u32, buf)
            .ok_or_else(|| "Failed to build RgbaImage from screen buffer".to_string())?;

        if draw_cursor {
            if let Some((cx, cy)) = crate::system_ctl::get_cursor_pos() {
                if cx >= mon_x && cx < mon_x + mon_w && cy >= mon_y && cy < mon_y + mon_h {
                    draw_cursor_overlay(&mut img, cx - mon_x, cy - mon_y);
                }
            }
        }

        Ok((img, active_hwnd))
    }
}

#[cfg(not(windows))]
fn capture_active_display(draw_cursor: bool) -> Result<(RgbaImage, u64), String> {
    // Deterministic crisp test image for non-Windows development/CI tests
    let (w, h) = (640u32, 360u32);
    let mut img = RgbaImage::new(w, h);
    for (x, y, px) in img.enumerate_pixels_mut() {
        let r = ((x * 240) / w) as u8;
        let g = ((y * 200) / h) as u8;
        *px = image::Rgba([r, g, 210, 255]);
    }
    if draw_cursor {
        draw_cursor_overlay(&mut img, 320, 180);
    }
    Ok((img, 1001))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dhash_detects_identical_and_changed_screens() {
        let mut a = RgbaImage::new(128, 128);
        for (x, y, p) in a.enumerate_pixels_mut() {
            *p = image::Rgba([(x * 2) as u8, (y * 2) as u8, 128, 255]);
        }
        let ha = dhash_hex(compute_dhash(&DynamicImage::ImageRgba8(a.clone())));

        // Slightly perturbed pixel should still match
        a.put_pixel(10, 10, image::Rgba([200, 200, 200, 255]));
        let ha2 = dhash_hex(compute_dhash(&DynamicImage::ImageRgba8(a)));
        assert!(is_same_screen(&ha, &ha2));

        // Inverted gradient must NOT match
        let mut b = RgbaImage::new(128, 128);
        for (x, y, p) in b.enumerate_pixels_mut() {
            *p = image::Rgba([(255 - x * 2) as u8, (255 - y * 2) as u8, 20, 255]);
        }
        let hb = dhash_hex(compute_dhash(&DynamicImage::ImageRgba8(b)));
        assert!(!is_same_screen(&ha, &hb));
    }

    #[test]
    fn encode_image_compact_caps_size_and_estimates_tokens() {
        let raw = RgbaImage::from_pixel(2560, 1440, image::Rgba([247, 243, 234, 255]));
        let enc = encode_image_compact(DynamicImage::ImageRgba8(raw), 1024, 74).unwrap();
        assert!(enc.width <= 1024 && enc.height <= 1024);
        assert!(enc.dominant_luma > 0.9);
        assert!(enc.approx_vision_tokens >= 258);
        assert!(!enc.base64_jpeg.is_empty());
        assert_eq!(enc.signature.grid_32x18.len(), 32 * 18);
    }

    #[test]
    fn screen_signature_detects_small_local_ui_change_and_ignores_static_noise() {
        let base = RgbaImage::from_pixel(640, 360, image::Rgba([240, 240, 240, 255]));
        let sig_a = compute_signature(&DynamicImage::ImageRgba8(base.clone()), 100);

        // Tiny sub-threshold noise (+2 luma) -> static (0 tokens resent)
        let mut noisy = base.clone();
        noisy.put_pixel(100, 100, image::Rgba([238, 238, 238, 255]));
        let sig_noisy = compute_signature(&DynamicImage::ImageRgba8(noisy), 100);
        assert!(!has_meaningful_screen_change(&sig_a, &sig_noisy));

        // Window switch alone triggers change
        let sig_win = compute_signature(&DynamicImage::ImageRgba8(base.clone()), 200);
        assert!(has_meaningful_screen_change(&sig_a, &sig_win));

        // Small local chat popup / button highlight triggers change via 32x18 grid even if dHash matches
        let mut popup = base;
        for y in 260..320 {
            for x in 420..520 {
                popup.put_pixel(x, y, image::Rgba([20, 20, 25, 255]));
            }
        }
        let sig_popup = compute_signature(&DynamicImage::ImageRgba8(popup), 100);
        assert!(has_meaningful_screen_change(&sig_a, &sig_popup));
    }
}
