//! Platform windowing, notch geometry, window docking, and semantic visual gating for Haru.
//!
//! All coordinates use logical points with a top-left origin matching CoreGraphics global screen
//! coordinates. Only the macOS FFI submodule uses `unsafe` code; geometry, docking, visual
//! fingerprinting, PNG encoding, and the fallback backend forbid `unsafe`.

pub mod anchor;
pub mod fallback;
#[cfg(any(target_os = "macos", test))]
mod frame;
#[cfg(target_os = "macos")]
pub mod macos;

use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use raw_window_handle::WindowHandle;
use thiserror::Error;

pub use crate::anchor::{
    AnchorTrackUpdate, DockCandidate, TRAFFIC_LIGHT_CLEARANCE_PT, WindowAnchor,
    evaluate_anchored_window, find_dock_candidate,
};
pub use crate::fallback::FallbackBackend;

/// Width and height of the semantic luminance tile grid.
const TILE_GRID_SIDE: usize = 16;

/// Number of luminance tiles stored in [`VisualFingerprint`].
const TILE_COUNT: usize = TILE_GRID_SIDE * TILE_GRID_SIDE;

/// Per-tile mean luminance delta (0..=255) that counts as a meaningful visual change.
const TILE_LUMINANCE_DELTA_THRESHOLD: u8 = 12;

/// Width of the grayscale grid sampled to derive a 64-bit horizontal difference hash.
const DHASH_WIDTH: usize = 9;

/// Height of the grayscale grid sampled to derive a 64-bit horizontal difference hash.
const DHASH_HEIGHT: usize = 8;

/// Logical screen point measured from the top-left corner of the primary display.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Point {
    /// Horizontal offset in logical points.
    pub x: f64,
    /// Vertical offset in logical points.
    pub y: f64,
}

impl Point {
    /// Creates a new logical point.
    #[must_use]
    pub const fn new(x: f64, y: f64) -> Self {
        Self { x, y }
    }

    /// Returns the Euclidean distance to `other` in logical points.
    #[must_use]
    pub fn distance_to(self, other: Self) -> f64 {
        (self.x - other.x).hypot(self.y - other.y)
    }

    /// Returns `true` when both coordinates are finite numbers.
    #[must_use]
    pub const fn is_finite(self) -> bool {
        self.x.is_finite() && self.y.is_finite()
    }
}

/// Logical size in points.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Size {
    /// Width in logical points.
    pub width: f64,
    /// Height in logical points.
    pub height: f64,
}

impl Size {
    /// Creates a new logical size.
    #[must_use]
    pub const fn new(width: f64, height: f64) -> Self {
        Self { width, height }
    }
}

/// Axis-aligned rectangle in logical points with a top-left screen origin.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Rect {
    /// Left edge in logical points.
    pub x: f64,
    /// Top edge in logical points.
    pub y: f64,
    /// Width in logical points.
    pub width: f64,
    /// Height in logical points.
    pub height: f64,
}

impl Rect {
    /// Creates a new logical rectangle.
    #[must_use]
    pub const fn new(x: f64, y: f64, width: f64, height: f64) -> Self {
        Self {
            x,
            y,
            width,
            height,
        }
    }

    /// Returns the top-left corner of the rectangle.
    #[must_use]
    pub const fn origin(self) -> Point {
        Point::new(self.x, self.y)
    }

    /// Returns the rectangle dimensions.
    #[must_use]
    pub const fn size(self) -> Size {
        Size::new(self.width, self.height)
    }

    /// Returns the left edge coordinate.
    #[must_use]
    pub const fn left(self) -> f64 {
        self.x
    }

    /// Returns the top edge coordinate.
    #[must_use]
    pub const fn top(self) -> f64 {
        self.y
    }

    /// Returns the right edge coordinate.
    #[must_use]
    pub fn right(self) -> f64 {
        self.x + self.width
    }

    /// Returns the bottom edge coordinate.
    #[must_use]
    pub fn bottom(self) -> f64 {
        self.y + self.height
    }

    /// Returns the center point of the rectangle.
    #[must_use]
    pub const fn center(self) -> Point {
        Point::new(
            self.width.mul_add(0.5, self.x),
            self.height.mul_add(0.5, self.y),
        )
    }

