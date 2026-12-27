//! Pure-Rust window docking, traffic-light exclusion, and occlusion tracking.

#![forbid(unsafe_code)]

use crate::{OcclusionState, Point, Rect, WindowId, WindowSnapshot};

/// Left-side title-bar width reserved for macOS close/minimize/zoom traffic-light buttons.
pub const TRAFFIC_LIGHT_CLEARANCE_PT: f64 = 78.0;

/// Small right-edge margin keeping the perched companion clear of rounded window corners.
const RIGHT_EDGE_CLEARANCE_PT: f64 = 24.0;

/// Minimum window width considered eligible for docking (excludes small utility popups).
const MIN_DOCK_WIDTH_PT: f64 = 220.0;

/// Minimum window height considered eligible for docking (excludes small utility popups).
const MIN_DOCK_HEIGHT_PT: f64 = 120.0;

/// Vertical capture margin slightly above a window's top edge.
const TOP_EDGE_ABOVE_PT: f64 = 18.0;

/// Vertical capture depth inside a window's title bar.
const TOP_EDGE_BELOW_PT: f64 = 56.0;

/// Half-width of the top-rim footprint checked for front-to-back z-order occlusion.
const OCCLUSION_STRIP_HALF_WIDTH_PT: f64 = 12.0;

/// Height of the top-rim footprint checked for front-to-back z-order occlusion.
const OCCLUSION_STRIP_HEIGHT_PT: f64 = 12.0;

/// Absolute coordinate threshold past which a window is treated as parked off screen.
const OFFSCREEN_COORD_LIMIT_PT: f64 = 10_000.0;

/// Positive coordinate upper limit past which a window is treated as parked off screen.
const OFFSCREEN_MAX_COORD_LIMIT_PT: f64 = 30_000.0;

/// Eligible window target and clamped perch point returned while dragging Haru.
#[derive(Debug, Clone, PartialEq)]
pub struct DockCandidate {
    /// Window snapshot under the cursor.
    pub window: WindowSnapshot,
    /// Clamped logical anchor position on the window's top rim.
    pub perch_point: Point,
    /// Normalized horizontal ratio in `[0.0, 1.0]` preserved across window resizes.
    pub anchor_ratio: f64,
}

/// Persistent anchor state tracking a docked window across move and resize events.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct WindowAnchor {
    /// Docked window identifier.
    pub window_id: WindowId,
    /// Owning process identifier.
    pub pid: u32,
    /// Normalized horizontal perch ratio along the window width in `[0.0, 1.0]`.
    pub anchor_ratio: f64,
    /// Last observed outer window bounds in top-left logical points.
    pub last_bounds: Rect,
}

/// Re-evaluated visibility and top-rim position for a docked [`WindowAnchor`].
#[derive(Debug, Clone, PartialEq)]
pub struct AnchorTrackUpdate {
    /// Current occlusion or lifecycle state of the target window.
    pub state: OcclusionState,
    /// Updated perch position derived from the latest bounds (or `last_bounds` if closed).
    pub perch_point: Point,
    /// Latest window snapshot when still reported by the window server.
    pub window: Option<WindowSnapshot>,
}

/// Finds the frontmost eligible window whose top docking band contains `cursor`.
///
/// Windows smaller than `220×120` pt are ignored as utility popups. If a larger foreground window
/// covers `cursor` below its own docking band, docking returns `None` rather than piercing
/// through to a window behind it.
#[must_use]
pub fn find_dock_candidate(cursor: Point, windows: &[WindowSnapshot]) -> Option<DockCandidate> {
    if !cursor.is_finite() {
        return None;
    }

    let mut ordered: Vec<&WindowSnapshot> = windows.iter().collect();
    ordered.sort_by_key(|window| window.z_order);

    for window in ordered {
        let bounds = window.bounds;
        if !bounds.is_finite()
            || bounds.width < MIN_DOCK_WIDTH_PT
            || bounds.height < MIN_DOCK_HEIGHT_PT
        {
            continue;
        }

        let in_horizontal = cursor.x >= bounds.left() && cursor.x <= bounds.right();
        let in_top_band = cursor.y >= bounds.top() - TOP_EDGE_ABOVE_PT
            && cursor.y <= bounds.top() + TOP_EDGE_BELOW_PT;

        if in_horizontal && in_top_band {
            let perch_x = clamp_perch_x(bounds, cursor.x);
            let anchor_ratio = ((perch_x - bounds.left()) / bounds.width).clamp(0.0, 1.0);
            return Some(DockCandidate {
                window: window.clone(),
                perch_point: Point::new(perch_x, bounds.top()),
                anchor_ratio,
            });
        }

        if bounds.contains(cursor) {
            return None;
        }
    }

    None
}

