//! Silent-preflight single-window screenshot capture using `ScreenCaptureKit`.

use std::ptr;
use std::sync::{Mutex, mpsc};
use std::time::{Duration, Instant};

use block2::RcBlock;
use objc2::AnyThread;
use objc2::rc::Retained;
use objc2_core_foundation::{CFRetained, CGRect};
use objc2_core_graphics::{
    CGBitmapContextCreate, CGColorSpace, CGContext, CGImage, CGImageAlphaInfo,
    CGPreflightScreenCaptureAccess,
};
use objc2_foundation::NSError;
use objc2_screen_capture_kit::{
    SCContentFilter, SCScreenshotManager, SCShareableContent, SCStreamConfiguration, SCWindow,
};

use crate::{CaptureQuality, CapturedFrame, PlatformError, WindowId, frame};

/// Bounded wait for asynchronous `ScreenCaptureKit` completion callbacks.
const CAPTURE_TIMEOUT: Duration = Duration::from_secs(5);

/// Checks screen-recording authorization silently without triggering a macOS prompt.
#[must_use]
pub fn can_capture_without_prompt() -> bool {
    CGPreflightScreenCaptureAccess()
}

/// Captures a single window scaled to `quality`, encoded as PNG with a semantic fingerprint.
///
/// # Errors
///
/// Returns [`PlatformError::PermissionDenied`] when Screen Recording access has not been granted,
/// [`PlatformError::WindowNotFound`] when the target window is absent, or
/// [`PlatformError::CaptureFailed`] / [`PlatformError::EncodeFailed`] on framework or PNG errors.
pub fn capture_window(
    window_id: WindowId,
    quality: CaptureQuality,
) -> Result<CapturedFrame, PlatformError> {
    if !can_capture_without_prompt() {
        return Err(PlatformError::PermissionDenied);
    }

    let window = find_shareable_window(window_id)?;
    let allocated = SCContentFilter::alloc();
    // SAFETY: `allocated` is freshly allocated and `window` is a valid retained `SCWindow`.
    let filter = unsafe { SCContentFilter::initWithDesktopIndependentWindow(allocated, &window) };
    // SAFETY: `filter` is a valid initialized `SCContentFilter`.
    let content_rect = unsafe { filter.contentRect() };
    // SAFETY: `filter` is a valid initialized `SCContentFilter`.
    let scale = f64::from(unsafe { filter.pointPixelScale() }).max(1.0);
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "window content dimensions are clamped to positive pixel bounds"
    )]
    let src_width = (content_rect.size.width * scale).round().max(1.0) as u32;
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "window content dimensions are clamped to positive pixel bounds"
    )]
    let src_height = (content_rect.size.height * scale).round().max(1.0) as u32;
    let (dst_width, dst_height) = frame::compute_scaled_size(src_width, src_height, quality);

    // SAFETY: `SCStreamConfiguration::new` takes no arguments and returns a valid configuration.
    let config = unsafe { SCStreamConfiguration::new() };
    let width_usize = usize::try_from(dst_width).unwrap_or(1);
    let height_usize = usize::try_from(dst_height).unwrap_or(1);
    // SAFETY: `config` is a valid `SCStreamConfiguration` and `width_usize >= 1`.
    unsafe { config.setWidth(width_usize) };
    // SAFETY: `config` is a valid `SCStreamConfiguration` and `height_usize >= 1`.
    unsafe { config.setHeight(height_usize) };
    // SAFETY: `config` is a valid `SCStreamConfiguration`.
    unsafe { config.setShowsCursor(false) };
    // SAFETY: `config` is a valid `SCStreamConfiguration`.
    unsafe { config.setScalesToFit(true) };

    let image = capture_cg_image(&filter, &config)?;
    let (rgba_width, rgba_height, rgba_bytes) = rasterize_rgba8(&image)?;
    frame::build_captured_frame(
        window_id,
        rgba_width,
        rgba_height,
        &rgba_bytes,
        quality,
        Instant::now(),
    )
}

/// Queries `SCShareableContent` synchronously with a bounded timeout and locates `window_id`.
fn find_shareable_window(window_id: WindowId) -> Result<Retained<SCWindow>, PlatformError> {
    let (tx, rx) = mpsc::sync_channel::<Result<Retained<SCWindow>, PlatformError>>(1);
    let tx_slot = Mutex::new(Some(tx));
    let target_id = window_id.0;

    let handler = RcBlock::new(
        move |content: *mut SCShareableContent, error: *mut NSError| {
            let result = if !error.is_null() {
                // SAFETY: `ScreenCaptureKit` passes a valid `NSError` when non-null for the
                // callback lifetime.
                let err = unsafe { &*error };
                Err(PlatformError::CaptureFailed(
                    err.localizedDescription().to_string(),
                ))
            } else if content.is_null() {
                Err(PlatformError::CaptureFailed(
                    "empty shareable content response".to_owned(),
                ))
            } else {
                // SAFETY: `ScreenCaptureKit` passes a valid `SCShareableContent` when non-null.
                let shareable = unsafe { &*content };
                // SAFETY: `shareable` is valid for the duration of the completion callback.
                let windows = unsafe { shareable.windows() };
                windows
                    .iter()
                    .find(|win| {
                        // SAFETY: `win` is a retained `SCWindow` from `shareable.windows()`.
                        let id = unsafe { win.windowID() };
                        id == target_id
                    })
                    .ok_or(PlatformError::WindowNotFound(window_id))
            };

            if let Ok(mut guard) = tx_slot.lock()
                && let Some(sender) = guard.take()
            {
                let _ignored = sender.send(result);
            }
        },
    );

    #[expect(
        clippy::semicolon_if_nothing_returned,
        reason = "semicolon_outside_block places the semicolon outside the unsafe block"
    )]
    // SAFETY: `handler` is retained by `RcBlock` until `ScreenCaptureKit` finishes invoking it.
    unsafe {
        SCShareableContent::getShareableContentExcludingDesktopWindows_onScreenWindowsOnly_completionHandler(
            true,
            true,
            &handler,
        )
    };

    rx.recv_timeout(CAPTURE_TIMEOUT).map_err(|_| {
        PlatformError::CaptureFailed("timed out listing shareable windows".to_owned())
    })?
}