    /// Returns `true` when all components are finite numbers.
    #[must_use]
    pub const fn is_finite(self) -> bool {
        self.x.is_finite()
            && self.y.is_finite()
            && self.width.is_finite()
            && self.height.is_finite()
    }

    /// Returns `true` when `point` lies inside the closed bounds of the rectangle.
    #[must_use]
    pub fn contains(self, point: Point) -> bool {
        point.x >= self.left()
            && point.x <= self.right()
            && point.y >= self.top()
            && point.y <= self.bottom()
    }

    /// Returns `true` when the open interiors of `self` and `other` overlap.
    #[must_use]
    pub fn intersects(self, other: Self) -> bool {
        self.left() < other.right()
            && self.right() > other.left()
            && self.top() < other.bottom()
            && self.bottom() > other.top()
    }
}

/// Platform window identifier (on macOS, `CGWindowID`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct WindowId(pub u32);

/// Native window stacking tier for Haru's two overlay roles.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OverlayLevel {
    /// Above the macOS menu bar (`NSStatusWindowLevel + 1`) so `Y = 0` sits flush under the notch.
    NotchHost,
    /// Floating above normal app windows (`NSFloatingWindowLevel`) while below IME candidate bars.
    FloatingAvatar,
}

/// Primary display bounds and resting notch anchor geometry.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct NotchSpec {
    /// Full bounds of the primary display in logical points.
    pub screen_bounds: Rect,
    /// Camera notch cutout rectangle, or a top-center rim fallback on non-notched displays.
    pub home_rect: Rect,
    /// Top-left Y coordinate of the usable area below the menu bar (`NSScreen.visibleFrame`).
    pub usable_top_y: f64,
    /// `true` when the primary display reports a physical camera housing inset.
    pub has_hardware_notch: bool,
}

/// Snapshot of a visible top-level application window ordered front-to-back.
#[derive(Debug, Clone, PartialEq)]
pub struct WindowSnapshot {
    /// Platform window handle identifier.
    pub id: WindowId,
    /// Owning process identifier.
    pub pid: u32,
    /// Human-readable owning application name.
    pub app_name: String,
    /// Optional reverse-DNS bundle identifier.
    pub bundle_id: Option<String>,
    /// Optional window title.
    pub title: Option<String>,
    /// Outer window bounds in top-left logical screen points.
    pub bounds: Rect,
    /// Front-to-back stacking order where `0` is the frontmost window.
    pub z_order: usize,
}

/// Visibility state of a docked target window.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OcclusionState {
    /// Window is present, on screen, and its perch rim is unobstructed.
    Visible,
    /// Another window strictly in front overlaps the perch point.
    Occluded,
    /// Window is collapsed, minimized, or parked far off screen.
    OffscreenOrMinimized,
    /// Window is no longer reported by the window server.
    Closed,
}

/// Maximum long-edge pixel size for window screenshots.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CaptureQuality {
    /// Fast default capture capped at the given long edge in pixels (typically `1120`).
    Fast(u32),
    /// On-demand high-detail capture capped at the given long edge in pixels (typically `1920`).
    Hd(u32),
}

impl CaptureQuality {
    /// Returns the maximum allowed long edge in pixels.
    #[must_use]
    pub const fn max_edge_px(self) -> u32 {
        match self {
            Self::Fast(edge) | Self::Hd(edge) => edge,
        }
    }
}

/// Perceptual fingerprint combining a 64-bit `dHash` with a `16×16` mean-luminance tile grid.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VisualFingerprint {
    /// Horizontal-gradient difference hash over a `9×8` area-averaged luminance grid.
    pub dhash64: u64,
    /// Row-major `16×16` mean-luminance grid scaled to `0..=255`.
    pub tiles_16x16: [u8; TILE_COUNT],
}