/// Returns `true` when any visible window above `target_z_order` intersects the `24×12pt`
/// top-rim perch strip at `perch_point`.
#[must_use]
pub fn is_perch_occluded(
    target_id: WindowId,
    target_z_order: usize,
    perch_point: Point,
    windows: &[WindowSnapshot],
) -> bool {
    let perch_strip = Rect::new(
        perch_point.x - OCCLUSION_STRIP_HALF_WIDTH_PT,
        perch_point.y,
        OCCLUSION_STRIP_HALF_WIDTH_PT * 2.0,
        OCCLUSION_STRIP_HEIGHT_PT,
    );
    windows.iter().any(|other| {
        other.id != target_id
            && other.z_order < target_z_order
            && other.bounds.is_finite()
            && other.bounds.width >= 1.0
            && other.bounds.height >= 1.0
            && other.bounds.intersects(perch_strip)
    })
}

/// Updates `anchor` against the latest front-to-back window snapshots and reports occlusion.
#[must_use]
pub fn evaluate_anchored_window(
    anchor: &mut WindowAnchor,
    windows: &[WindowSnapshot],
) -> AnchorTrackUpdate {
    let Some(target) = windows.iter().find(|window| window.id == anchor.window_id) else {
        return AnchorTrackUpdate {
            state: OcclusionState::Closed,
            perch_point: perch_from_ratio(anchor.last_bounds, anchor.anchor_ratio),
            window: None,
        };
    };

    let bounds = target.bounds;
    anchor.last_bounds = bounds;
    let perch_point = perch_from_ratio(bounds, anchor.anchor_ratio);

    if is_offscreen_or_minimized(bounds) {
        return AnchorTrackUpdate {
            state: OcclusionState::OffscreenOrMinimized,
            perch_point,
            window: Some(target.clone()),
        };
    }

    let occluded = is_perch_occluded(target.id, target.z_order, perch_point, windows);

    AnchorTrackUpdate {
        state: if occluded {
            OcclusionState::Occluded
        } else {
            OcclusionState::Visible
        },
        perch_point,
        window: Some(target.clone()),
    }
}

/// Clamps an anchor x coordinate past the macOS traffic lights and rounded right window corner.
fn clamp_perch_x(bounds: Rect, raw_x: f64) -> f64 {
    if bounds.width < TRAFFIC_LIGHT_CLEARANCE_PT {
        return bounds.center().x;
    }
    let min_x = bounds.left() + TRAFFIC_LIGHT_CLEARANCE_PT;
    let max_x = (bounds.right() - RIGHT_EDGE_CLEARANCE_PT).max(min_x);
    raw_x.clamp(min_x, max_x)
}

/// Projects `anchor_ratio` onto `bounds.top()` while preserving traffic-light clearance.
fn perch_from_ratio(bounds: Rect, anchor_ratio: f64) -> Point {
    let raw_x = bounds
        .width
        .mul_add(anchor_ratio.clamp(0.0, 1.0), bounds.left());
    Point::new(clamp_perch_x(bounds, raw_x), bounds.top())
}

/// Returns `true` when window bounds represent a collapsed, minimized, or off-screen window.
fn is_offscreen_or_minimized(bounds: Rect) -> bool {
    !bounds.is_finite()
        || bounds.width <= 1.0
        || bounds.height <= 1.0
        || bounds.x <= -OFFSCREEN_COORD_LIMIT_PT
        || bounds.y <= -OFFSCREEN_COORD_LIMIT_PT
        || bounds.x >= OFFSCREEN_MAX_COORD_LIMIT_PT
        || bounds.y >= OFFSCREEN_MAX_COORD_LIMIT_PT
}

#[cfg(test)]
mod tests {
    use super::*;