/// Captures a `CGImage` for `filter` and `config` with a bounded timeout.
fn capture_cg_image(
    filter: &SCContentFilter,
    config: &SCStreamConfiguration,
) -> Result<CFRetained<CGImage>, PlatformError> {
    let (tx, rx) = mpsc::sync_channel::<Result<CFRetained<CGImage>, PlatformError>>(1);
    let tx_slot = Mutex::new(Some(tx));

    let handler = RcBlock::new(move |image: *mut CGImage, error: *mut NSError| {
        let result = if !error.is_null() {
            // SAFETY: `ScreenCaptureKit` passes a valid `NSError` when non-null for the
            // callback lifetime.
            let err = unsafe { &*error };
            Err(PlatformError::CaptureFailed(
                err.localizedDescription().to_string(),
            ))
        } else if let Some(raw) = ptr::NonNull::new(image) {
            // SAFETY: The callback provides a borrowed `CGImage`; retaining it transfers an owned
            // reference across the channel safely.
            Ok(unsafe { CFRetained::retain(raw) })
        } else {
            Err(PlatformError::CaptureFailed(
                "ScreenCaptureKit returned no image".to_owned(),
            ))
        };

        if let Ok(mut guard) = tx_slot.lock()
            && let Some(sender) = guard.take()
        {
            let _ignored = sender.send(result);
        }
    });

    #[expect(
        clippy::semicolon_if_nothing_returned,
        reason = "semicolon_outside_block places the semicolon outside the unsafe block"
    )]
    // SAFETY: `handler` is retained by `RcBlock` until `ScreenCaptureKit` finishes invoking it.
    unsafe {
        SCScreenshotManager::captureImageWithFilter_configuration_completionHandler(
            filter,
            config,
            Some(&handler),
        )
    };

    rx.recv_timeout(CAPTURE_TIMEOUT)
        .map_err(|_| PlatformError::CaptureFailed("timed out capturing window image".to_owned()))?
}

/// Renders a `CGImage` into tightly packed 8-bit sRGB RGBA pixel bytes.
fn rasterize_rgba8(image: &CGImage) -> Result<(u32, u32, Vec<u8>), PlatformError> {
    let width = CGImage::width(Some(image));
    let height = CGImage::height(Some(image));
    if width == 0 || height == 0 {
        return Err(PlatformError::CaptureFailed(
            "captured image has zero dimension".to_owned(),
        ));
    }
    let width_u32 = u32::try_from(width)
        .map_err(|_| PlatformError::CaptureFailed("captured image width overflow".to_owned()))?;
    let height_u32 = u32::try_from(height)
        .map_err(|_| PlatformError::CaptureFailed("captured image height overflow".to_owned()))?;
    let bytes_per_row = width
        .checked_mul(4)
        .ok_or_else(|| PlatformError::CaptureFailed("image stride overflow".to_owned()))?;
    let byte_len = bytes_per_row
        .checked_mul(height)
        .ok_or_else(|| PlatformError::CaptureFailed("image buffer overflow".to_owned()))?;

    let mut rgba = vec![0_u8; byte_len];
    let color_space = CGColorSpace::new_device_rgb().ok_or_else(|| {
        PlatformError::CaptureFailed("failed to create RGB color space".to_owned())
    })?;
    let bitmap_info = CGImageAlphaInfo::PremultipliedLast.0;

    // SAFETY: `rgba` is a live mutable buffer of `bytes_per_row * height` bytes, exclusively
    // borrowed for the lifetime of `context` and dropped after drawing completes.
    let context = unsafe {
        CGBitmapContextCreate(
            rgba.as_mut_ptr().cast::<libc::c_void>(),
            width,
            height,
            8,
            bytes_per_row,
            Some(&color_space),
            bitmap_info,
        )
    }
    .ok_or_else(|| PlatformError::CaptureFailed("failed to create bitmap context".to_owned()))?;

    #[expect(
        clippy::cast_precision_loss,
        reason = "captured screenshot dimensions are capped well below 2^52"
    )]
    let rect = CGRect::new(
        objc2_core_foundation::CGPoint::new(0.0, 0.0),
        objc2_core_foundation::CGSize::new(width as f64, height as f64),
    );
    CGContext::clear_rect(Some(&context), rect);
    CGContext::draw_image(Some(&context), rect, Some(image));
    drop(context);
    unpremultiply_rgba8(&mut rgba);

    Ok((width_u32, height_u32, rgba))
}

/// Converts premultiplied RGBA8 corner pixels to straight alpha expected by PNG encoders.
fn unpremultiply_rgba8(rgba: &mut [u8]) {
    let (pixels, _) = rgba.as_chunks_mut::<4>();
    for px in pixels {
        let alpha = px[3];
        if alpha == 0 || alpha == u8::MAX {
            continue;
        }
        let a = u16::from(alpha);
        px[0] = ((u16::from(px[0]) * 255 + a / 2) / a).min(255) as u8;
        px[1] = ((u16::from(px[1]) * 255 + a / 2) / a).min(255) as u8;
        px[2] = ((u16::from(px[2]) * 255 + a / 2) / a).min(255) as u8;
    }
}