impl VisualFingerprint {
    /// Computes a perceptual fingerprint from tightly packed RGBA8 pixel data.
    ///
    /// Returns a zeroed fingerprint when `width` or `height` is `0`, or when `rgba` is shorter
    /// than `width * height * 4` bytes.
    #[must_use]
    pub fn from_rgba8(width: u32, height: u32, rgba: &[u8]) -> Self {
        let Some(expected_len) = (width as usize)
            .checked_mul(height as usize)
            .and_then(|pixels| pixels.checked_mul(4))
        else {
            return Self::zeroed();
        };
        if width == 0 || height == 0 || rgba.len() < expected_len {
            return Self::zeroed();
        }

        let tiles = sample_luminance_grid::<TILE_COUNT>(
            width as usize,
            height as usize,
            rgba,
            TILE_GRID_SIDE,
            TILE_GRID_SIDE,
        );
        let dhash_grid = sample_luminance_grid::<{ DHASH_WIDTH * DHASH_HEIGHT }>(
            width as usize,
            height as usize,
            rgba,
            DHASH_WIDTH,
            DHASH_HEIGHT,
        );
        let mut dhash64 = 0_u64;
        for row in 0..DHASH_HEIGHT {
            for col in 0..(DHASH_WIDTH - 1) {
                let idx = row * DHASH_WIDTH + col;
                if dhash_grid[idx] < dhash_grid[idx + 1] {
                    dhash64 |= 1_u64 << (row * (DHASH_WIDTH - 1) + col);
                }
            }
        }

        Self {
            dhash64,
            tiles_16x16: tiles,
        }
    }

    /// Returns the number of differing bits between two 64-bit difference hashes.
    #[must_use]
    pub const fn hamming_distance(&self, other: &Self) -> u32 {
        (self.dhash64 ^ other.dhash64).count_ones()
    }

    /// Returns the fraction of `16×16` tiles whose luminance shifted by at least `12/255`.
    #[must_use]
    pub fn changed_tile_ratio(&self, other: &Self) -> f32 {
        let changed = self
            .tiles_16x16
            .iter()
            .zip(other.tiles_16x16.iter())
            .filter(|(a, b)| a.abs_diff(**b) >= TILE_LUMINANCE_DELTA_THRESHOLD)
            .count();
        // TILE_COUNT is 256, so both counts convert to f32 without precision loss.
        #[expect(
            clippy::cast_precision_loss,
            reason = "tile count is bounded by 256, which is exact in f32"
        )]
        {
            changed as f32 / TILE_COUNT as f32
        }
    }

    /// Returns `true` when `self` and `previous` differ by at most `max_hamming` hash bits and
    /// strictly fewer than `max_changed_tile_ratio` of tiles shifted luminance by at least `12`.
    #[must_use]
    pub fn is_semantically_unchanged(
        &self,
        previous: &Self,
        max_hamming: u32,
        max_changed_tile_ratio: f32,
    ) -> bool {
        self.hamming_distance(previous) <= max_hamming
            && self.changed_tile_ratio(previous) < max_changed_tile_ratio
    }

    /// Returns an all-zero fingerprint for empty or truncated input buffers.
    const fn zeroed() -> Self {
        Self {
            dhash64: 0,
            tiles_16x16: [0; TILE_COUNT],
        }
    }
}

/// Encoded screenshot and perceptual fingerprint for a captured window.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CapturedFrame {
    /// Captured window identifier.
    pub window_id: WindowId,
    /// Output image width in pixels.
    pub width: u32,
    /// Output image height in pixels.
    pub height: u32,
    /// Perceptual fingerprint computed from the scaled RGBA frame.
    pub fingerprint: VisualFingerprint,
    /// Monotonic capture timestamp used for speculative cache TTL checks.
    pub captured_at: Instant,
    /// Encoded PNG image bytes.
    pub png_bytes: Vec<u8>,
}

/// Short-lived cache holding one speculatively captured frame.
#[derive(Debug, Clone)]
pub struct WarmFrameCache {
    ttl: Duration,
    entry: Option<CapturedFrame>,
}

impl WarmFrameCache {
    /// Creates an empty warm-frame cache with the specified freshness TTL.
    #[must_use]
    pub const fn new(ttl: Duration) -> Self {
        Self { ttl, entry: None }
    }

    /// Replaces the cached frame with `frame`.
    pub fn store(&mut self, frame: CapturedFrame) {
        self.entry = Some(frame);
    }