    fn window(id: u32, bounds: Rect, z_order: usize) -> WindowSnapshot {
        WindowSnapshot {
            id: WindowId(id),
            pid: 1000 + id,
            app_name: "Editor".to_owned(),
            bundle_id: Some("com.example.editor".to_owned()),
            title: Some("lib.rs".to_owned()),
            bounds,
            z_order,
        }
    }

    #[test]
    fn find_dock_candidate_clamps_past_traffic_lights() {
        let win = window(1, Rect::new(100.0, 80.0, 800.0, 600.0), 0);
        let candidate = find_dock_candidate(Point::new(112.0, 92.0), &[win])
            .expect("cursor over title bar should dock");

        assert_eq!(candidate.window.id, WindowId(1));
        assert!((candidate.perch_point.x - (100.0 + TRAFFIC_LIGHT_CLEARANCE_PT)).abs() < 1e-6);
        assert!((candidate.perch_point.y - 80.0).abs() < 1e-6);
    }

    #[test]
    fn find_dock_candidate_ignores_utility_popups() {
        let popup = window(1, Rect::new(100.0, 80.0, 180.0, 90.0), 0);
        assert!(find_dock_candidate(Point::new(150.0, 90.0), &[popup]).is_none());

        let main = window(2, Rect::new(80.0, 70.0, 900.0, 600.0), 1);
        let popup_over_main = window(3, Rect::new(120.0, 75.0, 200.0, 100.0), 0);
        let candidate = find_dock_candidate(Point::new(220.0, 85.0), &[main, popup_over_main])
            .expect("popup under 220x120 should not block docking to the main window");
        assert_eq!(candidate.window.id, WindowId(2));
    }

    #[test]
    fn find_dock_candidate_does_not_pierce_foreground_window_body() {
        let front = window(1, Rect::new(50.0, 0.0, 700.0, 500.0), 0);
        let back = window(2, Rect::new(50.0, 200.0, 700.0, 500.0), 1);
        assert!(find_dock_candidate(Point::new(300.0, 210.0), &[back, front]).is_none());
    }

    #[test]
    fn evaluate_anchored_window_tracks_move_and_resize() {
        let mut anchor = WindowAnchor {
            window_id: WindowId(10),
            pid: 1010,
            anchor_ratio: 0.5,
            last_bounds: Rect::new(100.0, 100.0, 800.0, 500.0),
        };

        let moved_resized = window(10, Rect::new(240.0, 160.0, 1000.0, 620.0), 0);
        let update = evaluate_anchored_window(&mut anchor, &[moved_resized]);

        assert_eq!(update.state, OcclusionState::Visible);
        assert!((update.perch_point.x - 740.0).abs() < 1e-6);
        assert!((update.perch_point.y - 160.0).abs() < 1e-6);
        assert_eq!(anchor.last_bounds, Rect::new(240.0, 160.0, 1000.0, 620.0));
    }

    #[test]
    fn evaluate_anchored_window_detects_occlusion_minimized_and_closed() {
        let mut anchor = WindowAnchor {
            window_id: WindowId(10),
            pid: 1010,
            anchor_ratio: 0.5,
            last_bounds: Rect::new(100.0, 100.0, 800.0, 500.0),
        };

        let target = window(10, Rect::new(100.0, 100.0, 800.0, 500.0), 1);
        let cover = window(20, Rect::new(400.0, 60.0, 300.0, 240.0), 0);
        let occluded = evaluate_anchored_window(&mut anchor, &[cover, target]);
        assert_eq!(occluded.state, OcclusionState::Occluded);

        let adjacent_above = window(21, Rect::new(100.0, 0.0, 800.0, 100.0), 0);
        let target_below = window(10, Rect::new(100.0, 100.0, 800.0, 500.0), 1);
        let visible = evaluate_anchored_window(&mut anchor, &[adjacent_above, target_below]);
        assert_eq!(visible.state, OcclusionState::Visible);

        let minimized = window(10, Rect::new(-12_000.0, -12_000.0, 800.0, 500.0), 0);
        assert_eq!(
            evaluate_anchored_window(&mut anchor, &[minimized]).state,
            OcclusionState::OffscreenOrMinimized,
        );

        assert_eq!(
            evaluate_anchored_window(&mut anchor, &[]).state,
            OcclusionState::Closed,
        );
    }
}
