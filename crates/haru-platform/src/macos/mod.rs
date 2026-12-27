//! Native macOS backend backed by `AppKit`, CoreGraphics, `ScreenCaptureKit`, and `libproc`.

pub mod capture;
pub mod fonts;
pub mod overlay;
pub mod screen;
pub mod windows;

use std::path::PathBuf;

use raw_window_handle::WindowHandle;

pub use crate::macos::overlay::{
    ComposerInputEvent, ComposerInputPanel, PointerEvent, PointerEventKind, PointerMonitor,
};
use crate::{
    CaptureQuality, CapturedFrame, NotchSpec, OverlayLevel, PlatformBackend, PlatformError, Point,
    Rect, SharedFontBlob, WindowId, WindowSnapshot,
};

/// Standalone macOS [`PlatformBackend`] requiring no external helper applications.
#[derive(Debug, Default, Clone, Copy)]
pub struct MacosBackend;

impl MacosBackend {
    /// Creates a new macOS platform backend.
    #[must_use]
    pub const fn new() -> Self {
        Self
    }
}

impl PlatformBackend for MacosBackend {
    fn primary_notch_spec(&self) -> NotchSpec {
        screen::primary_notch_spec()
    }

    fn usable_screen_bounds_at(&self, point: Point) -> Rect {
        screen::usable_screen_bounds_at(point)
    }

    fn configure_overlay_window(&self, window: WindowHandle<'_>, level: OverlayLevel) {
        overlay::configure_overlay_window(window, level);
    }

    fn set_overlay_visible(&self, raw_window: WindowHandle<'_>, visible: bool) -> bool {
        overlay::set_overlay_visible(raw_window, visible)
    }

    fn set_overlay_level(&self, raw_window: WindowHandle<'_>, level: OverlayLevel) -> bool {
        overlay::set_overlay_level(raw_window, level)
    }

    fn set_window_frame(&self, raw_window: WindowHandle<'_>, rect: Rect) -> bool {
        overlay::set_window_frame(raw_window, rect)
    }

    fn with_sync_resize_transaction(
        &self,
        raw_window: WindowHandle<'_>,
        rect: Rect,
        render_fn: &mut dyn FnMut(),
    ) -> bool {
        overlay::with_sync_resize_transaction(raw_window, rect, render_fn)
    }

    fn cursor_position(&self) -> Point {
        overlay::cursor_position()
    }

    fn prefers_reduced_motion(&self) -> bool {
        overlay::prefers_reduced_motion()
    }

    fn list_visible_windows(&self, exclude_pid: u32) -> Vec<WindowSnapshot> {
        windows::list_visible_windows(exclude_pid)
    }

    fn window_exists(&self, window_id: WindowId) -> bool {
        windows::window_exists(window_id)
    }

    fn resolve_process_cwd(&self, pid: u32) -> Option<PathBuf> {
        windows::resolve_process_cwd(pid)
    }

    fn load_system_ui_fonts(&self) -> Vec<SharedFontBlob> {
        fonts::load_system_ui_fonts()
    }

    fn can_capture_without_prompt(&self) -> bool {
        capture::can_capture_without_prompt()
    }

    fn capture_window(
        &self,
        window_id: WindowId,
        quality: CaptureQuality,
    ) -> Result<CapturedFrame, PlatformError> {
        capture::capture_window(window_id, quality)
    }
}