    /// Returns the cached frame if it belongs to `window_id` and has not expired at `now`.
    #[must_use]
    pub fn get_fresh(&self, window_id: WindowId, now: Instant) -> Option<&CapturedFrame> {
        let frame = self.entry.as_ref()?;
        if frame.window_id != window_id {
            return None;
        }
        (now.saturating_duration_since(frame.captured_at) <= self.ttl).then_some(frame)
    }

    /// Drops the cached frame.
    pub fn invalidate(&mut self) {
        self.entry = None;
    }

    /// Drops the cached frame only when it belongs to `window_id`.
    pub fn invalidate_window(&mut self, window_id: WindowId) {
        if self
            .entry
            .as_ref()
            .is_some_and(|frame| frame.window_id == window_id)
        {
            self.entry = None;
        }
    }
}

/// Errors produced by platform windowing and capture operations.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum PlatformError {
    /// The current platform does not support this operation.
    #[error("operation is unsupported on this platform")]
    UnsupportedPlatform,
    /// Screen recording permission is not currently granted.
    #[error("screen capture permission is not granted")]
    PermissionDenied,
    /// The requested window could not be found among shareable windows.
    #[error("window {0:?} was not found")]
    WindowNotFound(WindowId),
    /// Native window capture failed or timed out.
    #[error("window capture failed: {0}")]
    CaptureFailed(String),
    /// Encoding captured pixels into PNG failed.
    #[error("PNG encoding failed: {0}")]
    EncodeFailed(String),
}

/// Shared read-only byte backing for OS system UI fonts registered with the text renderer.
pub type SharedFontBlob = Arc<dyn AsRef<[u8]> + Send + Sync>;

/// Cross-platform abstraction over display notch geometry, window enumeration, and capture.
pub trait PlatformBackend: Send + Sync + 'static {
    /// Returns primary display bounds and resting notch geometry in top-left logical points.
    fn primary_notch_spec(&self) -> NotchSpec;

    /// Returns usable display bounds (excluding menu bar and Dock) for the display holding `point`.
    fn usable_screen_bounds_at(&self, point: Point) -> Rect {
        let _ = point;
        let spec = self.primary_notch_spec();
        let top_y = spec.usable_top_y.max(spec.screen_bounds.y);
        Rect::new(
            spec.screen_bounds.x,
            top_y,
            spec.screen_bounds.width,
            (spec.screen_bounds.bottom() - top_y).max(1.0),
        )
    }

    /// Configures a native overlay window to stay borderless, shadowless, and at `level`.
    fn configure_overlay_window(&self, window: WindowHandle<'_>, level: OverlayLevel);

    /// Shows or hides an overlay window without activating the application or taking key focus.
    ///
    /// Returns `true` when handled natively; callers fall back to generic window visibility APIs
    /// when `false` is returned.
    fn set_overlay_visible(&self, raw_window: WindowHandle<'_>, visible: bool) -> bool {
        let _ = (raw_window, visible);
        false
    }

    /// Updates an overlay window's native stacking tier without changing focus.
    fn set_overlay_level(&self, raw_window: WindowHandle<'_>, level: OverlayLevel) -> bool {
        let _ = (raw_window, level);
        false
    }

    /// Moves or resizes `raw_window` atomically in top-left global logical points.
    fn set_window_frame(&self, raw_window: WindowHandle<'_>, rect: Rect) -> bool {
        let _ = (raw_window, rect);
        false
    }

    /// Updates `raw_window`'s frame and executes `render_fn` inside one `CATransaction` with
    /// implicit layer actions disabled.
    fn with_sync_resize_transaction(
        &self,
        raw_window: WindowHandle<'_>,
        rect: Rect,
        render_fn: &mut dyn FnMut(),
    ) -> bool {
        let _ = (raw_window, rect, render_fn);
        false
    }

    /// Returns the current global pointer position in top-left logical screen points.
    fn cursor_position(&self) -> Point;

    /// Returns `true` when the operating system requests reduced UI motion.
    fn prefers_reduced_motion(&self) -> bool {
        false
    }

    /// Lists visible standard application windows front-to-back, excluding `exclude_pid`.
    fn list_visible_windows(&self, exclude_pid: u32) -> Vec<WindowSnapshot>;

    /// Returns `true` when `window_id` still exists (including minimized or on another Space).
    fn window_exists(&self, window_id: WindowId) -> bool {
        let _ = window_id;
        true
    }

    /// Resolves the canonical current working directory of `pid`, if accessible.
    fn resolve_process_cwd(&self, pid: u32) -> Option<PathBuf>;

    /// Loads OS system UI font files that directory-based font scanners do not discover.
    fn load_system_ui_fonts(&self) -> Vec<SharedFontBlob> {
        Vec::new()
    }

    /// Checks whether single-window capture is authorized without triggering a permission prompt.
    fn can_capture_without_prompt(&self) -> bool;

    /// Captures a single window scaled to `quality` and returns PNG bytes plus its fingerprint.
    ///
    /// # Errors
    ///
    /// Returns [`PlatformError`] when capture is unsupported, unauthorized, timed out, missing
    /// the target window, or fails PNG encoding.
    fn capture_window(
        &self,
        window_id: WindowId,
        quality: CaptureQuality,
    ) -> Result<CapturedFrame, PlatformError>;
}

