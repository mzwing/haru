//! Display geometry and hardware camera-notch detection using `NSScreen`.

use objc2::MainThreadMarker;
use objc2_app_kit::NSScreen;
use objc2_core_graphics::{CGDisplayBounds, CGMainDisplayID};
use objc2_foundation::NSRect;

use crate::{NotchSpec, Point, Rect};

/// Width of the fallback top-center resting anchor on displays without a hardware notch.
const FALLBACK_HOME_WIDTH_PT: f64 = 160.0;

/// Height of the fallback top-center resting anchor on displays without a hardware notch.
const FALLBACK_HOME_HEIGHT_PT: f64 = 24.0;

/// Default display dimensions if `AppKit` is queried before displays are available.
const DEFAULT_WIDTH_PT: f64 = 1440.0;
const DEFAULT_HEIGHT_PT: f64 = 900.0;

/// Returns the primary display height in logical points for AppKit-to-top-left Y flipping.
pub(crate) fn primary_screen_height() -> f64 {
    if let Some(mtm) = MainThreadMarker::new()
        && let Some(primary) = NSScreen::screens(mtm).firstObject()
    {
        return primary.frame().size.height;
    }
    CGDisplayBounds(CGMainDisplayID()).size.height
}

/// Converts an `AppKit` bottom-left screen rectangle into top-left global logical coordinates.
pub(crate) fn appkit_rect_to_top_left(rect: NSRect, primary_height: f64) -> Rect {
    Rect::new(
        rect.origin.x,
        primary_height - (rect.origin.y + rect.size.height),
        rect.size.width,
        rect.size.height,
    )
}

/// Converts a top-left global logical rectangle into `AppKit` bottom-left screen coordinates.
pub(crate) fn top_left_to_appkit_rect(rect: Rect, primary_height: f64) -> NSRect {
    NSRect::new(
        objc2_foundation::NSPoint::new(rect.x, primary_height - (rect.y + rect.height)),
        objc2_foundation::NSSize::new(rect.width, rect.height),
    )
}

/// Returns the usable bounds (excluding menu bar and Dock) of the display containing `point`.
#[must_use]
pub fn usable_screen_bounds_at(point: Point) -> Rect {
    if let Some(mtm) = MainThreadMarker::new() {
        let screens = NSScreen::screens(mtm);
        if let Some(primary) = screens.firstObject() {
            let primary_height = primary.frame().size.height;
            for screen in &screens {
                let bounds = appkit_rect_to_top_left(screen.frame(), primary_height);
                if bounds.contains(point) {
                    return appkit_rect_to_top_left(screen.visibleFrame(), primary_height);
                }
            }
        }
    }
    let spec = primary_notch_spec();
    let top_y = spec.usable_top_y.max(spec.screen_bounds.y);
    Rect::new(
        spec.screen_bounds.x,
        top_y,
        spec.screen_bounds.width,
        (spec.screen_bounds.bottom() - top_y).max(1.0),
    )
}

/// Queries the primary display's full bounds and hardware notch (or top-center rim fallback).
#[must_use]
pub fn primary_notch_spec() -> NotchSpec {
    if let Some(mtm) = MainThreadMarker::new()
        && let Some(primary) = NSScreen::screens(mtm).firstObject()
    {
        let frame = primary.frame();
        let primary_height = frame.size.height;
        let screen_bounds = appkit_rect_to_top_left(frame, primary_height);
        let visible_top = appkit_rect_to_top_left(primary.visibleFrame(), primary_height).top();
        let safe_top = primary.safeAreaInsets().top;

        if safe_top > 0.0 {
            let left_aux = primary.auxiliaryTopLeftArea();
            let right_aux = primary.auxiliaryTopRightArea();
            if left_aux.size.width > 0.0 && right_aux.size.width > 0.0 {
                let left_edge = left_aux.origin.x + left_aux.size.width;
                let right_edge = right_aux.origin.x;
                let width = (right_edge - left_edge).max(0.0);
                if width > 0.0 {
                    let home_rect = Rect::new(left_edge, screen_bounds.top(), width, safe_top);
                    return NotchSpec {
                        screen_bounds,
                        home_rect,
                        usable_top_y: visible_top.max(home_rect.bottom()),
                        has_hardware_notch: true,
                    };
                }
            }
            let home_rect = fallback_home_rect(screen_bounds, safe_top);
            return NotchSpec {
                screen_bounds,
                home_rect,
                usable_top_y: visible_top.max(home_rect.bottom()),
                has_hardware_notch: true,
            };
        }

        let home_rect = fallback_home_rect(screen_bounds, FALLBACK_HOME_HEIGHT_PT);
        return NotchSpec {
            screen_bounds,
            home_rect,
            usable_top_y: visible_top.max(home_rect.bottom()),
            has_hardware_notch: false,
        };
    }

    let bounds = CGDisplayBounds(CGMainDisplayID());
    let screen_bounds = if bounds.size.width > 0.0 && bounds.size.height > 0.0 {
        Rect::new(0.0, 0.0, bounds.size.width, bounds.size.height)
    } else {
        Rect::new(0.0, 0.0, DEFAULT_WIDTH_PT, DEFAULT_HEIGHT_PT)
    };
    let home_rect = fallback_home_rect(screen_bounds, FALLBACK_HOME_HEIGHT_PT);
    NotchSpec {
        screen_bounds,
        home_rect,
        usable_top_y: home_rect.bottom(),
        has_hardware_notch: false,
    }
}

/// Builds a centered top-rim resting rectangle for displays without a hardware notch.
fn fallback_home_rect(screen_bounds: Rect, height: f64) -> Rect {
    Rect::new(
        (screen_bounds.width - FALLBACK_HOME_WIDTH_PT).mul_add(0.5, screen_bounds.x),
        screen_bounds.top(),
        FALLBACK_HOME_WIDTH_PT,
        height,
    )
}
