//! Pure-Rust frame downscaling and PNG encoding shared across capture and tests.

#![forbid(unsafe_code)]

use std::borrow::Cow;
use std::time::Instant;

use png::{BitDepth, ColorType, Compression, Encoder};

use crate::{CaptureQuality, CapturedFrame, PlatformError, VisualFingerprint, WindowId};

/// Computes target pixel dimensions capped at `quality.max_edge_px()` without upscaling.
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "scaled dimensions are clamped to 1..=max_edge and strictly positive"
)]
pub(crate) fn compute_scaled_size(
    src_width: u32,
    src_height: u32,
    quality: CaptureQuality,
) -> (u32, u32) {
    if src_width == 0 || src_height == 0 {
        return (0, 0);
    }
    let max_edge = quality.max_edge_px().max(1);
    let longest = src_width.max(src_height);
    if longest <= max_edge {
        return (src_width, src_height);
    }
    let scale = f64::from(max_edge) / f64::from(longest);
    let dst_w = ((f64::from(src_width) * scale).round() as u32).clamp(1, max_edge);
    let dst_h = ((f64::from(src_height) * scale).round() as u32).clamp(1, max_edge);
    (dst_w, dst_h)
}

/// Scales RGBA8 pixels to `(dst_width, dst_height)` using box averaging when shrinking.
///
/// Borrows `src_rgba` without allocating when dimensions already match.
#[expect(
    clippy::cast_possible_truncation,
    reason = "averaged RGBA channel sums are bounded by 0..=255 and fit in u8"
)]
pub(crate) fn downscale_rgba8(
    src_width: u32,
    src_height: u32,
    src_rgba: &[u8],
    dst_width: u32,
    dst_height: u32,
) -> Cow<'_, [u8]> {
    if src_width == dst_width && src_height == dst_height {
        return Cow::Borrowed(src_rgba);
    }
    let sw = src_width as usize;
    let sh = src_height as usize;
    let dw = dst_width as usize;
    let dh = dst_height as usize;
    let src_stride = sw * 4;
    let mut dst = vec![0_u8; dw * dh * 4];

    for dy in 0..dh {
        let y0 = dy * sh / dh;
        let y1 = ((dy + 1) * sh / dh).max(y0 + 1).min(sh);
        for dx in 0..dw {
            let x0 = dx * sw / dw;
            let x1 = ((dx + 1) * sw / dw).max(x0 + 1).min(sw);

            let mut sum = [0_u64; 4];
            let mut count = 0_u64;
            for sy in y0..y1 {
                let row = sy * src_stride;
                for sx in x0..x1 {
                    let px = row + sx * 4;
                    sum[0] += u64::from(src_rgba[px]);
                    sum[1] += u64::from(src_rgba[px + 1]);
                    sum[2] += u64::from(src_rgba[px + 2]);
                    sum[3] += u64::from(src_rgba[px + 3]);
                    count += 1;
                }
            }

            let out = (dy * dw + dx) * 4;
            if let Some(r) = sum[0].checked_div(count) {
                dst[out] = r as u8;
                dst[out + 1] = (sum[1] / count) as u8;
                dst[out + 2] = (sum[2] / count) as u8;
                dst[out + 3] = (sum[3] / count) as u8;
            }
        }
    }

    Cow::Owned(dst)
}

/// Encodes tightly packed RGBA8 pixels into PNG bytes using fast compression.
pub(crate) fn encode_rgba8_png(
    width: u32,
    height: u32,
    rgba: &[u8],
) -> Result<Vec<u8>, PlatformError> {
    let mut out = Vec::new();
    let mut encoder = Encoder::new(&mut out, width, height);
    encoder.set_color(ColorType::Rgba);
    encoder.set_depth(BitDepth::Eight);
    encoder.set_compression(Compression::Fast);

    let mut writer = encoder
        .write_header()
        .map_err(|err| PlatformError::EncodeFailed(err.to_string()))?;
    writer
        .write_image_data(rgba)
        .map_err(|err| PlatformError::EncodeFailed(err.to_string()))?;
    writer
        .finish()
        .map_err(|err| PlatformError::EncodeFailed(err.to_string()))?;
    Ok(out)
}

/// Scales an RGBA8 frame to `quality`, computes its perceptual fingerprint, and encodes PNG bytes.
pub(crate) fn build_captured_frame(
    window_id: WindowId,
    src_width: u32,
    src_height: u32,
    src_rgba: &[u8],
    quality: CaptureQuality,
    captured_at: Instant,
) -> Result<CapturedFrame, PlatformError> {
    let expected = (src_width as usize)
        .checked_mul(src_height as usize)
        .and_then(|pixels| pixels.checked_mul(4))
        .ok_or_else(|| PlatformError::EncodeFailed("frame dimensions overflowed".to_owned()))?;
    if src_width == 0 || src_height == 0 || src_rgba.len() != expected {
        return Err(PlatformError::EncodeFailed(
            "invalid RGBA8 buffer size".to_owned(),
        ));
    }

    let (dst_w, dst_h) = compute_scaled_size(src_width, src_height, quality);
    let scaled = downscale_rgba8(src_width, src_height, src_rgba, dst_w, dst_h);
    let fingerprint = VisualFingerprint::from_rgba8(dst_w, dst_h, &scaled);
    let png_bytes = encode_rgba8_png(dst_w, dst_h, &scaled)?;

    Ok(CapturedFrame {
        window_id,
        width: dst_w,
        height: dst_h,
        fingerprint,
        captured_at,
        png_bytes,
    })
}