/// Returns the default [`PlatformBackend`] implementation for the current operating system.
#[must_use]
pub fn default_backend() -> Arc<dyn PlatformBackend> {
    #[cfg(target_os = "macos")]
    {
        Arc::new(macos::MacosBackend::new())
    }
    #[cfg(not(target_os = "macos"))]
    {
        Arc::new(FallbackBackend::new())
    }
}

/// Area-averages RGBA8 pixel luminance into a `grid_w × grid_h` byte grid.
#[expect(
    clippy::cast_possible_truncation,
    reason = "average luminance is bounded by 0..=255 and fits in u8"
)]
fn sample_luminance_grid<const N: usize>(
    width: usize,
    height: usize,
    rgba: &[u8],
    grid_w: usize,
    grid_h: usize,
) -> [u8; N] {
    let mut out = [0_u8; N];
    let stride = width * 4;

    for gy in 0..grid_h {
        let y0 = gy * height / grid_h;
        let y1 = ((gy + 1) * height / grid_h).max(y0 + 1).min(height);

        for gx in 0..grid_w {
            let x0 = gx * width / grid_w;
            let x1 = ((gx + 1) * width / grid_w).max(x0 + 1).min(width);

            let mut lum_sum = 0_u64;
            let mut count = 0_u64;
            for y in y0..y1 {
                let row_offset = y * stride;
                for x in x0..x1 {
                    let px = row_offset + x * 4;
                    let r = u64::from(rgba[px]);
                    let g = u64::from(rgba[px + 1]);
                    let b = u64::from(rgba[px + 2]);
                    // Rec. 709 integer luma scaled to 0..=255.
                    lum_sum += (2126 * r + 7152 * g + 722 * b) / 10_000;
                    count += 1;
                }
            }

            if let Some(avg) = lum_sum.checked_div(count) {
                out[gy * grid_w + gx] = avg as u8;
            }
        }
    }

    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn solid_rgba(width: u32, height: u32, color: [u8; 4]) -> Vec<u8> {
        color
            .into_iter()
            .cycle()
            .take(width as usize * height as usize * 4)
            .collect()
    }

    fn fill_rect(rgba: &mut [u8], width: u32, x0: u32, y0: u32, w: u32, h: u32, color: [u8; 4]) {
        for y in y0..(y0 + h) {
            for x in x0..(x0 + w) {
                let idx = (y as usize * width as usize + x as usize) * 4;
                rgba[idx..idx + 4].copy_from_slice(&color);
            }
        }
    }

    #[test]
    fn blinking_caret_and_clock_tick_are_semantically_unchanged() {
        let width = 1120_u32;
        let height = 700_u32;
        let mut baseline = solid_rgba(width, height, [28, 30, 36, 255]);
        // Give the frame subtle structural bands to simulate a real editor layout.
        fill_rect(&mut baseline, width, 0, 0, 220, height, [38, 40, 48, 255]);
        fill_rect(&mut baseline, width, 0, 0, width, 32, [48, 50, 58, 255]);

        let mut blinked = baseline.clone();
        // Blink a 2x18px bright editor caret.
        fill_rect(&mut blinked, width, 460, 240, 2, 18, [255, 255, 255, 255]);
        // Tick a compact status-bar clock digit region in the top-right corner.
        fill_rect(&mut blinked, width, 1068, 8, 12, 14, [245, 245, 245, 255]);

        let fp_a = VisualFingerprint::from_rgba8(width, height, &baseline);
        let fp_b = VisualFingerprint::from_rgba8(width, height, &blinked);

        assert!(
            fp_b.is_semantically_unchanged(&fp_a, 3, 0.02),
            "caret blink + clock tick should remain unchanged (hamming={}, ratio={})",
            fp_b.hamming_distance(&fp_a),
            fp_b.changed_tile_ratio(&fp_a),
        );
    }

    #[test]
    fn modal_or_diff_triggers_semantic_change() {
        let width = 1120_u32;
        let height = 700_u32;
        let baseline = solid_rgba(width, height, [28, 30, 36, 255]);

        let mut with_modal = baseline.clone();
        fill_rect(
            &mut with_modal,
            width,
            340,
            180,
            440,
            300,
            [230, 232, 238, 255],
        );

        let fp_a = VisualFingerprint::from_rgba8(width, height, &baseline);
        let fp_b = VisualFingerprint::from_rgba8(width, height, &with_modal);

        assert!(
            !fp_b.is_semantically_unchanged(&fp_a, 3, 0.02),
            "large modal dialog must trigger semantic visual change",
        );
        assert!(fp_b.changed_tile_ratio(&fp_a) > 0.15);
    }

    #[test]
    fn zero_or_truncated_buffer_returns_zeroed_fingerprint() {
        assert_eq!(
            VisualFingerprint::from_rgba8(0, 10, &[]),
            VisualFingerprint::zeroed()
        );
        assert_eq!(
            VisualFingerprint::from_rgba8(4, 4, &[0; 10]),
            VisualFingerprint::zeroed()
        );
    }

    #[test]
    fn warm_frame_cache_enforces_window_id_and_ttl() {
        let start = Instant::now();
        let frame = CapturedFrame {
            window_id: WindowId(7),
            width: 100,
            height: 80,
            fingerprint: VisualFingerprint::zeroed(),
            captured_at: start,
            png_bytes: vec![1, 2, 3],
        };
        let mut cache = WarmFrameCache::new(Duration::from_millis(800));
        cache.store(frame);

        assert!(cache.get_fresh(WindowId(7), start).is_some());
        assert!(
            cache
                .get_fresh(WindowId(7), start + Duration::from_millis(800))
                .is_some()
        );
        assert!(
            cache
                .get_fresh(WindowId(7), start + Duration::from_millis(801))
                .is_none()
        );
        assert!(cache.get_fresh(WindowId(99), start).is_none());

        cache.invalidate_window(WindowId(99));
        assert!(cache.get_fresh(WindowId(7), start).is_some());
        cache.invalidate_window(WindowId(7));
        assert!(cache.get_fresh(WindowId(7), start).is_none());
    }

    #[test]
    fn build_captured_frame_scales_and_encodes_png() {
        let rgba = solid_rgba(2240, 1120, [40, 120, 200, 255]);
        let captured = frame::build_captured_frame(
            WindowId(42),
            2240,
            1120,
            &rgba,
            CaptureQuality::Fast(1120),
            Instant::now(),
        )
        .expect("valid RGBA8 frame must encode");

        assert_eq!(captured.width, 1120);
        assert_eq!(captured.height, 560);
        assert!(captured.png_bytes.starts_with(b"\x89PNG\r\n\x1a\n"));
    }

    #[test]
    fn fallback_backend_is_safe_and_explicit() {
        let backend = FallbackBackend::new();
        let notch = backend.primary_notch_spec();
        assert!(!notch.has_hardware_notch);
        assert_eq!(backend.list_visible_windows(0), []);
        assert!(!backend.can_capture_without_prompt());
        assert_eq!(
            backend.capture_window(WindowId(1), CaptureQuality::Fast(1120)),
            Err(PlatformError::UnsupportedPlatform),
        );
    }
}
