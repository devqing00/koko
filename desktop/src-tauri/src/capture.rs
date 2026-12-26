use crate::state::HitRect;
use base64::engine::general_purpose::STANDARD as B64;
use base64::Engine;
use image::codecs::jpeg::JpegEncoder;
use image::imageops::FilterType;
use image::{DynamicImage, GenericImageView, RgbaImage};
use std::io::Cursor;

#[derive(Debug, Clone)]
pub struct EncodedCapture {
    pub base64_jpeg: String,
    pub width: u32,
    pub height: u32,
    pub dhash: String,
    pub dominant_luma: f32,
    pub approx_vision_tokens: u32,
}

/// 64-bit perceptual difference hash (dHash) over a 9x8 grayscale downsample.
/// Screens with Hamming distance <= 3 are treated as visually unchanged (0 tokens resent!).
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

/// Compute average luminance (0.0 = dark IDE, 1.0 = white document) so Koko's eyes adapt cleanly.
pub fn compute_dominant_luma(img: &DynamicImage) -> f32 {
    let small = img.resize_exact(16, 16, FilterType::Nearest).to_luma8();
    let sum: u64 = small.as_raw().iter().map(|&p| p as u64).sum();
    (sum as f32) / (256.0 * 255.0)
}

/// Aggressive token-saving JPEG encoder:
/// - Downscales proportionally to `max_edge` (default 896 crop / 1280 full)
/// - Encodes clean JPEG (default q=74..78) to stay compact for Gemini vision & MCP
pub fn encode_image_compact(img: DynamicImage, max_edge: u32, quality: u8) -> Result<EncodedCapture, String> {
    let (w, h) = img.dimensions();
    let cap = max_edge.clamp(256, 1920);
    let resized = if w > cap || h > cap {
        img.resize(cap, cap, FilterType::Triangle)
    } else {
        img
    };

    let dhash = dhash_hex(compute_dhash(&resized));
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
    })
}

pub fn capture_screen_compact(
    crop: Option<HitRect>,
    max_width: u32,
    quality: u8,
) -> Result<EncodedCapture, String> {
    let raw = capture_primary_display()?;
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
    encode_image_compact(img, max_width, quality)
}

#[cfg(windows)]
fn capture_primary_display() -> Result<RgbaImage, String> {
    use windows::Win32::Graphics::Gdi::{
        BitBlt, CreateCompatibleBitmap, CreateCompatibleDC, DeleteDC, DeleteObject, GetDC,
        GetDIBits, ReleaseDC, SelectObject, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS,
        SRCCOPY,
    };
    use windows::Win32::UI::WindowsAndMessaging::{GetSystemMetrics, SM_CXSCREEN, SM_CYSCREEN};

    unsafe {
        let width = GetSystemMetrics(SM_CXSCREEN);
        let height = GetSystemMetrics(SM_CYSCREEN);
        if width <= 0 || height <= 0 {
            return Err("Invalid primary display dimensions".into());
        }

        let hdc_screen = GetDC(None);
        let hdc_mem = CreateCompatibleDC(hdc_screen);
        let hbmp = CreateCompatibleBitmap(hdc_screen, width, height);
        let old = SelectObject(hdc_mem, hbmp);

        let blt_ok = BitBlt(hdc_mem, 0, 0, width, height, hdc_screen, 0, 0, SRCCOPY);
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
                biWidth: width,
                biHeight: -height, // top-down DIB
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };

        let mut buf = vec![0u8; (width * height * 4) as usize];
        let lines = GetDIBits(
            hdc_mem,
            hbmp,
            0,
            height as u32,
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

        RgbaImage::from_raw(width as u32, height as u32, buf)
            .ok_or_else(|| "Failed to build RgbaImage from screen buffer".into())
    }
}

#[cfg(not(windows))]
fn capture_primary_display() -> Result<RgbaImage, String> {
    // Deterministic crisp test image for non-Windows development/CI tests
    let (w, h) = (640u32, 360u32);
    let mut img = RgbaImage::new(w, h);
    for (x, y, px) in img.enumerate_pixels_mut() {
        let r = ((x * 240) / w) as u8;
        let g = ((y * 200) / h) as u8;
        *px = image::Rgba([r, g, 210, 255]);
    }
    Ok(img)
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
    }
}
