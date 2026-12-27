//! Safe fallback backend for non-macOS hosts and deterministic unit tests.

#![forbid(unsafe_code)]

use std::path::PathBuf;

use raw_window_handle::WindowHandle;

use crate::{
    CaptureQuality, CapturedFrame, NotchSpec, OverlayLevel, PlatformBackend, PlatformError, Point,
    Rect, WindowId, WindowSnapshot,
};

/// Default fallback display width in logical points.
const DEFAULT_SCREEN_WIDTH_PT: f64 = 1440.0;

/// Default fallback display height in logical points.
const DEFAULT_SCREEN_HEIGHT_PT: f64 = 900.0;

/// Width of the virtual top-center menu-bar rim anchor on non-notched displays.
const FALLBACK_HOME_WIDTH_PT: f64 = 160.0;

/// Height of the virtual top-center menu-bar rim anchor on non-notched displays.
const FALLBACK_HOME_HEIGHT_PT: f64 = 24.0;

/// No-op cross-platform backend used on Linux, Windows, and headless tests.
#[derive(Debug, Default, Clone, Copy)]
pub struct FallbackBackend;

impl FallbackBackend {
    /// Creates a new fallback backend.
    #[must_use]
    pub const fn new() -> Self {
        Self
    }
}

impl PlatformBackend for FallbackBackend {
    fn primary_notch_spec(&self) -> NotchSpec {
        let screen_bounds = Rect::new(0.0, 0.0, DEFAULT_SCREEN_WIDTH_PT, DEFAULT_SCREEN_HEIGHT_PT);
        let home_rect = Rect::new(
            (DEFAULT_SCREEN_WIDTH_PT - FALLBACK_HOME_WIDTH_PT) * 0.5,
            0.0,
            FALLBACK_HOME_WIDTH_PT,
            FALLBACK_HOME_HEIGHT_PT,
        );
        NotchSpec {
            screen_bounds,
            home_rect,
            usable_top_y: home_rect.bottom(),
            has_hardware_notch: false,
        }
    }

    fn configure_overlay_window(&self, _window: WindowHandle<'_>, _level: OverlayLevel) {}

    fn cursor_position(&self) -> Point {
        Point::new(0.0, 0.0)
    }

    fn list_visible_windows(&self, _exclude_pid: u32) -> Vec<WindowSnapshot> {
        Vec::new()
    }

    fn resolve_process_cwd(&self, _pid: u32) -> Option<PathBuf> {
        None
    }

    fn can_capture_without_prompt(&self) -> bool {
        false
    }

    fn capture_window(
        &self,
        _window_id: WindowId,
        _quality: CaptureQuality,
    ) -> Result<CapturedFrame, PlatformError> {
        Err(PlatformError::UnsupportedPlatform)
    }
}
