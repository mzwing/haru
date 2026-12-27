//! Demand-driven spatial state machine, stage envelopes, and click-through hit rects.

use crate::physics::spring::{Spring1D, Spring2D, SpringParams};

/// Default pull distance in logical points required to detach Haru from the notch.
pub const DEFAULT_DETACH_DISTANCE_PT: f64 = 96.0;

/// Radial pull deadzone in logical points before a click becomes a notch pull.
pub const NOTCH_PULL_DEADZONE_PT: f64 = 12.0;

/// Maximum visual displacement multiplier allowed during `tanh` pull resistance before snapping.
const MAX_PULL_VISUAL_MULTIPLIER: f64 = 0.86;

/// Progressive drag-to-visual gain giving tactile meniscus holdback during notch pulls.
const PULL_RESISTANCE_GAIN: f64 = 0.80;

/// Extra menu-bar headroom included above `active_display_bounds` during free drag and return.
const FREE_DRAG_TOP_HEADROOM_PT: f64 = 48.0;

/// Horizontal clearance outside a hardware notch bezel before upward menu-bar travel unlocks.
const BEZEL_SIDE_CLEARANCE_PT: f64 = 14.0;

/// Width of the resting notch tab hit box in logical points.
const NOTCH_HOST_HIT_WIDTH_PT: f64 = 76.0;

/// Height of the resting notch tab hit box in logical points.
const NOTCH_HOST_HIT_HEIGHT_PT: f64 = 34.0;

/// Width of the detached free-drag cat hit box in logical points.
const FREE_CAT_HIT_WIDTH_PT: f64 = 42.0;

/// Height of the detached free-drag cat hit box in logical points.
const FREE_CAT_HIT_HEIGHT_PT: f64 = 34.0;

/// Width of the collapsed perched cat tab hit box in logical points.
const PERCH_TAB_HIT_WIDTH_PT: f64 = 56.0;

/// Full outer width of the morphed single-line rim bar in logical points.
const PERCH_BAR_WIDTH_PT: f64 = 316.0;

/// Full outer height of the morphed single-line rim bar in logical points.
const PERCH_BAR_HEIGHT_PT: f64 = 34.0;

/// Left-side title-bar clearance keeping the morphed bar past macOS traffic lights.
const BAR_LEFT_CLEARANCE_PT: f64 = 84.0;

/// Right-side clearance keeping the morphed bar away from rounded window corners.
const BAR_RIGHT_CLEARANCE_PT: f64 = 24.0;

/// Vertical offset of the perched stage top edge above a floating window's top rim.
const PERCH_STAGE_ABOVE_RIM_PT: f64 = 48.0;

/// Half-width around the notch center where dropping returns Haru home.
const NOTCH_RETURN_HALF_WIDTH_PT: f64 = 38.0;

/// Vertical capture distance below the notch bottom where dropping returns Haru home.
const NOTCH_RETURN_BELOW_PT: f64 = 18.0;

/// Horizontal half-clearance keeping a top-flush perched Avatar clear of the Notch Host tab.
const NOTCH_PERCH_CLEARANCE_HALF_WIDTH_PT: f64 = 68.0;

/// Stable resting notch-host overlay window width in logical points.
const NOTCH_REST_STAGE_WIDTH_PT: f64 = 96.0;

/// Depth below `home_rect.bottom()` included in the resting notch-host envelope.
const NOTCH_REST_BELOW_ANCHOR_PT: f64 = 26.0;

/// Width enclosing the Notch Host Settings/Status popover card (`w-[314px]` + wrapper padding).
const NOTCH_POPOVER_STAGE_WIDTH_PT: f64 = 340.0;

/// Minimum notch-host overlay window width while pulling in logical points.
const NOTCH_HOST_STAGE_WIDTH_PT: f64 = 480.0;

/// Minimum notch-host overlay window height while pulling in logical points.
const NOTCH_HOST_STAGE_HEIGHT_PT: f64 = 240.0;

/// Stable notch-host overlay window height while the Settings/Status popover is open.
const NOTCH_HOST_POPOVER_STAGE_HEIGHT_PT: f64 = 512.0;

/// Hit-test width enclosing the Settings/Status popover card.
const NOTCH_POPOVER_HIT_WIDTH_PT: f64 = 324.0;

/// Default hit-test height enclosing the Notch popover card before dynamic measurement.
const DEFAULT_NOTCH_POPOVER_HIT_HEIGHT_PT: f64 = 340.0;

/// Default hit-test height enclosing the Avatar status menu before dynamic measurement.
const DEFAULT_MENU_HIT_HEIGHT_PT: f64 = 260.0;

/// Vertical gap below `home_rect.bottom()` where the Notch popover card begins.
const NOTCH_POPOVER_TOP_OFFSET_PT: f64 = 24.0;

/// Compact Avatar overlay width used for hidden, free drag, return, and idle/working perch states.
const AVATAR_COMPACT_WIDTH_PT: f64 = 96.0;

/// Compact Avatar overlay height used for hidden, free drag, return, and idle/working perch states.
const AVATAR_COMPACT_HEIGHT_PT: f64 = 72.0;

/// Half-width enclosing the morphed `316×34` rim bar and its `344px` popover container.
const PERCH_EXPANDED_HALF_WIDTH_PT: f64 = 178.0;

/// Maximum accepted pull-out detach distance in logical points.
const MAX_DETACH_DISTANCE_PT: f64 = 512.0;

/// Duration of the happy `◠ ◠` smile and floating heart triggered on pat, pinch-off, or absorb.
const HAPPY_SQUINT_SECS: f64 = 1.35;

/// Vertical offset below `rest_center` where the Avatar hands off cleanly inside `usable_top_y`.
const ABSORB_HANDOFF_OFFSET_Y_PT: f64 = 12.0;

/// Distance from the handoff point at which the returning Avatar transfers momentum to `NotchHost`.
const ABSORB_HANDOFF_RADIUS_PT: f64 = 14.0;

/// Horizontal half-extent around `rest_center` where free-drag merge resistance engages.
const MERGE_FIELD_HALF_WIDTH_PT: f64 = 50.0;

/// Vertical extent below `rest_center` where free-drag merge resistance engages.
const MERGE_FIELD_BELOW_PT: f64 = 22.0;

/// Maximum outward displacement cushion resisting a free-drag Avatar pressed into the notch lip.
const MERGE_CUSHION_MAX_PT: f64 = 11.5;

/// Minimum offset from `rest_center` so dead-center drops still show viscous meniscus draw-in.
const MIN_ABSORB_START_OFFSET_PT: f64 = 12.5;

/// Approach radius where the permanent Notch Host gently dips to catch a returning Avatar Cat.
const ANTICIPATE_RETURN_RADIUS_PT: f64 = 115.0;

/// Active hit width for the permission pill stack extruded beneath the perched cat.
const PERMISSION_HIT_WIDTH_PT: f64 = 336.0;

/// Active hit height for the permission pill stack extruded beneath the perched cat.
const PERMISSION_HIT_HEIGHT_PT: f64 = 320.0;

/// Active hit width for the compact reply card.
const REPLY_HIT_WIDTH_PT: f64 = 336.0;

/// Active hit height for the compact reply card.
const REPLY_HIT_HEIGHT_PT: f64 = 196.0;

/// Active hit width for the compact right-click status menu.
const MENU_HIT_WIDTH_PT: f64 = 236.0;

/// Logical 2D screen point with top-left display origin.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Point2 {
    /// Horizontal position in logical points.
    pub x: f64,
    /// Vertical position in logical points.
    pub y: f64,
}

impl Point2 {
    /// Constructs a new point from logical coordinates.
    #[must_use]
    pub const fn new(x: f64, y: f64) -> Self {
        Self { x, y }
    }

    /// Returns the Euclidean distance to `other`.
    #[must_use]
    pub fn distance_to(self, other: Self) -> f64 {
        (self.x - other.x).hypot(self.y - other.y)
    }
}

/// Logical 2D rectangle with top-left display origin.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Rect2 {
    /// Left edge in logical points.
    pub x: f64,
    /// Top edge in logical points.
    pub y: f64,
    /// Width in logical points.
    pub width: f64,
    /// Height in logical points.
    pub height: f64,
}

impl Rect2 {
    /// Constructs a new rectangle.
    #[must_use]
    pub const fn new(x: f64, y: f64, width: f64, height: f64) -> Self {
        Self {
            x,
            y,
            width,
            height,
        }
    }

    /// Returns the horizontal center coordinate.
    #[must_use]
    pub const fn center_x(self) -> f64 {
        self.width.mul_add(0.5, self.x)
    }

    /// Returns the right edge coordinate.
    #[must_use]
    pub const fn right(self) -> f64 {
        self.x + self.width
    }

    /// Returns the bottom edge coordinate.
    #[must_use]
    pub const fn bottom(self) -> f64 {
        self.y + self.height
    }

    /// Returns `true` when `point` falls inside this rectangle.
    #[must_use]
    pub fn contains(self, point: Point2) -> bool {
        point.x >= self.x
            && point.x <= self.x + self.width
            && point.y >= self.y
            && point.y <= self.bottom()
    }
}

/// Primary display and hardware notch geometry used by the state machine.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct NotchGeometry {
    /// Full display bounds in logical points.
    pub screen_bounds: Rect2,
    /// Notch or top-center menu-bar rim anchor rect in logical points.
    pub home_rect: Rect2,
    /// Top-left Y coordinate of the usable area below the menu bar (`NSScreen.visibleFrame`).
    pub usable_top_y: f64,
    /// Whether the display has a physical camera housing cutout.
    pub has_hardware_notch: bool,
}

impl NotchGeometry {
    /// Returns the rest center coordinate of Haru tucked flush beneath the notch rim.
    #[must_use]
    pub const fn rest_center(self) -> Point2 {
        Point2::new(self.home_rect.center_x(), self.home_rect.bottom() + 9.0)
    }

    /// Returns `true` when `point` lies inside the physical camera housing cutout.
    #[must_use]
    pub fn contains_hardware_bezel(self, point: Point2) -> bool {
        self.has_hardware_notch && self.home_rect.contains(point)
    }

    /// Nudges a top-flush perched anchor horizontally past the resting Notch Host hit rect while
    /// preserving window title-bar clearance; floating windows below the notch stay untouched.
    #[must_use]
    pub fn avoid_notch_tab_overlap(
        self,
        perch_point: Point2,
        window_bounds: Rect2,
        active_display_bounds: Rect2,
    ) -> Point2 {
        if !self.screen_bounds.contains(perch_point) {
            return perch_point;
        }
        let above_rim = perch_point.y >= active_display_bounds.y + PERCH_STAGE_ABOVE_RIM_PT;
        let (perch_top, perch_bottom) = if above_rim {
            (perch_point.y - 29.0, perch_point.y + 5.0)
        } else {
            (perch_point.y - 5.0, perch_point.y + 29.0)
        };
        let rest = self.rest_center();
        let notch_top = NOTCH_HOST_HIT_HEIGHT_PT.mul_add(-0.5, rest.y);
        let notch_bottom = NOTCH_HOST_HIT_HEIGHT_PT.mul_add(0.5, rest.y);
        if perch_bottom <= notch_top || perch_top >= notch_bottom {
            return perch_point;
        }
        if (perch_point.x - rest.x).abs() >= NOTCH_PERCH_CLEARANCE_HALF_WIDTH_PT {
            return perch_point;
        }
        if window_bounds.width < 78.0 {
            return perch_point;
        }
        let min_x = window_bounds.x + 78.0;
        let max_x = (window_bounds.right() - 24.0).max(min_x);
        let chosen_x = choose_non_overlapping_x(
            perch_point.x,
            rest.x,
            NOTCH_PERCH_CLEARANCE_HALF_WIDTH_PT,
            min_x,
            max_x,
        );
        Point2::new(chosen_x, perch_point.y)
    }

    /// Keeps a pulled or dragged cat center inside the active display top and outside the primary
    /// physical camera cutout while unlocking menu-bar travel once clear of the notch sides.
    #[must_use]
    pub fn clamp_cat_center_outside_bezel(
        self,
        target: Point2,
        stretch: f64,
        active_display_bounds: Rect2,
    ) -> Point2 {
        let probe = Point2::new(
            active_display_bounds.center_x(),
            active_display_bounds.y + 1.0,
        );
        let on_primary = self.screen_bounds.contains(probe);
        if !on_primary {
            let min_y = active_display_bounds.y - FREE_DRAG_TOP_HEADROOM_PT + 14.0;
            return Point2::new(target.x, target.y.max(min_y));
        }
        let screen_min_y = self.screen_bounds.y + 14.0;
        if !self.has_hardware_notch {
            return Point2::new(target.x, target.y.max(screen_min_y));
        }
        let in_left = target.x - (self.home_rect.x - BEZEL_SIDE_CLEARANCE_PT);
        let in_right = (self.home_rect.right() + BEZEL_SIDE_CLEARANCE_PT) - target.x;
        let u = (in_left.min(in_right) / BEZEL_SIDE_CLEARANCE_PT).clamp(0.0, 1.0);
        let bezel_t = u * u * 2.0_f64.mul_add(-u, 3.0);
        let rest_y = self.rest_center().y;
        let bezel_floor_y =
            (self.home_rect.bottom() + 13.0 - rest_y).mul_add(stretch.clamp(0.0, 1.0), rest_y);
        let min_y = (bezel_floor_y - screen_min_y).mul_add(bezel_t, screen_min_y);
        Point2::new(target.x, target.y.max(min_y))
    }

    /// Projects an integrated spring position outside the physical camera cutout and clears any
    /// velocity component directed back into the bezel.
    fn clamp_spring_outside_bezel(
        self,
        spring: &mut Spring2D,
        stretch: f64,
        active_display_bounds: Rect2,
    ) {
        let (px, py) = spring.value();
        let clamped = self.clamp_cat_center_outside_bezel(
            Point2::new(px, py),
            stretch,
            active_display_bounds,
        );
        if clamped.y > py {
            let (vx, vy) = spring.velocity();
            spring.set_state(clamped.x, clamped.y, vx, vy.max(0.0));
        }
    }
}

fn choose_non_overlapping_x(
    raw_x: f64,
    center_x: f64,
    clearance: f64,
    min_x: f64,
    max_x: f64,
) -> f64 {
    let left_candidate = center_x - clearance;
    let right_candidate = center_x + clearance;
    let (preferred, fallback) = if raw_x < center_x {
        (left_candidate, right_candidate)
    } else {
        (right_candidate, left_candidate)
    };
    if preferred >= min_x && preferred <= max_x {
        preferred
    } else if fallback >= min_x && fallback <= max_x {
        fallback
    } else if (min_x - center_x).abs() >= (max_x - center_x).abs() {
        min_x
    } else {
        max_x
    }
}

/// Computes smooth full-screen gaze offset in `[-1.0, 1.0]` without freezing at short range.
#[must_use]
pub fn compute_screen_gaze(origin: Point2, cursor: Point2) -> Point2 {
    let dx = cursor.x - origin.x;
    let dy = cursor.y - origin.y;
    let dist = dx.hypot(dy);
    if dist <= f64::EPSILON {
        return Point2::new(0.0, 0.0);
    }
    let mag = (dist / 420.0).tanh();
    Point2::new((dx / dist) * mag, (dy / dist) * mag)
}

/// Lifecycle state of the permanent Notch Host anchored beneath the camera notch.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NotchHostMode {
    /// Quietly resting flush beneath the notch while tracking the global cursor.
    Rest,
    /// Stretching a coral ferrofluid droplet downward toward pinch-off.
    Pulling,
    /// Snapping back flush into the notch after a pat release or avatar pinch-off.
    SnapBack,
    /// Catching and absorbing a returning Avatar Cat droplet into the notch lip.
    Absorbing,
}

/// Position and velocity handed off when a returning Avatar Cat merges into the Notch Host.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AbsorbHandoff {
    /// World-space center of the returning Avatar droplet at handoff.
    pub center: Point2,
    /// Velocity in logical points per second at handoff.
    pub velocity: (f64, f64),
}

/// Initial position and velocity handed off when a pull pinches off a new Avatar Cat.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PinchOffSpawn {
    /// World-space center of the detached droplet at pinch-off.
    pub center: Point2,
    /// Velocity in logical points per second at pinch-off.
    pub velocity: (f64, f64),
}

/// Immutable per-frame snapshot produced by [`NotchHostMachine`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct NotchHostSnapshot {
    /// Active Notch Host mode.
    pub mode: NotchHostMode,
    /// Whether the anchored Status/Settings popover is logically open.
    pub popover_open: bool,
    /// Popover reveal progress in `[0.0, 1.0]` during enter/exit transitions.
    pub popover_reveal: f64,
    /// Screen-space overlay window bounds for the Notch Host.
    pub stage_envelope: Rect2,
    /// Screen-space center of the stretched droplet (equals rest center when quiet).
    pub droplet_center: Point2,
    /// Notch rim attachment coordinate.
    pub bridge_anchor: Point2,
    /// Normalized ferrofluid stretch ratio in `[0.0, 1.0]`.
    pub stretch_ratio: f64,
    /// Full-screen normalized gaze offset in `[-1.0, 1.0]`.
    pub gaze_offset: Point2,
    /// Continuous happy smile blend in `[0.0, 1.0]`.
    pub happy_morph: f64,
    /// Floating coral heart animation progress in `[0.0, 1.0]`.
    pub heart_progress: f64,
    /// Whether the Notch Host eyes are predominantly smiling.
    pub happy_eyes: bool,
    /// Whether animation frames are still required.
    pub animating: bool,
}

/// Physics and hit-test state machine for the permanent Notch Host.
#[derive(Debug, Clone, Copy)]
pub struct NotchHostMachine {
    geometry: NotchGeometry,
    detach_distance_pt: f64,
    mode: NotchHostMode,
    popover_open: bool,
    popover_reveal: Spring1D,
    popover_hit_height_pt: f64,
    reduced_motion: bool,
    droplet_pos: Spring2D,
    stretch: Spring1D,
    cursor: Point2,
    pull_origin: Point2,
    happy_timer_secs: f64,
    happy_total_secs: f64,
    happy_blend: Spring1D,
    pending_absorb_smile: bool,
}

impl NotchHostMachine {
    const fn clamp_detach_distance_pt(detach_distance_pt: f64) -> f64 {
        if detach_distance_pt.is_finite() && detach_distance_pt >= 24.0 {
            detach_distance_pt.min(MAX_DETACH_DISTANCE_PT)
        } else {
            DEFAULT_DETACH_DISTANCE_PT
        }
    }

    /// Constructs a resting Notch Host anchored to `geometry`.
    #[must_use]
    pub const fn new(geometry: NotchGeometry, detach_distance_pt: f64) -> Self {
        let rest = geometry.rest_center();
        let threshold = Self::clamp_detach_distance_pt(detach_distance_pt);
        Self {
            geometry,
            detach_distance_pt: threshold,
            mode: NotchHostMode::Rest,
            popover_open: false,
            popover_reveal: Spring1D::new(0.0, SpringParams::POPOVER_ENTER),
            popover_hit_height_pt: DEFAULT_NOTCH_POPOVER_HIT_HEIGHT_PT,
            reduced_motion: false,
            droplet_pos: Spring2D::new(rest.x, rest.y, SpringParams::NOTCH_SNAP),
            stretch: Spring1D::new(0.0, SpringParams::NOTCH_SNAP),
            cursor: rest,
            pull_origin: rest,
            happy_timer_secs: 0.0,
            happy_total_secs: HAPPY_SQUINT_SECS,
            happy_blend: Spring1D::new(0.0, SpringParams::HAPPY_ENTER),
            pending_absorb_smile: false,
        }
    }

    /// Returns the display notch geometry.
    #[must_use]
    pub const fn geometry(&self) -> NotchGeometry {
        self.geometry
    }

    /// Updates the display notch geometry after display reconfiguration.
    pub fn set_geometry(&mut self, geometry: NotchGeometry) {
        self.geometry = geometry;
        if self.mode == NotchHostMode::Rest && self.stretch.is_settled() {
            let rest = geometry.rest_center();
            self.droplet_pos.snap_to(rest.x, rest.y);
            self.cursor = rest;
        }
    }

    /// Returns the current Notch Host mode.
    #[must_use]
    pub const fn mode(&self) -> NotchHostMode {
        self.mode
    }

    /// Returns whether the Status/Settings popover is logically open.
    #[must_use]
    pub const fn popover_open(&self) -> bool {
        self.popover_open
    }

    /// Returns whether the popover is open or still playing its exit animation.
    #[must_use]
    pub const fn popover_visible(&self) -> bool {
        self.popover_open || self.popover_reveal.value() > 0.01
    }

    /// Returns the current popover reveal progress in `[0.0, 1.0]`.
    #[must_use]
    pub const fn popover_reveal(&self) -> f64 {
        self.popover_reveal.value().clamp(0.0, 1.0)
    }

    /// Updates the exact hit-test height of the active popover card.
    pub const fn set_popover_hit_height(&mut self, height_pt: f64) {
        self.popover_hit_height_pt = height_pt.clamp(160.0, 464.0);
    }

    /// Updates the pull distance required to pinch off a new Avatar Cat.
    pub const fn set_detach_distance_pt(&mut self, detach_distance_pt: f64) {
        self.detach_distance_pt = Self::clamp_detach_distance_pt(detach_distance_pt);
    }

    /// Updates whether reduced motion is active.
    pub const fn set_reduced_motion(&mut self, reduced_motion: bool) {
        self.reduced_motion = reduced_motion;
    }

    /// Opens or closes the anchored Status/Settings popover with enter/exit spring timing.
    pub const fn set_popover_open(&mut self, open: bool) {
        self.popover_open = open;
        if open {
            self.popover_reveal.set_params(SpringParams::POPOVER_ENTER);
            self.popover_reveal.set_target(1.0);
        } else {
            self.popover_reveal.set_params(SpringParams::POPOVER_EXIT);
            self.popover_reveal.set_target(0.0);
        }
    }

    /// Triggers a smooth happy crescent smile and floating coral heart on the Notch Host.
    pub const fn trigger_happy_eyes(&mut self, duration_secs: f64) {
        self.happy_timer_secs = if duration_secs > 0.0 {
            duration_secs
        } else {
            0.0
        };
        self.happy_total_secs = if duration_secs > 0.001 {
            duration_secs
        } else {
            0.001
        };
        if self.happy_timer_secs > 0.0 {
            self.happy_blend.set_params(SpringParams::HAPPY_ENTER);
            self.happy_blend.set_target(1.0);
        } else {
            self.happy_blend.set_params(SpringParams::HAPPY_EXIT);
            self.happy_blend.set_target(0.0);
        }
    }

    /// Returns `true` when dragging from `origin` clears the radial deadzone in any direction.
    #[must_use]
    pub fn should_begin_pull(origin: Point2, cursor: Point2) -> bool {
        origin.distance_to(cursor) >= NOTCH_PULL_DEADZONE_PT
    }

    /// Returns `true` when releasing a non-pull notch press stayed within the pat deadzone.
    #[must_use]
    pub fn should_record_pat_on_release(origin: Point2, release: Point2) -> bool {
        origin.distance_to(release) < NOTCH_PULL_DEADZONE_PT
    }

    /// Triggers happy crescent eyes and a floating heart with a soft lip swell, without stretching
    /// the ferrofluid pull bridge.
    pub const fn trigger_happy_bounce(&mut self, duration_secs: f64) {
        self.trigger_happy_eyes(duration_secs);
    }

    /// Restores Notch Host springs to rest if return anticipation was active while idle.
    pub fn cancel_return_anticipation(&mut self) {
        if !matches!(self.mode, NotchHostMode::Rest) {
            return;
        }
        let rest = self.geometry.rest_center();
        self.droplet_pos.set_params(SpringParams::NOTCH_SNAP);
        self.droplet_pos.set_target(rest.x, rest.y);
        self.stretch.set_params(SpringParams::NOTCH_SNAP);
        self.stretch.set_target(0.0);
        if self.droplet_pos.is_settled() && self.stretch.is_settled() {
            self.droplet_pos.snap_to(rest.x, rest.y);
            self.stretch.snap_to(0.0);
        }
    }

    /// Gently dips the Notch Host lip toward an approaching returning Avatar Cat.
    pub fn anticipate_return(&mut self, avatar_center: Point2) {
        if !matches!(self.mode, NotchHostMode::Rest) {
            return;
        }
        let rest = self.geometry.rest_center();
        let dist = avatar_center.distance_to(rest);
        if dist >= ANTICIPATE_RETURN_RADIUS_PT {
            self.cancel_return_anticipation();
            return;
        }
        let t = (1.0 - dist / ANTICIPATE_RETURN_RADIUS_PT).clamp(0.0, 1.0);
        let dx = (avatar_center.x - rest.x).clamp(-14.0, 14.0) * 0.35 * t;
        self.droplet_pos.set_params(SpringParams::DRAG_FOLLOW);
        self.droplet_pos
            .set_target(rest.x + dx, 8.5_f64.mul_add(t, rest.y));
        self.stretch.set_params(SpringParams::DRAG_FOLLOW);
        self.stretch.set_target(0.22 * t);
    }

    /// Gently bulges the Notch Host lip outward to meet a free-dragged Avatar in the merge zone.
    pub fn anticipate_merge(&mut self, avatar_center: Point2) {
        if !matches!(self.mode, NotchHostMode::Rest) {
            return;
        }
        let rest = self.geometry.rest_center();
        let dx = (avatar_center.x - rest.x).clamp(-12.0, 12.0) * 0.30;
        self.droplet_pos.set_params(SpringParams::MERGE_RESIST);
        self.droplet_pos.set_target(rest.x + dx, rest.y + 5.5);
        self.stretch.set_params(SpringParams::MERGE_RESIST);
        // Stay below the 0.18 strained-eye crossfade so merge anticipation keeps clean pill eyes.
        self.stretch.set_target(0.16);
    }

    /// Catches a returning Avatar Cat droplet and pulls it smoothly into the notch lip.
    pub fn begin_absorb(&mut self, handoff: AbsorbHandoff) {
        if self.mode == NotchHostMode::Pulling {
            return;
        }
        let rest = self.geometry.rest_center();
        let dx = handoff.center.x - rest.x;
        let dy = (handoff.center.y - rest.y).max(0.0);
        let dist = dx.hypot(dy);
        let raw_start = if dist >= MIN_ABSORB_START_OFFSET_PT {
            handoff.center
        } else if dy > 1.0e-4 {
            let scale = MIN_ABSORB_START_OFFSET_PT / dist;
            Point2::new(dx.mul_add(scale, rest.x), dy.mul_add(scale, rest.y))
        } else {
            Point2::new(rest.x, rest.y + MIN_ABSORB_START_OFFSET_PT)
        };
        let start = self.geometry.clamp_cat_center_outside_bezel(
            raw_start,
            0.70,
            self.geometry.screen_bounds,
        );
        self.mode = NotchHostMode::Absorbing;
        self.pending_absorb_smile = true;
        self.droplet_pos.set_params(SpringParams::NOTCH_ABSORB);
        self.droplet_pos.set_state(
            start.x,
            start.y,
            handoff.velocity.0 * 0.25,
            (handoff.velocity.1 * 0.25).clamp(-45.0, 10.0),
        );
        self.droplet_pos.set_target(rest.x, rest.y);
        self.stretch.set_params(SpringParams::NOTCH_ABSORB);
        self.stretch.set_state(0.70, 0.14);
        self.stretch.set_target(0.0);
    }

    /// Begins pulling a ferrofluid droplet downward from the notch anchor.
    pub const fn begin_pull(&mut self, origin: Point2) {
        self.set_popover_open(false);
        self.cursor = origin;
        self.pull_origin = origin;
        self.mode = NotchHostMode::Pulling;
        self.pending_absorb_smile = false;
        self.happy_timer_secs = 0.0;
        self.happy_blend.snap_to(0.0);
        self.droplet_pos.set_params(SpringParams::NOTCH_PULL);
        self.stretch.set_params(SpringParams::NOTCH_PULL);
    }

    /// Updates the global cursor location in 2D with elastic resistance and emits
    /// [`PinchOffSpawn`] once the pull clears `detach_distance_pt` outside the notch tab and
    /// physical camera housing cutout.
    pub fn update_cursor(&mut self, cursor: Point2) -> Option<PinchOffSpawn> {
        self.cursor = cursor;
        if !matches!(self.mode, NotchHostMode::Pulling) {
            return None;
        }
        let rest = self.geometry.rest_center();
        let raw_dist = self.pull_origin.distance_to(cursor);

        let eff_span = self.detach_distance_pt - NOTCH_PULL_DEADZONE_PT;
        let eff_pull = (raw_dist - NOTCH_PULL_DEADZONE_PT).max(0.0);

        if eff_pull >= eff_span
            && !self.cat_hit_rect().contains(cursor)
            && !self.geometry.contains_hardware_bezel(cursor)
        {
            let (px, py) = self.droplet_pos.value();
            let velocity = self.droplet_pos.velocity();
            self.finish_to_rest_or_snap_back();
            return Some(PinchOffSpawn {
                center: Point2::new(px, py),
                velocity,
            });
        }

        let dx = cursor.x - rest.x;
        let dy = cursor.y - rest.y;
        let cursor_dist = dx.hypot(dy);
        let ratio = (eff_pull / eff_span).clamp(0.0, 1.0);
        let pull_reach = (eff_pull * PULL_RESISTANCE_GAIN).min(cursor_dist);
        let max_visual = eff_span * MAX_PULL_VISUAL_MULTIPLIER;
        let resisted = max_visual * (pull_reach / max_visual).tanh();
        let (ux, uy) = if cursor_dist > 1e-4 {
            (dx / cursor_dist, dy / cursor_dist)
        } else {
            (0.0, 0.0)
        };
        let raw_target = Point2::new(ux.mul_add(resisted, rest.x), uy.mul_add(resisted, rest.y));
        let env = self.stage_envelope();
        let clamped_bezel = self.geometry.clamp_cat_center_outside_bezel(
            raw_target,
            ratio,
            self.geometry.screen_bounds,
        );
        let clamped_x = clamped_bezel.x.clamp(env.x + 20.0, env.right() - 20.0);
        self.droplet_pos.set_target(clamped_x, clamped_bezel.y);
        self.stretch.set_target(ratio);
        None
    }

    fn finish_to_rest_or_snap_back(&mut self) {
        let rest = self.geometry.rest_center();
        self.droplet_pos.set_params(SpringParams::NOTCH_SNAP);
        self.droplet_pos.set_target(rest.x, rest.y);
        self.stretch.set_params(SpringParams::NOTCH_SNAP);
        self.stretch.set_target(0.0);
        if self.droplet_pos.is_settled() && self.stretch.is_settled() {
            self.mode = NotchHostMode::Rest;
            self.droplet_pos.snap_to(rest.x, rest.y);
            self.stretch.snap_to(0.0);
        } else {
            self.mode = NotchHostMode::SnapBack;
        }
    }

    /// Releases a pull before pinch-off at `release`, snapping back to rest without smiling.
    pub fn release_pull(&mut self, release: Point2) {
        if !matches!(self.mode, NotchHostMode::Pulling) {
            return;
        }
        self.cursor = release;
        self.finish_to_rest_or_snap_back();
    }

    /// Advances Notch Host springs, popover reveal, and happy-eye timer by `dt_secs`.
    pub fn step(&mut self, dt_secs: f64) -> bool {
        let dt = dt_secs.max(0.0);
        if self.happy_timer_secs > 0.0 {
            self.happy_timer_secs = (self.happy_timer_secs - dt).max(0.0);
            if self.happy_timer_secs <= 0.0 {
                self.happy_blend.set_params(SpringParams::HAPPY_EXIT);
                self.happy_blend.set_target(0.0);
            }
        }
        self.happy_blend.advance(dt, self.reduced_motion);
        self.popover_reveal.advance(dt, self.reduced_motion);
        self.droplet_pos.advance(dt, self.reduced_motion);
        self.stretch.advance(dt, self.reduced_motion);
        if self.mode == NotchHostMode::Pulling {
            self.geometry.clamp_spring_outside_bezel(
                &mut self.droplet_pos,
                self.stretch.value().clamp(0.0, 1.0),
                self.geometry.screen_bounds,
            );
        }

        if self.mode == NotchHostMode::Absorbing
            && self.pending_absorb_smile
            && self.stretch.value() < 0.18
        {
            self.pending_absorb_smile = false;
            self.trigger_happy_eyes(HAPPY_SQUINT_SECS);
        }

        if matches!(
            self.mode,
            NotchHostMode::SnapBack | NotchHostMode::Absorbing
        ) && self.droplet_pos.is_settled()
            && self.stretch.is_settled()
        {
            let rest = self.geometry.rest_center();
            self.mode = NotchHostMode::Rest;
            self.droplet_pos.snap_to(rest.x, rest.y);
            self.stretch.snap_to(0.0);
        }

        self.is_animating()
    }

    /// Returns `true` when springs or popover reveal require window or DOM synchronization.
    #[must_use]
    pub fn has_dom_animation(&self) -> bool {
        !self.droplet_pos.is_settled()
            || !self.stretch.is_settled()
            || !self.popover_reveal.is_settled()
    }

    /// Returns `false` when the Notch Host springs, popover reveal, and happy morph have settled.
    #[must_use]
    pub fn is_animating(&self) -> bool {
        self.has_dom_animation() || !self.happy_blend.is_settled() || self.happy_timer_secs > 0.0
    }

    /// Returns the screen-space top coordinate of the Notch Host popover card.
    #[must_use]
    pub const fn popover_top_y(&self) -> f64 {
        self.geometry.home_rect.bottom() + NOTCH_POPOVER_TOP_OFFSET_PT
    }

    /// Returns the demand-driven overlay window envelope for the permanent Notch Host.
    ///
    /// Stays tight around the resting notch tab (`96×34` pt on notched displays) and expands
    /// synchronously only while pulling or while the Settings/Status popover is visible.
    #[must_use]
    pub fn stage_envelope(&self) -> Rect2 {
        let pull_active = !matches!(self.mode, NotchHostMode::Rest)
            || self.stretch.value() > 0.005
            || self.stretch.target() > 0.005;
        let popover_active = self.popover_visible();
        if !pull_active && !popover_active {
            // Anchor the resting envelope at screen top so pulls and popovers keep one fixed top edge.
            let top_y = self.geometry.screen_bounds.y.round();
            let bottom_y = (self.geometry.home_rect.bottom() + NOTCH_REST_BELOW_ANCHOR_PT).round();
            return Rect2::new(
                NOTCH_REST_STAGE_WIDTH_PT
                    .mul_add(-0.5, self.geometry.home_rect.center_x())
                    .round(),
                top_y,
                NOTCH_REST_STAGE_WIDTH_PT,
                (bottom_y - top_y).max(1.0),
            );
        }
        let reach = self.detach_distance_pt.max(DEFAULT_DETACH_DISTANCE_PT);
        let pull_w = 2.0_f64
            .mul_add(reach + 48.0, self.geometry.home_rect.width)
            .max(NOTCH_HOST_STAGE_WIDTH_PT)
            .round();
        let pull_h = (self.geometry.home_rect.bottom() + reach + 64.0)
            .max(NOTCH_HOST_STAGE_HEIGHT_PT)
            .round();
        let (width, height) = match (pull_active, popover_active) {
            (true, true) => (
                pull_w.max(NOTCH_POPOVER_STAGE_WIDTH_PT),
                pull_h.max(NOTCH_HOST_POPOVER_STAGE_HEIGHT_PT),
            ),
            (true, false) => (pull_w, pull_h),
            (false, true) => (
                NOTCH_POPOVER_STAGE_WIDTH_PT,
                NOTCH_HOST_POPOVER_STAGE_HEIGHT_PT,
            ),
            (false, false) => unreachable!(),
        };
        Rect2::new(
            width
                .mul_add(-0.5, self.geometry.home_rect.center_x())
                .round(),
            self.geometry.screen_bounds.y.round(),
            width,
            height,
        )
    }

    /// Returns the screen-space hit rect for the fixed notch lip tab.
    #[must_use]
    pub const fn cat_hit_rect(&self) -> Rect2 {
        let rest = self.geometry.rest_center();
        Rect2::new(
            NOTCH_HOST_HIT_WIDTH_PT.mul_add(-0.5, rest.x),
            NOTCH_HOST_HIT_HEIGHT_PT.mul_add(-0.5, rest.y),
            NOTCH_HOST_HIT_WIDTH_PT,
            NOTCH_HOST_HIT_HEIGHT_PT,
        )
    }

    /// Returns the screen-space rect of the open popover card, if logically open.
    #[must_use]
    pub fn popover_panel_rect(&self) -> Option<Rect2> {
        self.popover_open.then(|| {
            Rect2::new(
                NOTCH_POPOVER_HIT_WIDTH_PT.mul_add(-0.5, self.geometry.home_rect.center_x()),
                self.geometry.home_rect.bottom() + NOTCH_POPOVER_TOP_OFFSET_PT,
                NOTCH_POPOVER_HIT_WIDTH_PT,
                self.popover_hit_height_pt,
            )
        })
    }

    /// Returns whether `pt` hits the interactive Notch Host region without enclosing transparent
    /// space beside the cat when the wider popover is open.
    #[must_use]
    pub fn contains_interactive_point(&self, pt: Point2) -> bool {
        if self.mode == NotchHostMode::Pulling {
            return self.stage_envelope().contains(pt);
        }
        self.cat_hit_rect().contains(pt)
            || self
                .popover_panel_rect()
                .is_some_and(|panel| panel.contains(pt))
    }

    /// Produces an immutable snapshot for the Notch Host shader and UI layer.
    #[must_use]
    pub fn snapshot(&self) -> NotchHostSnapshot {
        let (dx, dy) = self.droplet_pos.value();
        let rest = self.geometry.rest_center();
        let happy_morph = self.happy_blend.value().clamp(0.0, 1.0);
        let heart_progress = if self.happy_timer_secs > 0.0 {
            (1.0 - self.happy_timer_secs / self.happy_total_secs).clamp(0.0, 1.0)
        } else {
            0.0
        };
        NotchHostSnapshot {
            mode: self.mode,
            popover_open: self.popover_open,
            popover_reveal: self.popover_reveal(),
            stage_envelope: self.stage_envelope(),
            droplet_center: Point2::new(dx, dy),
            bridge_anchor: Point2::new(
                self.geometry.home_rect.center_x(),
                self.geometry.home_rect.bottom(),
            ),
            stretch_ratio: self.stretch.value().clamp(0.0, 1.0),
            gaze_offset: compute_screen_gaze(rest, self.cursor),
            happy_morph,
            heart_progress,
            happy_eyes: happy_morph > 0.15,
            animating: self.is_animating(),
        }
    }
}

/// Spatial lifecycle state of the split-off Avatar Cat.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StageMode {
    /// Hidden inside the Notch Host until pinched off.
    Hidden,
    /// Detached onto the pointer and gliding freely across the screen.
    FreeDrag,
    /// Perched on an application window's top edge.
    WindowPerch,
    /// Returning back to the notch anchor to be absorbed.
    ReturningHome,
}

/// Sub-state describing which interactive chrome is visible while perched.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum PerchUiState {
    /// Quiet perched cat tab only.
    #[default]
    Idle,
    /// Cat morphed horizontally into the sleek single-line rim bar.
    ComposerOpen,
    /// Collapsed perched cat with orbiting sky-blue working dot.
    Working,
    /// Waiting on numbered permission choice pills extruded beneath the cat.
    PermissionPrompt,
    /// Compact reply bubble displayed beneath the cat.
    ReplyVisible,
    /// Right-click status and agent switcher popover visible.
    MenuOpen,
}

/// Immutable per-frame snapshot passed to the WGSL renderer and UI layer.
#[expect(
    clippy::struct_excessive_bools,
    reason = "independent snapshot visibility and animation state flags"
)]
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct StageSnapshot {
    /// Active lifecycle mode.
    pub mode: StageMode,
    /// Active perched UI sub-state.
    pub perch_ui: PerchUiState,
    /// Stable screen-space overlay window bounds for the current mode.
    pub stage_envelope: Rect2,
    /// Screen-space center of Haru's head/body (interpolates to `bar_center` while morphing).
    pub cat_center: Point2,
    /// Screen-space center of the morphed single-line rim bar when perched.
    pub bar_center: Point2,
    /// Screen-space window top rim anchor point when perched.
    pub rim_y: f64,
    /// Screen-space top coordinate of active below-rim popovers (flipped above near screen bottom).
    pub popover_top_y: f64,
    /// Whether the perched hood rises above the window top border (`true` for floating windows).
    pub above_rim: bool,
    /// Screen-space bridge attachment point on the notch rim while resting or pulling.
    pub bridge_anchor: Option<Point2>,
    /// Normalized ferrofluid stretch ratio in `[0.0, 1.0]`.
    pub stretch_ratio: f64,
    /// Horizontal morph progress in `[0.0, 1.0]` (`0` = cat tab, `1` = single-line rim bar).
    pub bar_morph: f64,
    /// Docking morph progress in `[0.0, 1.0]` (`0` = detached cat, `1` = settled perched hood).
    pub perch_morph: f64,
    /// Ear visibility progress in `[0.0, 1.0]` (`0` = earless notch pill / bar, `1` = cat ears).
    pub ear_emergence: f64,
    /// Velocity-coupled ear tilt angle in radians.
    pub ear_tilt_rad: f64,
    /// Horizontal/vertical cursor offset normalized to `[-1.0, 1.0]` for eye tracking.
    pub gaze_offset: Point2,
    /// Continuous happy smile blend in `[0.0, 1.0]`.
    pub happy_morph: f64,
    /// Floating coral heart animation progress in `[0.0, 1.0]`.
    pub heart_progress: f64,
    /// Status menu reveal progress in `[0.0, 1.0]`.
    pub menu_reveal: f64,
    /// Whether the cat eyes are predominantly smiling.
    pub happy_eyes: bool,
    /// Whether an agent turn is currently in flight (independent of `perch_ui`).
    pub turn_in_flight: bool,
    /// Whether a target window is currently perched.
    pub window_id: Option<u32>,
    /// Whether Haru is occluded by a foreground window.
    pub occluded: bool,
    /// Whether the right-click status popover is open.
    pub menu_open: bool,
    /// Whether animation frames are still required.
    pub animating: bool,
}

/// Demand-driven physics and layout state machine for the split-off Avatar Cat.
#[expect(
    clippy::struct_excessive_bools,
    reason = "independent orthogonal companion lifecycle and input flags"
)]
#[derive(Debug, Clone)]
pub struct CompanionMachine {
    geometry: NotchGeometry,
    active_display_bounds: Rect2,
    mode: StageMode,
    perch_ui: PerchUiState,
    menu_open: bool,
    menu_reveal: Spring1D,
    menu_hit_height_pt: f64,
    reply_hit_height_pt: f64,
    permission_hit_height_pt: f64,
    turn_in_flight: bool,
    reply_visible: bool,
    occluded: bool,
    reduced_motion: bool,
    position: Spring2D,
    stretch: Spring1D,
    ear_tilt: Spring1D,
    bar_morph: Spring1D,
    perch_settle: Spring1D,
    dock_transitioning: bool,
    ear_emergence: Spring1D,
    cursor: Point2,
    perched_window_id: Option<u32>,
    perched_window_bounds: Option<Rect2>,
    perch_target: Point2,
    happy_timer_secs: f64,
    happy_total_secs: f64,
    happy_blend: Spring1D,
    pending_absorb_handoff: Option<AbsorbHandoff>,
}

impl CompanionMachine {
    const fn primary_usable_bounds(geometry: NotchGeometry) -> Rect2 {
        let top_y = geometry.usable_top_y.max(geometry.screen_bounds.y);
        let bottom = geometry.screen_bounds.y + geometry.screen_bounds.height;
        Rect2::new(
            geometry.screen_bounds.x,
            top_y,
            geometry.screen_bounds.width,
            (bottom - top_y).max(1.0),
        )
    }

    /// Constructs a hidden Avatar Cat tied to `geometry`.
    #[must_use]
    pub const fn new(geometry: NotchGeometry) -> Self {
        let rest = geometry.rest_center();
        Self {
            geometry,
            active_display_bounds: Self::primary_usable_bounds(geometry),
            mode: StageMode::Hidden,
            perch_ui: PerchUiState::Idle,
            menu_open: false,
            menu_reveal: Spring1D::new(0.0, SpringParams::POPOVER_ENTER),
            menu_hit_height_pt: DEFAULT_MENU_HIT_HEIGHT_PT,
            reply_hit_height_pt: 64.0,
            permission_hit_height_pt: PERMISSION_HIT_HEIGHT_PT,
            turn_in_flight: false,
            reply_visible: false,
            occluded: false,
            reduced_motion: false,
            position: Spring2D::new(rest.x, rest.y, SpringParams::NOTCH_SNAP),
            stretch: Spring1D::new(0.0, SpringParams::NOTCH_SNAP),
            ear_tilt: Spring1D::new(0.0, SpringParams::EAR_TILT),
            bar_morph: Spring1D::new(0.0, SpringParams::BAR_MORPH),
            perch_settle: Spring1D::new(0.0, SpringParams::DOCK_SETTLE),
            dock_transitioning: false,
            ear_emergence: Spring1D::new(0.0, SpringParams::EAR_EMERGENCE),
            cursor: rest,
            perched_window_id: None,
            perched_window_bounds: None,
            perch_target: rest,
            happy_timer_secs: 0.0,
            happy_total_secs: HAPPY_SQUINT_SECS,
            happy_blend: Spring1D::new(0.0, SpringParams::HAPPY_ENTER),
            pending_absorb_handoff: None,
        }
    }

    /// Returns the display notch geometry.
    #[must_use]
    pub const fn geometry(&self) -> NotchGeometry {
        self.geometry
    }

    /// Returns the current lifecycle mode.
    #[must_use]
    pub const fn mode(&self) -> StageMode {
        self.mode
    }

    /// Returns the active perched UI sub-state.
    #[must_use]
    pub const fn perch_ui(&self) -> PerchUiState {
        self.perch_ui
    }

    /// Returns whether an agent turn is currently in flight.
    #[must_use]
    pub const fn turn_in_flight(&self) -> bool {
        self.turn_in_flight
    }

    /// Returns the current horizontal cat-to-bar morph value in `[0.0, 1.0]`.
    #[must_use]
    pub const fn bar_morph(&self) -> f64 {
        self.bar_morph.value().clamp(0.0, 1.0)
    }

    /// Returns the most recently observed global cursor position.
    #[must_use]
    pub const fn cursor(&self) -> Point2 {
        self.cursor
    }

    /// Returns `true` when `point` falls inside the primary display's notch tab or camera cutout.
    #[must_use]
    pub fn is_in_notch_return_zone(&self, point: Point2) -> bool {
        if !self.geometry.screen_bounds.contains(point) {
            return false;
        }
        self.geometry.contains_hardware_bezel(point)
            || (point.y <= self.geometry.home_rect.bottom() + NOTCH_RETURN_BELOW_PT
                && (point.x - self.geometry.home_rect.center_x()).abs()
                    <= NOTCH_RETURN_HALF_WIDTH_PT)
    }

    /// Nudges a perched anchor horizontally past the resting Notch Host hit rect when overlapping.
    #[must_use]
    pub fn avoid_notch_tab_overlap(&self, perch_point: Point2, window_bounds: Rect2) -> Point2 {
        self.geometry.avoid_notch_tab_overlap(
            perch_point,
            window_bounds,
            self.active_display_bounds,
        )
    }

    /// Returns `true` when the perched hood rises above a floating window's top edge.
    #[must_use]
    pub fn is_above_rim(&self) -> bool {
        self.perch_target.y >= self.active_display_bounds.y + PERCH_STAGE_ABOVE_RIM_PT
    }

    /// Computes the clamped screen-space center of the morphed `316×34pt` rim bar.
    #[must_use]
    pub fn bar_center(&self) -> Point2 {
        let half_w = PERCH_BAR_WIDTH_PT * 0.5;
        let screen_min = self.active_display_bounds.x + 12.0 + half_w;
        let screen_max =
            (self.active_display_bounds.x + self.active_display_bounds.width - 12.0 - half_w)
                .max(screen_min);
        let (mut min_cx, mut max_cx) = (screen_min, screen_max);
        if let Some(bounds) = self.perched_window_bounds {
            let win_min = (bounds.x + BAR_LEFT_CLEARANCE_PT + half_w).clamp(screen_min, screen_max);
            let win_max = (bounds.x + bounds.width - BAR_RIGHT_CLEARANCE_PT - half_w)
                .clamp(screen_min, screen_max)
                .max(win_min);
            min_cx = win_min;
            max_cx = win_max;
        }
        let mut cx = self.perch_target.x.clamp(min_cx, max_cx);

        let cy = if self.is_above_rim() {
            PERCH_BAR_HEIGHT_PT.mul_add(-0.5, self.perch_target.y)
        } else {
            PERCH_BAR_HEIGHT_PT.mul_add(0.5, self.perch_target.y)
        };
        if self.geometry.screen_bounds.contains(Point2::new(cx, cy)) {
            let rest = self.geometry.rest_center();
            let bar_top = PERCH_BAR_HEIGHT_PT.mul_add(-0.5, cy);
            let bar_bottom = PERCH_BAR_HEIGHT_PT.mul_add(0.5, cy);
            let notch_top = NOTCH_HOST_HIT_HEIGHT_PT.mul_add(-0.5, rest.y);
            let notch_bottom = NOTCH_HOST_HIT_HEIGHT_PT.mul_add(0.5, rest.y);
            let bar_clearance = (PERCH_BAR_WIDTH_PT + NOTCH_HOST_HIT_WIDTH_PT).mul_add(0.5, 4.0);
            if bar_bottom > notch_top
                && bar_top < notch_bottom
                && (cx - rest.x).abs() < bar_clearance
            {
                cx = choose_non_overlapping_x(cx, rest.x, bar_clearance, min_cx, max_cx);
            }
        }
        Point2::new(cx, cy)
    }

    /// Updates whether the OS or user requested reduced motion.
    pub const fn set_reduced_motion(&mut self, reduced_motion: bool) {
        self.reduced_motion = reduced_motion;
    }

    /// Updates whether an agent turn is currently in flight.
    pub const fn set_turn_in_flight(&mut self, in_flight: bool) {
        self.turn_in_flight = in_flight;
    }

    /// Updates whether a visible reply card is rendered beneath the perched cat or bar.
    pub const fn set_reply_visible(&mut self, visible: bool) {
        self.reply_visible = visible;
    }

    /// Records the anchored window bounds used to clamp the expanded rim bar.
    pub const fn set_perched_window_bounds(&mut self, bounds: Option<Rect2>) {
        self.perched_window_bounds = bounds;
    }

    /// Updates the usable bounds of the display hosting the active drag or docked window.
    pub const fn set_active_display_bounds(&mut self, bounds: Rect2) {
        if bounds.width > 0.0 && bounds.height > 0.0 {
            self.active_display_bounds = bounds;
        }
    }

    /// Updates the estimated hit-test height of the active reply card.
    pub const fn set_reply_hit_height(&mut self, height_pt: f64) {
        self.reply_hit_height_pt = height_pt.clamp(40.0, REPLY_HIT_HEIGHT_PT);
    }

    /// Updates the exact hit-test height of the active permission prompt stack.
    pub const fn set_permission_hit_height(&mut self, height_pt: f64) {
        self.permission_hit_height_pt = height_pt.clamp(108.0, PERMISSION_HIT_HEIGHT_PT);
    }

    /// Updates the display notch geometry and keeps hidden rest position aligned.
    pub const fn set_geometry(&mut self, geometry: NotchGeometry) {
        self.geometry = geometry;
        if matches!(self.mode, StageMode::Hidden) {
            self.active_display_bounds = Self::primary_usable_bounds(geometry);
            let rest = geometry.rest_center();
            self.position.snap_to(rest.x, rest.y);
            self.stretch.snap_to(0.0);
            self.ear_emergence.snap_to(0.0);
        }
    }

    /// Spawns the Avatar Cat into [`StageMode::FreeDrag`] from a Notch Host pinch-off.
    pub fn spawn_from_pinch_off(&mut self, spawn: PinchOffSpawn, cursor: Point2) {
        self.cursor = cursor;
        self.mode = StageMode::FreeDrag;
        self.perch_ui = PerchUiState::Idle;
        self.menu_open = false;
        self.menu_reveal.snap_to(0.0);
        self.reply_visible = false;
        self.turn_in_flight = false;
        self.occluded = false;
        self.perched_window_id = None;
        self.perched_window_bounds = None;
        self.dock_transitioning = false;
        self.perch_settle.snap_to(0.0);
        let clamped =
            self.geometry
                .clamp_cat_center_outside_bezel(cursor, 1.0, self.active_display_bounds);
        let vx = (clamped.x - spawn.center.x)
            .mul_add(5.2, spawn.velocity.0 * 0.55)
            .clamp(-720.0, 720.0);
        let vy = (clamped.y - spawn.center.y)
            .mul_add(5.2, spawn.velocity.1 * 0.55)
            .clamp(-720.0, 720.0);
        self.position.set_params(SpringParams::DRAG_FOLLOW);
        self.position
            .set_state(spawn.center.x, spawn.center.y, vx, vy);
        self.position.set_target(clamped.x, clamped.y);
        self.stretch.set_params(SpringParams::NOTCH_SNAP);
        self.stretch.set_state(0.34, -1.6);
        self.stretch.set_target(0.0);
        self.ear_tilt.snap_to(0.0);
        self.bar_morph.snap_to(0.0);
        self.ear_emergence.set_target(1.0);
        self.happy_timer_secs = 0.0;
        self.happy_blend.snap_to(0.0);
        self.pending_absorb_handoff = None;
    }

    /// Updates the exact hit-test height of the Avatar right-click status menu.
    pub const fn set_menu_hit_height(&mut self, height_pt: f64) {
        self.menu_hit_height_pt = height_pt.clamp(160.0, 428.0);
    }

    /// Returns whether the Avatar status menu is open or still playing its exit transition.
    #[must_use]
    pub const fn menu_visible(&self) -> bool {
        self.menu_open || self.menu_reveal.value() > 0.01
    }

    /// Undocks Haru from a perched window directly into free drag while preserving momentum.
    pub fn undock_to_free_drag(&mut self, cursor: Point2) {
        let (px, py) = self.position.value();
        let (vx, vy) = self.position.velocity();
        self.cursor = cursor;
        self.mode = StageMode::FreeDrag;
        self.perch_ui = PerchUiState::Idle;
        self.menu_open = false;
        self.menu_reveal.snap_to(0.0);
        self.occluded = false;
        self.perched_window_id = None;
        self.perched_window_bounds = None;
        self.dock_transitioning = false;
        self.perch_settle.snap_to(0.0);
        self.position.set_state(px, py, vx, vy);
        self.bar_morph.set_target(0.0);
        self.happy_timer_secs = 0.0;
        self.happy_blend.snap_to(0.0);
        self.update_pointer(cursor);
    }

    fn merge_resistance_factor(&self, cursor: Point2) -> f64 {
        if !self.geometry.screen_bounds.contains(cursor) {
            return 0.0;
        }
        let rest = self.geometry.rest_center();
        let dx = (cursor.x - rest.x) / MERGE_FIELD_HALF_WIDTH_PT;
        let dy = (cursor.y - rest.y).max(0.0) / MERGE_FIELD_BELOW_PT;
        let r = dx.hypot(dy).clamp(0.0, 1.0);
        let inv = 1.0 - r;
        inv * inv * 2.0_f64.mul_add(-inv, 3.0)
    }

    /// Updates the active pointer location for gaze tracking and free dragging.
    pub fn update_pointer(&mut self, cursor: Point2) {
        self.cursor = cursor;
        if matches!(self.mode, StageMode::FreeDrag) {
            let merge_t = self.merge_resistance_factor(cursor);
            self.position.set_params(if merge_t > 0.05 {
                SpringParams::MERGE_RESIST
            } else {
                SpringParams::DRAG_FOLLOW
            });
            let clamped = self.geometry.clamp_cat_center_outside_bezel(
                cursor,
                1.0,
                self.active_display_bounds,
            );
            let rest = self.geometry.rest_center();
            let vx = clamped.x - rest.x;
            let vy = (clamped.y - rest.y).max(4.0);
            let norm = vx.hypot(vy).max(1.0e-4);
            let cushion = MERGE_CUSHION_MAX_PT * merge_t;
            let target_x = (vx / norm).mul_add(cushion, clamped.x);
            let target_y = (vy / norm).mul_add(cushion, clamped.y);
            self.position.set_target(target_x, target_y);
            self.stretch.set_params(SpringParams::MERGE_RESIST);
            self.stretch.set_target(0.28 * merge_t);
            self.ear_emergence.set_params(SpringParams::EAR_EMERGENCE);
            self.ear_emergence
                .set_target(0.42_f64.mul_add(-merge_t, 1.0));
        }
    }

    /// Releases the pointer from a free drag onto a window perch or back home.
    pub fn release_pointer(&mut self, drop_target: Option<(u32, Point2)>) {
        if matches!(self.mode, StageMode::FreeDrag) {
            self.finish_detach_release(drop_target);
        }
    }

    fn finish_detach_release(&mut self, drop_target: Option<(u32, Point2)>) {
        let (vx, vy) = self.position.velocity();
        let (px, py) = self.position.value();

        if let Some((window_id, perch_point)) = drop_target {
            self.mode = StageMode::WindowPerch;
            self.perched_window_id = Some(window_id);
            self.perch_target = perch_point;
            self.occluded = false;
            let rest_y = self.collapsed_perch_center_y(perch_point.y);
            self.position.set_params(SpringParams::DOCK_SETTLE);
            self.position.set_state(
                px,
                py,
                (vx * 0.18).clamp(-240.0, 240.0),
                (vy * 0.18).clamp(-240.0, 240.0),
            );
            self.position.set_target(perch_point.x, rest_y);
            self.perch_settle.set_params(SpringParams::DOCK_SETTLE);
            if self.reduced_motion {
                self.dock_transitioning = false;
                self.position.snap_to(perch_point.x, rest_y);
                self.perch_settle.snap_to(1.0);
            } else {
                self.dock_transitioning = true;
                self.perch_settle.snap_to(0.0);
                self.perch_settle.set_target(1.0);
            }
            self.stretch.set_target(0.0);
            self.bar_morph.set_target(0.0);
            self.ear_emergence.set_target(1.0);
        } else {
            self.return_home();
        }
    }

    const fn collapsed_perch_center_y(&self, rim_y: f64) -> f64 {
        if rim_y >= self.active_display_bounds.y + PERCH_STAGE_ABOVE_RIM_PT {
            rim_y - 12.0
        } else {
            rim_y + 12.0
        }
    }

    /// Consumes a queued handoff emitted when the returning Avatar Cat reaches the Notch Host.
    pub const fn take_absorb_handoff(&mut self) -> Option<AbsorbHandoff> {
        self.pending_absorb_handoff.take()
    }

    /// Triggers a smooth happy crescent smile (for example after feeding or finishing a turn).
    pub const fn trigger_happy_eyes(&mut self, duration_secs: f64) {
        self.happy_timer_secs = if duration_secs > 0.0 {
            duration_secs
        } else {
            0.0
        };
        self.happy_total_secs = if duration_secs > 0.001 {
            duration_secs
        } else {
            0.001
        };
        if self.happy_timer_secs > 0.0 {
            self.happy_blend.set_params(SpringParams::HAPPY_ENTER);
            self.happy_blend.set_target(1.0);
        } else {
            self.happy_blend.set_params(SpringParams::HAPPY_EXIT);
            self.happy_blend.set_target(0.0);
        }
    }

    /// Triggers a happy smile and small upward hop when the perched Avatar is petted or fed.
    pub fn trigger_happy_bounce(&mut self, duration_secs: f64) {
        self.trigger_happy_eyes(duration_secs);
        if !self.reduced_motion
            && self.mode == StageMode::WindowPerch
            && self.bar_morph.value() < 0.25
        {
            let (px, py) = self.position.value();
            let (vx, vy) = self.position.velocity();
            let rest_y = self.collapsed_perch_center_y(self.perch_target.y);
            self.position.set_params(SpringParams::PERCH_SETTLE);
            self.position.set_state(px, py, vx, vy.min(-110.0));
            self.position.set_target(self.perch_target.x, rest_y);
        }
    }

    /// Syncs the anchored window's current perch point and occlusion state.
    pub fn sync_perched_anchor(&mut self, perch_point: Point2, occluded: bool) {
        if self.mode != StageMode::WindowPerch {
            return;
        }
        self.occluded = occluded;
        self.perch_target = perch_point;
        let center_y = self.collapsed_perch_center_y(perch_point.y);
        let was_settled = self.position.is_settled();
        self.position.set_target(perch_point.x, center_y);
        // Move/resize tracking stays crisp so Haru never trails loosely behind a dragged window.
        if (!self.dock_transitioning && was_settled) || self.reduced_motion {
            self.position.snap_to(perch_point.x, center_y);
        }
    }

    /// Returns Haru smoothly toward the notch rim to hand off into [`NotchHostMachine::begin_absorb`].
    pub fn return_home(&mut self) {
        if matches!(self.mode, StageMode::Hidden) {
            return;
        }
        let (vx, vy) = self.position.velocity();
        let (px, py) = self.position.value();
        let rest = self.geometry.rest_center();
        self.mode = StageMode::ReturningHome;
        self.perched_window_id = None;
        self.perched_window_bounds = None;
        self.dock_transitioning = false;
        self.perch_settle.snap_to(0.0);
        self.perch_ui = PerchUiState::Idle;
        self.menu_open = false;
        self.menu_reveal.snap_to(0.0);
        self.turn_in_flight = false;
        self.occluded = false;
        self.position.set_params(SpringParams::RETURN_HOME);
        self.position.set_state(px, py, vx, vy);
        self.position
            .set_target(rest.x, rest.y + ABSORB_HANDOFF_OFFSET_Y_PT);
        self.stretch.set_params(SpringParams::DRAG_FOLLOW);
        self.stretch.set_target(0.0);
        self.bar_morph.set_target(0.0);
        self.ear_emergence.set_params(SpringParams::EAR_EMERGENCE);
        self.ear_emergence.set_target(0.0);
    }

    /// Sets the active perched UI sub-state and updates the cat-to-bar morph target.
    pub const fn set_perch_ui(&mut self, state: PerchUiState) {
        self.perch_ui = state;
        let open = matches!(state, PerchUiState::MenuOpen);
        self.menu_open = open;
        self.menu_reveal.set_params(if open {
            SpringParams::POPOVER_ENTER
        } else {
            SpringParams::POPOVER_EXIT
        });
        self.menu_reveal.set_target(if open { 1.0 } else { 0.0 });
        let morph_open = matches!(state, PerchUiState::ComposerOpen);
        if morph_open && matches!(self.mode, StageMode::WindowPerch) {
            self.dock_transitioning = false;
            self.perch_settle.snap_to(1.0);
            self.position.snap_to(
                self.perch_target.x,
                self.collapsed_perch_center_y(self.perch_target.y),
            );
        }
        self.bar_morph
            .set_target(if morph_open { 1.0 } else { 0.0 });
        if matches!(self.mode, StageMode::WindowPerch) {
            self.ear_emergence
                .set_target(if morph_open { 0.0 } else { 1.0 });
        }
    }

    /// Toggles the compact right-click status popover without changing anchor mode.
    pub const fn set_menu_open(&mut self, open: bool) {
        self.menu_open = open;
        self.menu_reveal.set_params(if open {
            SpringParams::POPOVER_ENTER
        } else {
            SpringParams::POPOVER_EXIT
        });
        self.menu_reveal.set_target(if open { 1.0 } else { 0.0 });
        if open && matches!(self.mode, StageMode::WindowPerch) {
            self.perch_ui = PerchUiState::MenuOpen;
            self.dock_transitioning = false;
            self.perch_settle.set_target(1.0);
            if self.reduced_motion {
                self.perch_settle.snap_to(1.0);
            }
            self.position.snap_to(
                self.perch_target.x,
                self.collapsed_perch_center_y(self.perch_target.y),
            );
            self.bar_morph.set_target(0.0);
            self.ear_emergence.set_target(1.0);
        } else if !open && matches!(self.perch_ui, PerchUiState::MenuOpen) {
            self.perch_ui = if self.turn_in_flight {
                PerchUiState::Working
            } else {
                PerchUiState::Idle
            };
        }
    }

    /// Advances springs and timers by `dt_secs` and returns whether more frames are needed.
    pub fn step(&mut self, dt_secs: f64) -> bool {
        let dt = dt_secs.max(0.0);
        if self.happy_timer_secs > 0.0 {
            self.happy_timer_secs = (self.happy_timer_secs - dt).max(0.0);
            if self.happy_timer_secs <= 0.0 {
                self.happy_blend.set_params(SpringParams::HAPPY_EXIT);
                self.happy_blend.set_target(0.0);
            }
        }
        self.happy_blend.advance(dt, self.reduced_motion);
        self.menu_reveal.advance(dt, self.reduced_motion);

        self.position.advance(dt, self.reduced_motion);
        if self.mode == StageMode::FreeDrag {
            self.geometry.clamp_spring_outside_bezel(
                &mut self.position,
                1.0,
                self.active_display_bounds,
            );
        }
        if self.mode == StageMode::ReturningHome {
            let rest = self.geometry.rest_center();
            let absorb_target = Point2::new(rest.x, rest.y + ABSORB_HANDOFF_OFFSET_Y_PT);
            let (px, py) = self.position.value();
            let dist = Point2::new(px, py).distance_to(absorb_target);
            self.stretch
                .set_target((1.0 - dist / 120.0).clamp(0.0, 1.0));
        }
        self.stretch.advance(dt, self.reduced_motion);
        self.bar_morph.advance(dt, self.reduced_motion);
        self.perch_settle.advance(dt, self.reduced_motion);
        self.ear_emergence.advance(dt, self.reduced_motion);

        if self.dock_transitioning && self.position.is_settled() && self.perch_settle.is_settled() {
            self.dock_transitioning = false;
            self.perch_settle.snap_to(1.0);
        }

        let (vx, _) = self.position.velocity();
        let desired_tilt = (vx / 900.0).clamp(-0.28, 0.28);
        self.ear_tilt.set_target(desired_tilt);
        self.ear_tilt.advance(dt, self.reduced_motion);

        if self.mode == StageMode::ReturningHome {
            let rest = self.geometry.rest_center();
            let absorb_target = Point2::new(rest.x, rest.y + ABSORB_HANDOFF_OFFSET_Y_PT);
            let (px, py) = self.position.value();
            let dist = Point2::new(px, py).distance_to(absorb_target);
            if dist <= ABSORB_HANDOFF_RADIUS_PT || self.position.is_settled() {
                let velocity = self.position.velocity();
                self.mode = StageMode::Hidden;
                self.pending_absorb_handoff = Some(AbsorbHandoff {
                    center: Point2::new(px, py),
                    velocity,
                });
                self.position.snap_to(rest.x, rest.y);
                self.stretch.snap_to(0.0);
                self.ear_tilt.snap_to(0.0);
                self.ear_emergence.snap_to(0.0);
                self.bar_morph.snap_to(0.0);
                self.menu_reveal.snap_to(0.0);
            }
        }

        self.is_animating()
    }

    /// Returns `true` when geometry or UI-reveal springs require DOM/window updates.
    #[must_use]
    pub fn has_non_orbit_animation(&self) -> bool {
        if matches!(self.mode, StageMode::Hidden) {
            return false;
        }
        !self.position.is_settled()
            || !self.stretch.is_settled()
            || !self.ear_tilt.is_settled()
            || !self.bar_morph.is_settled()
            || !self.perch_settle.is_settled()
            || self.dock_transitioning
            || !self.ear_emergence.is_settled()
            || !self.menu_reveal.is_settled()
    }

    fn is_working_orbit_animating(&self) -> bool {
        self.mode == StageMode::WindowPerch
            && self.turn_in_flight
            && self.perch_ui != PerchUiState::PermissionPrompt
            && !self.occluded
            && self.bar_morph.value() < 0.35
    }

    /// Returns `true` when only the settled working-orbit dot needs frames, allowing a lower cadence.
    #[must_use]
    pub fn is_only_working_orbit_animating(&self) -> bool {
        self.is_working_orbit_animating()
            && !self.has_non_orbit_animation()
            && self.happy_blend.is_settled()
            && self.happy_timer_secs <= 0.0
    }

    /// Demand-driven sleep gate returning `false` when the OS event loop may wait at 0 FPS.
    #[must_use]
    pub fn is_animating(&self) -> bool {
        if matches!(self.mode, StageMode::Hidden) {
            return false;
        }
        self.has_non_orbit_animation()
            || !self.happy_blend.is_settled()
            || self.happy_timer_secs > 0.0
            || self.is_working_orbit_animating()
    }

    fn max_active_panel_height(&self) -> Option<f64> {
        if self.menu_open || self.menu_visible() {
            return Some(self.menu_hit_height_pt);
        }
        let reply_active = self.reply_visible
            && matches!(
                self.perch_ui,
                PerchUiState::ReplyVisible | PerchUiState::Working | PerchUiState::ComposerOpen
            );
        if self.perch_ui == PerchUiState::PermissionPrompt {
            Some(self.permission_hit_height_pt)
        } else if reply_active {
            Some(self.reply_hit_height_pt)
        } else {
            None
        }
    }

    /// Returns the screen-space top edge of active perched popovers, flipping above near the
    /// bottom edge of the active display.
    #[must_use]
    pub fn popover_top_y(&self) -> f64 {
        let below_y = self.perch_target.y + if self.is_above_rim() { 8.0 } else { 40.0 };
        if self.mode != StageMode::WindowPerch {
            return below_y;
        }
        let Some(panel_h) = self.max_active_panel_height() else {
            return below_y;
        };
        if below_y + panel_h > self.active_display_bounds.bottom() - 8.0 {
            let above_offset = if self.is_above_rim() { 38.0 } else { 8.0 };
            (self.perch_target.y - above_offset - panel_h).max(self.active_display_bounds.y + 4.0)
        } else {
            below_y
        }
    }

    /// Returns `true` when the Avatar must sit at `OverlayLevel::NotchHost` above the menu bar
    /// (during free drag, return-home, or the docking glide); returns `false` once settled in
    /// `WindowPerch` so the Avatar drops to `OverlayLevel::FloatingAvatar` below IME windows.
    #[must_use]
    pub const fn needs_notch_window_level(&self) -> bool {
        self.dock_transitioning
            || matches!(self.mode, StageMode::FreeDrag | StageMode::ReturningHome)
    }

    /// Returns the demand-driven OS window rectangle for the current mode.
    ///
    /// Keeps a compact `96×72` pt envelope through free drag, docking glide, idle/working perch,
    /// and return-home so macOS window capture stays tightly fitted and docking never resizes the
    /// swapchain; expands only while the composer bar or a popover panel is active.
    #[must_use]
    pub fn stage_envelope(&self) -> Rect2 {
        match self.mode {
            StageMode::Hidden => {
                let rest = self.geometry.rest_center();
                Rect2::new(
                    AVATAR_COMPACT_WIDTH_PT.mul_add(-0.5, rest.x).round(),
                    AVATAR_COMPACT_HEIGHT_PT.mul_add(-0.5, rest.y).round(),
                    AVATAR_COMPACT_WIDTH_PT,
                    AVATAR_COMPACT_HEIGHT_PT,
                )
            }
            StageMode::FreeDrag | StageMode::ReturningHome => {
                let (px, py) = self.position.value();
                Rect2::new(
                    AVATAR_COMPACT_WIDTH_PT.mul_add(-0.5, px).round(),
                    AVATAR_COMPACT_HEIGHT_PT.mul_add(-0.5, py).round(),
                    AVATAR_COMPACT_WIDTH_PT,
                    AVATAR_COMPACT_HEIGHT_PT,
                )
            }
            StageMode::WindowPerch => {
                let rim_top_y = if self.is_above_rim() {
                    self.perch_target.y - PERCH_STAGE_ABOVE_RIM_PT
                } else {
                    self.perch_target.y - 16.0
                };
                let bar_active = matches!(self.perch_ui, PerchUiState::ComposerOpen)
                    || self.bar_morph.value() > 0.005
                    || self.bar_morph.target() > 0.005;
                let active_panel_h = self.max_active_panel_height();
                if !bar_active && active_panel_h.is_none() {
                    let settled_x = AVATAR_COMPACT_WIDTH_PT.mul_add(-0.5, self.perch_target.x);
                    let (px, py) = self.position.value();
                    let x = settled_x
                        .clamp(px + 22.0 - AVATAR_COMPACT_WIDTH_PT, px - 22.0)
                        .round();
                    let y = rim_top_y
                        .clamp(py + 22.0 - AVATAR_COMPACT_HEIGHT_PT, py - 22.0)
                        .round();
                    return Rect2::new(x, y, AVATAR_COMPACT_WIDTH_PT, AVATAR_COMPACT_HEIGHT_PT);
                }
                let (px, py) = self.position.value();
                let bar_cx = self.bar_center().x;
                let (cat_pad_x, cat_pad_y) = if self.dock_transitioning {
                    (48.0, 36.0)
                } else {
                    (22.0, 22.0)
                };
                let left_x = (self.perch_target.x - 48.0)
                    .min(bar_cx - PERCH_EXPANDED_HALF_WIDTH_PT)
                    .min(px - cat_pad_x)
                    .round();
                let right_x = (self.perch_target.x + 48.0)
                    .max(bar_cx + PERCH_EXPANDED_HALF_WIDTH_PT)
                    .max(px + cat_pad_x)
                    .round();
                let base_top = rim_top_y.min(py - cat_pad_y);
                let base_bottom = (rim_top_y + AVATAR_COMPACT_HEIGHT_PT).max(py + cat_pad_y);
                let (top_y, bottom_y) = active_panel_h.map_or_else(
                    || (base_top.round(), base_bottom.round()),
                    |panel_h| {
                        let panel_top = self.popover_top_y();
                        (
                            base_top.min(panel_top - 8.0).round(),
                            base_bottom.max(panel_top + panel_h + 12.0).round(),
                        )
                    },
                );
                Rect2::new(
                    left_x,
                    top_y,
                    (right_x - left_x).max(1.0),
                    (bottom_y - top_y).max(1.0),
                )
            }
        }
    }

    /// Returns whether `pt` hits the visible Avatar cat/bar or an active panel inside the stage
    /// envelope, leaving transparent margins beside the cat click-through.
    #[must_use]
    pub fn contains_interactive_point(&self, pt: Point2) -> bool {
        if self.mode == StageMode::Hidden
            || (self.occluded && self.mode == StageMode::WindowPerch)
            || !self.stage_envelope().contains(pt)
        {
            return false;
        }
        if self.mode == StageMode::FreeDrag {
            return true;
        }
        if self.cat_hit_rect().contains(pt) {
            return true;
        }
        if self.mode != StageMode::WindowPerch {
            return false;
        }
        let bar_cx = self.bar_center().x;
        let panel_y = self.popover_top_y();
        if self.menu_open {
            let menu = Rect2::new(
                MENU_HIT_WIDTH_PT.mul_add(-0.5, bar_cx),
                panel_y,
                MENU_HIT_WIDTH_PT,
                self.menu_hit_height_pt,
            );
            return menu.contains(pt);
        }
        if self.menu_visible() {
            return false;
        }
        let reply_active = self.reply_visible
            && matches!(
                self.perch_ui,
                PerchUiState::ReplyVisible | PerchUiState::Working | PerchUiState::ComposerOpen
            );
        if reply_active {
            let reply = Rect2::new(
                REPLY_HIT_WIDTH_PT.mul_add(-0.5, bar_cx),
                panel_y,
                REPLY_HIT_WIDTH_PT,
                self.reply_hit_height_pt,
            );
            if reply.contains(pt) {
                return true;
            }
        }
        if self.perch_ui == PerchUiState::PermissionPrompt {
            let panel = Rect2::new(
                PERMISSION_HIT_WIDTH_PT.mul_add(-0.5, bar_cx),
                panel_y,
                PERMISSION_HIT_WIDTH_PT,
                self.permission_hit_height_pt,
            );
            return panel.contains(pt);
        }
        false
    }

    fn visual_cat_center(&self) -> Point2 {
        let (px, py) = self.position.value();
        if self.mode == StageMode::WindowPerch {
            let bar_center = self.bar_center();
            let morph = self.bar_morph();
            Point2::new(
                (bar_center.x - px).mul_add(morph, px),
                (bar_center.y - py).mul_add(morph, py),
            )
        } else {
            Point2::new(px, py)
        }
    }

    /// Returns the compact screen-space bounding rectangle of Haru's cat tab or morphed bar.
    #[must_use]
    pub fn cat_hit_rect(&self) -> Rect2 {
        match self.mode {
            StageMode::Hidden | StageMode::FreeDrag | StageMode::ReturningHome => {
                let (cx, cy) = self.position.value();
                Rect2::new(
                    FREE_CAT_HIT_WIDTH_PT.mul_add(-0.5, cx),
                    FREE_CAT_HIT_HEIGHT_PT.mul_add(-0.5, cy),
                    FREE_CAT_HIT_WIDTH_PT,
                    FREE_CAT_HIT_HEIGHT_PT,
                )
            }
            StageMode::WindowPerch => {
                let center = self.visual_cat_center();
                let morph = self.bar_morph();
                let width = (PERCH_BAR_WIDTH_PT - PERCH_TAB_HIT_WIDTH_PT)
                    .mul_add(morph, PERCH_TAB_HIT_WIDTH_PT);
                Rect2::new(
                    width.mul_add(-0.5, center.x),
                    PERCH_BAR_HEIGHT_PT.mul_add(-0.5, center.y),
                    width,
                    PERCH_BAR_HEIGHT_PT,
                )
            }
        }
    }

    /// Produces an immutable snapshot for the renderer and UI components.
    #[must_use]
    pub fn snapshot(&self) -> StageSnapshot {
        let bar_center = self.bar_center();
        let morph = self.bar_morph();
        let cat_center = self.visual_cat_center();
        let gaze_offset = compute_screen_gaze(cat_center, self.cursor);
        let happy_morph = self.happy_blend.value().clamp(0.0, 1.0);
        let heart_progress = if self.happy_timer_secs > 0.0 {
            (1.0 - self.happy_timer_secs / self.happy_total_secs).clamp(0.0, 1.0)
        } else {
            0.0
        };

        StageSnapshot {
            mode: self.mode,
            perch_ui: self.perch_ui,
            stage_envelope: self.stage_envelope(),
            cat_center,
            bar_center,
            rim_y: self.perch_target.y,
            popover_top_y: self.popover_top_y(),
            above_rim: self.is_above_rim(),
            bridge_anchor: None,
            stretch_ratio: self.stretch.value().clamp(0.0, 1.0),
            bar_morph: morph,
            perch_morph: if self.mode == StageMode::WindowPerch {
                self.perch_settle.value().clamp(0.0, 1.0)
            } else {
                0.0
            },
            ear_emergence: self.ear_emergence.value().clamp(0.0, 1.0),
            ear_tilt_rad: self.ear_tilt.value(),
            gaze_offset,
            happy_morph,
            heart_progress,
            menu_reveal: self.menu_reveal.value().clamp(0.0, 1.0),
            happy_eyes: happy_morph > 0.15,
            turn_in_flight: self.turn_in_flight,
            window_id: self.perched_window_id,
            occluded: self.occluded,
            menu_open: self.menu_open,
            animating: self.is_animating(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_geometry() -> NotchGeometry {
        NotchGeometry {
            screen_bounds: Rect2::new(0.0, 0.0, 1512.0, 982.0),
            home_rect: Rect2::new(664.0, 0.0, 184.0, 32.0),
            usable_top_y: 33.0,
            has_hardware_notch: true,
        }
    }

    #[test]
    fn screen_gaze_tracks_far_cursor_without_clamping_flat() {
        let origin = Point2::new(756.0, 41.0);
        let mid_left = compute_screen_gaze(origin, Point2::new(450.0, 400.0));
        let far_left = compute_screen_gaze(origin, Point2::new(100.0, 520.0));
        let far_right = compute_screen_gaze(origin, Point2::new(1360.0, 520.0));
        assert!(mid_left.x < 0.0 && far_left.x < mid_left.x);
        assert!(far_right.x > 0.7 && far_right.y > 0.4);
    }

    #[test]
    fn notch_host_rest_sleeps_and_cancelled_pull_snaps_back_without_smiling() {
        let geom = test_geometry();
        let rest = geom.rest_center();
        let mut host = NotchHostMachine::new(geom, DEFAULT_DETACH_DISTANCE_PT);
        assert_eq!(host.mode(), NotchHostMode::Rest);
        assert!(!host.is_animating(), "resting notch host sleeps at 0 FPS");
        assert_eq!(host.stage_envelope().width, NOTCH_REST_STAGE_WIDTH_PT);
        assert_eq!(host.stage_envelope().y, geom.screen_bounds.y);
        assert_eq!(host.stage_envelope().height, 58.0);

        host.begin_pull(rest);
        assert!(
            host.update_cursor(Point2::new(rest.x, rest.y + 60.0))
                .is_none()
        );
        host.step(1.0 / 60.0);
        assert_eq!(host.mode(), NotchHostMode::Pulling);
        assert!(host.stage_envelope().width >= NOTCH_HOST_STAGE_WIDTH_PT);
        assert!(host.stage_envelope().height >= NOTCH_HOST_STAGE_HEIGHT_PT);
        let snap = host.snapshot();
        assert!(snap.droplet_center.y - rest.y < 60.0);
        assert!(snap.stretch_ratio > 0.0 && snap.stretch_ratio < 1.0);

        host.release_pull(Point2::new(rest.x, rest.y + 60.0));
        assert_eq!(host.mode(), NotchHostMode::SnapBack);
        for _ in 0..15 {
            host.step(1.0 / 60.0);
            assert!(!host.snapshot().happy_eyes);
            assert_eq!(host.snapshot().happy_morph, 0.0);
        }
        for _ in 0..140 {
            host.step(1.0 / 60.0);
        }
        assert_eq!(host.mode(), NotchHostMode::Rest);
        assert_eq!(host.snapshot().happy_morph, 0.0);
        assert_eq!(host.stage_envelope().width, NOTCH_REST_STAGE_WIDTH_PT);
        assert_eq!(host.stage_envelope().y, geom.screen_bounds.y);
        assert_eq!(host.stage_envelope().height, 58.0);
        assert!(!host.is_animating());
    }

    #[test]
    fn pinch_off_keeps_notch_host_fixed_and_spawns_avatar_cat() {
        let geom = test_geometry();
        let rest = geom.rest_center();
        let mut host = NotchHostMachine::new(geom, 96.0);
        let mut avatar = CompanionMachine::new(geom);
        assert_eq!(avatar.mode(), StageMode::Hidden);
        assert!(!avatar.contains_interactive_point(rest));

        host.begin_pull(rest);
        assert!(
            host.update_cursor(Point2::new(rest.x + 12.0, rest.y + 70.0))
                .is_none()
        );
        host.step(1.0 / 60.0);
        let pre_detach_vel = host.droplet_pos.velocity();

        let cursor = Point2::new(rest.x + 18.0, rest.y + 110.0);
        let spawn = host
            .update_cursor(cursor)
            .expect("pull past threshold must emit PinchOffSpawn");
        assert!((spawn.velocity.1 - pre_detach_vel.1).abs() < f64::EPSILON);
        assert_eq!(host.mode(), NotchHostMode::SnapBack);
        for _ in 0..15 {
            host.step(1.0 / 60.0);
            assert!(!host.snapshot().happy_eyes);
            assert_eq!(host.snapshot().happy_morph, 0.0);
        }

        avatar.spawn_from_pinch_off(spawn, cursor);
        assert_eq!(avatar.mode(), StageMode::FreeDrag);
        assert!(avatar.snapshot().bridge_anchor.is_none());

        let drop = Point2::new(520.0, 140.0);
        avatar.release_pointer(Some((42, drop)));
        avatar.set_perched_window_bounds(Some(Rect2::new(260.0, 140.0, 760.0, 480.0)));
        for _ in 0..60 {
            avatar.step(1.0 / 60.0);
        }
        let perched = avatar.snapshot();
        assert_eq!(perched.mode, StageMode::WindowPerch);
        assert!(perched.above_rim);
        assert!(perched.cat_center.y < drop.y);
        assert_eq!(perched.bar_morph, 0.0);
        assert!((perched.ear_emergence - 1.0).abs() < 0.02);

        let env_idle = perched.stage_envelope;
        assert_eq!(env_idle.width, AVATAR_COMPACT_WIDTH_PT);
        assert_eq!(env_idle.height, AVATAR_COMPACT_HEIGHT_PT);
        avatar.set_perch_ui(PerchUiState::ComposerOpen);
        for _ in 0..60 {
            avatar.step(1.0 / 60.0);
        }
        let morphed = avatar.snapshot();
        assert_eq!(morphed.stage_envelope.width, 356.0);
        assert_eq!(morphed.stage_envelope.height, AVATAR_COMPACT_HEIGHT_PT);
        assert!((morphed.bar_morph - 1.0).abs() < 0.01);
        assert!(morphed.ear_emergence < 0.02);
        let bar_hit = avatar.cat_hit_rect();
        assert_eq!(bar_hit.width, PERCH_BAR_WIDTH_PT);
        assert_eq!(bar_hit.height, PERCH_BAR_HEIGHT_PT);
        assert!(avatar.contains_interactive_point(morphed.bar_center));

        avatar.set_perch_ui(PerchUiState::Idle);
        for _ in 0..60 {
            avatar.step(1.0 / 60.0);
        }
        assert_eq!(avatar.stage_envelope().width, AVATAR_COMPACT_WIDTH_PT);
        assert_eq!(avatar.stage_envelope().height, AVATAR_COMPACT_HEIGHT_PT);

        avatar.undock_to_free_drag(Point2::new(540.0, 150.0));
        assert_eq!(avatar.mode(), StageMode::FreeDrag);
        assert!(avatar.is_in_notch_return_zone(Point2::new(756.0, 40.0)));
        assert!(!avatar.is_in_notch_return_zone(Point2::new(756.0, 90.0)));
    }

    #[test]
    fn absorb_handoff_and_popover_transitions_work() {
        let geom = test_geometry();
        let rest = geom.rest_center();
        let mut host = NotchHostMachine::new(geom, 96.0);
        let mut avatar = CompanionMachine::new(geom);
        avatar.spawn_from_pinch_off(
            PinchOffSpawn {
                center: Point2::new(rest.x, rest.y + 120.0),
                velocity: (0.0, 0.0),
            },
            Point2::new(rest.x, rest.y + 140.0),
        );
        avatar.return_home();
        let mut handoff = None;
        for _ in 0..120 {
            avatar.step(1.0 / 60.0);
            if let Some(h) = avatar.take_absorb_handoff() {
                handoff = Some(h);
                break;
            }
        }
        assert_eq!(avatar.mode(), StageMode::Hidden);
        let handoff = handoff.expect("returning avatar must emit AbsorbHandoff");
        host.begin_absorb(handoff);
        assert_eq!(host.mode(), NotchHostMode::Absorbing);
        let mut saw_smile = false;
        for _ in 0..160 {
            host.step(1.0 / 60.0);
            saw_smile |= host.snapshot().happy_morph > 0.7;
        }
        assert!(saw_smile, "absorb settle must bloom a happy crescent smile");
        assert_eq!(host.mode(), NotchHostMode::Rest);
        assert!(!host.is_animating());

        host.set_popover_hit_height(290.0);
        host.set_popover_open(true);
        assert_eq!(host.stage_envelope().width, NOTCH_POPOVER_STAGE_WIDTH_PT);
        assert_eq!(
            host.stage_envelope().height,
            NOTCH_HOST_POPOVER_STAGE_HEIGHT_PT
        );
        let rest = geom.rest_center();
        let panel = host.popover_panel_rect().expect("open panel rect");
        assert!(panel.height >= 290.0 && panel.height < 350.0);
        let panel_pt = Point2::new(panel.center_x(), panel.y + 40.0);
        let side_gap_pt = Point2::new(rest.x + 120.0, rest.y);
        assert!(host.contains_interactive_point(rest));
        assert!(host.contains_interactive_point(panel_pt));
        assert!(
            !host.contains_interactive_point(side_gap_pt),
            "transparent space beside the cat must remain click-through"
        );
        for _ in 0..30 {
            host.step(1.0 / 60.0);
        }
        assert!((host.popover_reveal() - 1.0).abs() < 0.01);
        host.set_popover_open(false);
        assert!(host.popover_panel_rect().is_none());
        assert!(
            !host.contains_interactive_point(panel_pt),
            "closing popover must immediately release panel hit area"
        );
        assert!(host.popover_visible(), "exit transition keeps window tall");
        for _ in 0..30 {
            host.step(1.0 / 60.0);
        }
        assert!(!host.popover_visible());
        assert_eq!(host.stage_envelope().width, NOTCH_REST_STAGE_WIDTH_PT);
        assert_eq!(host.stage_envelope().y, geom.screen_bounds.y);
        assert_eq!(host.stage_envelope().height, 58.0);
    }

    #[test]
    fn pat_happy_bounce_never_triggers_ferrofluid_stretch() {
        let geom = test_geometry();
        let rest = geom.rest_center();
        let mut host = NotchHostMachine::new(geom, DEFAULT_DETACH_DISTANCE_PT);

        host.trigger_happy_bounce(HAPPY_SQUINT_SECS);
        let mut max_happy = 0.0_f64;
        for _ in 0..100 {
            assert_eq!(host.mode(), NotchHostMode::Rest);
            let snap = host.snapshot();
            assert_eq!(snap.stretch_ratio, 0.0);
            assert!((snap.droplet_center.y - rest.y).abs() < f64::EPSILON);
            max_happy = max_happy.max(snap.happy_morph);
            host.step(1.0 / 60.0);
        }
        assert!(max_happy > 0.8, "happy smile should bloom on pat");
        assert!(!host.is_animating());
    }

    #[test]
    fn pull_tracks_cursor_horizontally_and_detaches_close_to_cursor() {
        let geom = test_geometry();
        let rest = geom.rest_center();
        // Pat jitter (< 12pt) stays ignored; radial drags in any direction enter Pulling.
        assert!(!NotchHostMachine::should_begin_pull(
            rest,
            Point2::new(rest.x + 6.0, rest.y + 8.0),
        ));
        assert!(NotchHostMachine::should_begin_pull(
            rest,
            Point2::new(rest.x + 14.0, rest.y),
        ));
        assert!(NotchHostMachine::should_begin_pull(
            rest,
            Point2::new(rest.x - 16.0, rest.y + 4.0),
        ));
        assert!(NotchHostMachine::should_begin_pull(
            rest,
            Point2::new(rest.x + 16.0, rest.y - 6.0),
        ));

        for sign in [-1.0_f64, 1.0_f64] {
            let mut host = NotchHostMachine::new(geom, DEFAULT_DETACH_DISTANCE_PT);
            host.begin_pull(rest);
            let mid_cursor = Point2::new(sign.mul_add(55.0, rest.x), rest.y);
            assert!(host.update_cursor(mid_cursor).is_none());
            for _ in 0..20 {
                host.step(1.0 / 60.0);
            }
            let mid = host.snapshot();
            let lateral_dx = sign * (mid.droplet_center.x - rest.x);
            assert!(
                lateral_dx > 24.0 && lateral_dx < 42.0,
                "horizontal pull must hold back with elastic resistance (dx={lateral_dx})"
            );
            assert!(
                mid.droplet_center.y >= geom.home_rect.bottom() + 11.0,
                "lateral pull under bezel must keep ears below home_rect.bottom() (y={})",
                mid.droplet_center.y
            );
            let detach_cursor = Point2::new(sign.mul_add(98.0, rest.x), rest.y);
            for _ in 0..20 {
                let _ = host.update_cursor(Point2::new(sign.mul_add(92.0, rest.x), rest.y));
                host.step(1.0 / 60.0);
            }
            let spawn = host
                .update_cursor(detach_cursor)
                .expect("horizontal pull past detach threshold must pinch off");
            let gap = spawn.center.distance_to(detach_cursor);
            assert!(
                gap > 20.0 && gap < 52.0,
                "sideways pinch-off must retain meniscus tension before snapping (gap={gap})"
            );
            let mut avatar = CompanionMachine::new(geom);
            avatar.spawn_from_pinch_off(spawn, detach_cursor);
            assert!(avatar.snapshot().stretch_ratio > 0.25);
            for _ in 0..15 {
                avatar.step(1.0 / 60.0);
            }
            let post_gap = avatar.snapshot().cat_center.distance_to(detach_cursor);
            assert!(
                post_gap < 2.5,
                "elastic release must converge crisply onto cursor (post_gap={post_gap})"
            );
        }
    }

    #[test]
    fn upper_right_pull_clears_bezel_and_cancels_upward_pat() {
        let geom = test_geometry();
        let rest = geom.rest_center();
        let mut upper_host = NotchHostMachine::new(geom, DEFAULT_DETACH_DISTANCE_PT);
        upper_host.begin_pull(rest);
        assert!(
            upper_host
                .update_cursor(Point2::new(rest.x + 60.0, 18.0))
                .is_none()
        );
        for _ in 0..20 {
            upper_host.step(1.0 / 60.0);
        }
        assert!(
            upper_host.snapshot().droplet_center.y >= geom.home_rect.bottom() + 10.0,
            "droplet beneath hardware bezel must stay clear of y=32"
        );
        let past_notch = Point2::new(geom.home_rect.right() + 26.0, 18.0);
        let mut spawn = None;
        for step in 1..=16 {
            let t = f64::from(step) / 16.0;
            let cursor = Point2::new(
                (past_notch.x - (rest.x + 60.0)).mul_add(t, rest.x + 60.0),
                18.0,
            );
            if let Some(pinched) = upper_host.update_cursor(cursor) {
                spawn = Some(pinched);
                break;
            }
            upper_host.step(1.0 / 60.0);
        }
        let spawn = spawn.expect("pulling past notch corner must pinch off");
        let mut avatar = CompanionMachine::new(geom);
        avatar.spawn_from_pinch_off(spawn, past_notch);
        for _ in 0..20 {
            avatar.step(1.0 / 60.0);
        }
        let free_snap = avatar.snapshot();
        assert!(
            free_snap.cat_center.y < geom.home_rect.bottom(),
            "Avatar clear of notch side must rise into menu bar (y={})",
            free_snap.cat_center.y
        );
        assert!(
            free_snap.stage_envelope.y <= 0.0,
            "FreeDrag envelope must cover menu bar headroom (y={})",
            free_snap.stage_envelope.y
        );
        assert!(free_snap.stage_envelope.contains(free_snap.cat_center));

        let mut cancel_host = NotchHostMachine::new(geom, DEFAULT_DETACH_DISTANCE_PT);
        cancel_host.begin_pull(rest);
        assert!(
            cancel_host
                .update_cursor(Point2::new(rest.x + 90.0, rest.y - 25.0))
                .is_none()
        );
        cancel_host.release_pull(Point2::new(rest.x + 90.0, rest.y - 25.0));
        assert!(!cancel_host.snapshot().happy_eyes);
        assert_eq!(cancel_host.snapshot().happy_morph, 0.0);
        assert!(!NotchHostMachine::should_record_pat_on_release(
            rest,
            Point2::new(rest.x + 84.0, rest.y - 25.0),
        ));
        assert!(!NotchHostMachine::should_record_pat_on_release(
            rest,
            Point2::new(rest.x + 12.0, rest.y),
        ));
        assert!(NotchHostMachine::should_record_pat_on_release(
            rest,
            Point2::new(rest.x + 8.0, rest.y + 8.0),
        ));
        // An active pull ignores an incoming absorb handoff rather than stranding pointer capture.
        cancel_host.begin_pull(rest);
        cancel_host.begin_absorb(AbsorbHandoff {
            center: Point2::new(rest.x, rest.y + 15.0),
            velocity: (0.0, -40.0),
        });
        assert_eq!(cancel_host.mode(), NotchHostMode::Pulling);
    }

    #[test]
    fn bezel_spring_clamp_upper_display_and_min_detach_distance() {
        let geom = test_geometry();
        let rest = geom.rest_center();
        // Final mouse-up inside the menu bar cancels Pat even if the last drag event was lower.
        let mut stale_host = NotchHostMachine::new(geom, DEFAULT_DETACH_DISTANCE_PT);
        stale_host.begin_pull(rest);
        assert!(
            stale_host
                .update_cursor(Point2::new(rest.x + 60.0, rest.y + 12.0))
                .is_none()
        );
        stale_host.release_pull(Point2::new(rest.x + 60.0, 18.0));
        assert!(!stale_host.snapshot().happy_eyes);
        assert_eq!(stale_host.snapshot().happy_morph, 0.0);
        // Valid minimum detach_distance_pt (25pt) is respected instead of clamped up to 28/96pt.
        let mut short_cfg_host = NotchHostMachine::new(geom, 25.0);
        short_cfg_host.begin_pull(rest);
        assert!(
            short_cfg_host
                .update_cursor(Point2::new(rest.x, rest.y + 25.0))
                .is_some(),
            "configured 25pt detach threshold must pinch off at 25pt"
        );
        // Sweeping horizontally between two valid menu-bar endpoints never crosses the camera bezel.
        let mut bezel_avatar = CompanionMachine::new(geom);
        bezel_avatar.spawn_from_pinch_off(
            PinchOffSpawn {
                center: Point2::new(880.0, 14.0),
                velocity: (0.0, 0.0),
            },
            Point2::new(880.0, 14.0),
        );
        bezel_avatar.update_pointer(Point2::new(632.0, 14.0));
        for _ in 0..40 {
            bezel_avatar.step(1.0 / 60.0);
            let pos = bezel_avatar.snapshot().cat_center;
            if pos.x > geom.home_rect.x && pos.x < geom.home_rect.right() {
                assert!(
                    pos.y >= geom.home_rect.bottom() + 10.0,
                    "interpolated avatar crossed inside camera bezel at ({}, {})",
                    pos.x,
                    pos.y
                );
            }
        }
        // Upper secondary display (y = -900..0) stays unclamped, ignores notch return, and spans
        // both displays while returning home.
        let upper_display = Rect2::new(0.0, -900.0, 1440.0, 900.0);
        let mut upper_avatar = CompanionMachine::new(geom);
        upper_avatar.set_active_display_bounds(upper_display);
        upper_avatar.spawn_from_pinch_off(
            PinchOffSpawn {
                center: Point2::new(756.0, -400.0),
                velocity: (0.0, 0.0),
            },
            Point2::new(756.0, -400.0),
        );
        for _ in 0..10 {
            upper_avatar.step(1.0 / 60.0);
        }
        assert!(
            upper_avatar.snapshot().cat_center.y < -300.0,
            "upper secondary display must not clamp avatar down to primary screen"
        );
        assert!(
            !upper_avatar.is_in_notch_return_zone(Point2::new(756.0, -400.0)),
            "upper secondary display must not satisfy primary notch return zone"
        );
        upper_avatar.return_home();
        for _ in 0..20 {
            upper_avatar.step(1.0 / 60.0);
            let ret_env = upper_avatar.stage_envelope();
            assert_eq!(ret_env.width, AVATAR_COMPACT_WIDTH_PT);
            assert_eq!(ret_env.height, AVATAR_COMPACT_HEIGHT_PT);
            assert!(ret_env.contains(upper_avatar.snapshot().cat_center));
        }
    }

    #[test]
    fn docking_glides_and_morphs_hood_without_envelope_jump() {
        let geom = test_geometry();
        let rest = geom.rest_center();
        let mut avatar = CompanionMachine::new(geom);
        avatar.spawn_from_pinch_off(
            PinchOffSpawn {
                center: Point2::new(rest.x + 40.0, 260.0),
                velocity: (900.0, -300.0),
            },
            Point2::new(rest.x + 40.0, 260.0),
        );
        let drag_env = avatar.stage_envelope();
        assert_eq!(drag_env.width, AVATAR_COMPACT_WIDTH_PT);
        assert_eq!(drag_env.height, AVATAR_COMPACT_HEIGHT_PT);
        let drop = Point2::new(520.0, 140.0);
        avatar.release_pointer(Some((42, drop)));
        let start_snap = avatar.snapshot();
        assert_eq!(start_snap.mode, StageMode::WindowPerch);
        assert_eq!(start_snap.stage_envelope.width, AVATAR_COMPACT_WIDTH_PT);
        assert_eq!(start_snap.stage_envelope.height, AVATAR_COMPACT_HEIGHT_PT);
        assert_eq!(start_snap.perch_morph, 0.0);

        let mut prev_morph = 0.0;
        let mut max_overshoot_x = 0.0_f64;
        for _ in 0..60 {
            avatar.step(1.0 / 60.0);
            let snap = avatar.snapshot();
            assert!(snap.perch_morph + 1e-4 >= prev_morph);
            prev_morph = snap.perch_morph;
            if snap.cat_center.x < drop.x {
                max_overshoot_x = max_overshoot_x.max(drop.x - snap.cat_center.x);
            }
        }
        assert!(max_overshoot_x < 4.0, "docking must not whip past target X");
        let settled = avatar.snapshot();
        assert!((settled.perch_morph - 1.0).abs() < 0.01);
        assert!((settled.cat_center.x - drop.x).abs() < 0.5);
        assert_eq!(settled.stage_envelope.width, AVATAR_COMPACT_WIDTH_PT);
        assert_eq!(settled.stage_envelope.height, AVATAR_COMPACT_HEIGHT_PT);
    }

    #[test]
    fn avatar_point_hit_test_excludes_margins_offstage_and_flips_near_bottom() {
        let geom = test_geometry();
        let mut avatar = CompanionMachine::new(geom);
        avatar.spawn_from_pinch_off(
            PinchOffSpawn {
                center: Point2::new(620.0, 220.0),
                velocity: (0.0, 0.0),
            },
            Point2::new(620.0, 220.0),
        );
        avatar.release_pointer(Some((42, Point2::new(620.0, 220.0))));
        for _ in 0..60 {
            avatar.step(1.0 / 60.0);
        }
        avatar.set_permission_hit_height(150.0);
        avatar.set_perch_ui(PerchUiState::PermissionPrompt);
        let snap = avatar.snapshot();
        assert!(avatar.contains_interactive_point(snap.cat_center));
        assert!(
            !avatar.contains_interactive_point(Point2::new(
                snap.cat_center.x + 120.0,
                snap.cat_center.y
            )),
            "transparent space beside the collapsed cat must stay click-through"
        );
        assert!(
            avatar.contains_interactive_point(Point2::new(
                snap.bar_center.x,
                snap.popover_top_y + 40.0
            ))
        );
        assert!(
            !avatar.contains_interactive_point(Point2::new(
                snap.bar_center.x,
                snap.popover_top_y + 200.0
            )),
            "trimmed permission hit height must not capture clicks past the pills"
        );
        assert!(!avatar.contains_interactive_point(Point2::new(snap.bar_center.x, 2000.0)));

        // Perched near the bottom edge flips the popover above the cat.
        avatar.sync_perched_anchor(Point2::new(620.0, 900.0), false);
        for _ in 0..60 {
            avatar.step(1.0 / 60.0);
        }
        let bottom_snap = avatar.snapshot();
        assert!(
            bottom_snap.popover_top_y < 900.0 - 40.0,
            "popover must flip above the rim near display bottom"
        );
        assert!(
            bottom_snap.stage_envelope.contains(Point2::new(
                bottom_snap.bar_center.x,
                bottom_snap.popover_top_y
            )),
            "flipped popover must stay inside stage envelope"
        );
    }

    #[test]
    fn secondary_display_rim_and_composer_morph_hit_rect_stay_aligned() {
        let geom = test_geometry();
        let mut avatar = CompanionMachine::new(geom);
        let secondary = Rect2::new(0.0, 925.0, 1440.0, 875.0);
        avatar.set_active_display_bounds(secondary);
        avatar.spawn_from_pinch_off(
            PinchOffSpawn {
                center: Point2::new(500.0, 940.0),
                velocity: (0.0, 0.0),
            },
            Point2::new(500.0, 940.0),
        );
        avatar.release_pointer(Some((99, Point2::new(500.0, 925.0))));
        for _ in 0..60 {
            avatar.step(1.0 / 60.0);
        }
        let snap = avatar.snapshot();
        assert!(!snap.above_rim);
        assert!((snap.cat_center.y - 937.0).abs() < 0.2);
        assert!(snap.stage_envelope.contains(snap.cat_center));
        assert!(
            snap.cat_center.y >= snap.stage_envelope.y + 10.0,
            "secondary-display cat center must stay inside the downward hood stage"
        );
        // Moving an already-settled anchor snaps cleanly without restarting the spring.
        avatar.sync_perched_anchor(Point2::new(620.0, 945.0), false);
        assert!(!avatar.has_non_orbit_animation());
        assert!((avatar.snapshot().cat_center.x - 620.0).abs() < 1e-6);

        // At intermediate composer morph (~0.25..0.55), hit width interpolates smoothly rather
        // than jumping straight to 316pt.
        avatar.set_perch_ui(PerchUiState::ComposerOpen);
        for _ in 0..2 {
            avatar.step(1.0 / 60.0);
        }
        let mid_snap = avatar.snapshot();
        let mid_hit = avatar.cat_hit_rect();
        assert!(mid_snap.bar_morph > 0.1 && mid_snap.bar_morph < 0.8);
        assert!(mid_hit.width > PERCH_TAB_HIT_WIDTH_PT + 10.0);
        assert!(mid_hit.width < PERCH_BAR_WIDTH_PT - 40.0);
        assert!((mid_hit.center_x() - mid_snap.cat_center.x).abs() < 1e-6);
    }

    #[test]
    fn notch_return_zone_and_overlap_avoidance_protect_top_flush_redock() {
        let geom = test_geometry();
        let rest = geom.rest_center();
        let avatar = CompanionMachine::new(geom);

        // Actual notch tab and camera cutout return home.
        assert!(avatar.is_in_notch_return_zone(Point2::new(756.0, 38.0)));
        assert!(avatar.is_in_notch_return_zone(Point2::new(700.0, 20.0)));
        // Central titlebar bands beside or below the black notch lip stay dockable.
        for x in [620.0, 660.0, 710.0, 800.0, 850.0, 890.0] {
            assert!(
                !avatar.is_in_notch_return_zone(Point2::new(x, 46.0)),
                "top-flush titlebar point ({x}, 46) must not trigger notch return"
            );
        }
        for y in [52.0, 62.0, 85.0] {
            assert!(
                !avatar.is_in_notch_return_zone(Point2::new(756.0, y)),
                "below-lip titlebar point (756, {y}) must not trigger notch return"
            );
        }

        let max_win = Rect2::new(0.0, 33.0, 1512.0, 873.0);
        let nudged_left = avatar.avoid_notch_tab_overlap(Point2::new(750.0, 33.0), max_win);
        assert!(
            nudged_left.x <= rest.x - NOTCH_PERCH_CLEARANCE_HALF_WIDTH_PT + 1e-6,
            "expected left nudge clear of Notch Host, got {}",
            nudged_left.x
        );
        let nudged_right = avatar.avoid_notch_tab_overlap(Point2::new(756.0, 33.0), max_win);
        assert!(
            nudged_right.x >= rest.x + NOTCH_PERCH_CLEARANCE_HALF_WIDTH_PT - 1e-6,
            "expected right nudge clear of Notch Host, got {}",
            nudged_right.x
        );

        let floating = Rect2::new(238.0, 131.0, 1138.0, 682.0);
        let kept = avatar.avoid_notch_tab_overlap(Point2::new(756.0, 131.0), floating);
        assert_eq!(kept, Point2::new(756.0, 131.0));

        // Opening ComposerBar on a top-flush perch slides the 316×34 bar clear of Notch Host.
        let mut composer_avatar = CompanionMachine::new(geom);
        composer_avatar.set_perched_window_bounds(Some(max_win));
        composer_avatar.spawn_from_pinch_off(
            PinchOffSpawn {
                center: Point2::new(688.0, 45.0),
                velocity: (0.0, 0.0),
            },
            Point2::new(688.0, 45.0),
        );
        composer_avatar.release_pointer(Some((77, Point2::new(688.0, 33.0))));
        composer_avatar.set_perched_window_bounds(Some(max_win));
        composer_avatar.set_perch_ui(PerchUiState::ComposerOpen);
        for _ in 0..60 {
            composer_avatar.step(1.0 / 60.0);
        }
        let bar_hit = composer_avatar.cat_hit_rect();
        let host = NotchHostMachine::new(geom, DEFAULT_DETACH_DISTANCE_PT);
        let nh_hit = host.cat_hit_rect();
        let bar_overlaps_notch = bar_hit.x < nh_hit.right()
            && bar_hit.right() > nh_hit.x
            && bar_hit.y < nh_hit.bottom()
            && bar_hit.bottom() > nh_hit.y;
        assert!(
            !bar_overlaps_notch,
            "expanded composer {bar_hit:?} must not overlap notch host {nh_hit:?}"
        );

        // Return anticipation resets cleanly when Avatar moves away or is cancelled.
        let mut host = NotchHostMachine::new(geom, DEFAULT_DETACH_DISTANCE_PT);
        host.anticipate_return(Point2::new(rest.x, rest.y + 40.0));
        assert!(host.droplet_pos.y.target() > rest.y);
        assert!(host.stretch.target() > 0.0);
        host.anticipate_return(Point2::new(rest.x, rest.y + 400.0));
        assert_eq!(
            (host.droplet_pos.x.target(), host.droplet_pos.y.target()),
            (rest.x, rest.y)
        );
        assert_eq!(host.stretch.target(), 0.0);

        host.anticipate_return(Point2::new(rest.x, rest.y + 40.0));
        host.cancel_return_anticipation();
        assert_eq!(
            (host.droplet_pos.x.target(), host.droplet_pos.y.target()),
            (rest.x, rest.y)
        );
        assert_eq!(host.stretch.target(), 0.0);
    }

    #[test]
    fn merge_cushion_resists_free_drag_and_coalesces_viscously() {
        let geom = test_geometry();
        let rest = geom.rest_center();
        let mut host = NotchHostMachine::new(geom, DEFAULT_DETACH_DISTANCE_PT);
        let mut avatar = CompanionMachine::new(geom);
        avatar.spawn_from_pinch_off(
            PinchOffSpawn {
                center: Point2::new(rest.x, rest.y + 120.0),
                velocity: (0.0, 0.0),
            },
            Point2::new(rest.x, rest.y + 120.0),
        );
        for _ in 0..30 {
            avatar.step(1.0 / 60.0);
        }

        // Pressing Avatar to rest holds it back on a viscous cushion while NotchHost bulges.
        avatar.update_pointer(rest);
        host.anticipate_merge(avatar.snapshot().cat_center);
        for _ in 0..24 {
            avatar.step(1.0 / 60.0);
            host.step(1.0 / 60.0);
        }
        let held_av = avatar.snapshot();
        let held_nh = host.snapshot();
        assert!(
            held_av.cat_center.y - rest.y >= 10.0,
            "merge cushion must hold Avatar out from notch lip (dy={})",
            held_av.cat_center.y - rest.y
        );
        assert!(held_av.stretch_ratio > 0.15);
        assert!(held_nh.stretch_ratio > 0.0);
        assert_eq!(held_nh.happy_morph, 0.0);

        // Pulling back outside the return zone relaxes NotchHost cleanly to rest.
        avatar.update_pointer(Point2::new(rest.x, rest.y + 140.0));
        host.cancel_return_anticipation();
        for _ in 0..60 {
            avatar.step(1.0 / 60.0);
            host.step(1.0 / 60.0);
        }
        assert_eq!(host.snapshot().stretch_ratio, 0.0);
        assert_eq!(avatar.snapshot().stretch_ratio, 0.0);

        // Releasing in the merge zone keeps NotchHost coalescing visibly past frame 8 (~133ms).
        avatar.update_pointer(rest);
        for _ in 0..24 {
            avatar.step(1.0 / 60.0);
        }
        avatar.release_pointer(None);
        let mut handoff = None;
        for _ in 0..60 {
            avatar.step(1.0 / 60.0);
            if let Some(h) = avatar.take_absorb_handoff() {
                handoff = Some(h);
                break;
            }
        }
        host.begin_absorb(handoff.expect("release in merge zone must emit AbsorbHandoff"));
        for _ in 0..8 {
            host.step(1.0 / 60.0);
        }
        assert_eq!(host.mode(), NotchHostMode::Absorbing);
        assert!(
            host.snapshot().stretch_ratio > 0.20,
            "coalescence draw-in must remain visibly stretched after 133ms (stretch={})",
            host.snapshot().stretch_ratio
        );
        for _ in 0..160 {
            host.step(1.0 / 60.0);
        }
        assert_eq!(host.mode(), NotchHostMode::Rest);
        assert!(!host.is_animating());

        // First-event pinch-off while springs are settled transitions directly to Rest.
        host.begin_pull(rest);
        assert!(
            host.update_cursor(Point2::new(rest.x, rest.y + 120.0))
                .is_some()
        );
        assert_eq!(host.mode(), NotchHostMode::Rest);

        // Near-center handoff from above still starts absorption below the camera housing.
        host.begin_absorb(AbsorbHandoff {
            center: Point2::new(rest.x, rest.y - 1.0),
            velocity: (0.0, -20.0),
        });
        assert!(
            host.snapshot().droplet_center.y >= rest.y + 10.0,
            "absorb start must clear bezel below notch lip (y={})",
            host.snapshot().droplet_center.y
        );

        // Undocking straight into the merge zone applies cushion, stretch, and ear targets.
        avatar.undock_to_free_drag(rest);
        assert!(avatar.position.y.target() > rest.y + 10.0);
        assert!(avatar.stretch.target() > 0.15);
    }

    #[test]
    fn tight_envelopes_clamp_right_edge_mid_dock_short_reply_and_menu_return() {
        let geom = test_geometry();
        let mut avatar = CompanionMachine::new(geom);

        // 1. Narrow window at right screen border keeps composer inside display bounds.
        avatar.spawn_from_pinch_off(
            PinchOffSpawn {
                center: Point2::new(1380.0, 200.0),
                velocity: (0.0, 0.0),
            },
            Point2::new(1380.0, 200.0),
        );
        avatar.set_perched_window_bounds(Some(Rect2::new(1292.0, 200.0, 220.0, 400.0)));
        avatar.release_pointer(Some((55, Point2::new(1380.0, 200.0))));
        assert!(
            PERCH_BAR_WIDTH_PT.mul_add(0.5, avatar.bar_center().x)
                <= geom.screen_bounds.right() - 12.0
        );

        // 2. Opening ComposerOpen mid-dock snaps position so cat stays inside stage_envelope.
        avatar.set_perch_ui(PerchUiState::ComposerOpen);
        let comp_snap = avatar.snapshot();
        assert!(comp_snap.stage_envelope.contains(comp_snap.cat_center));
        assert!(avatar.contains_interactive_point(comp_snap.cat_center));

        // 3. Short reply trims hit region and leaves transparent space below click-through.
        avatar.set_perch_ui(PerchUiState::ReplyVisible);
        avatar.set_reply_visible(true);
        avatar.set_reply_hit_height(52.0);
        for _ in 0..40 {
            avatar.step(1.0 / 60.0);
        }
        let reply_snap = avatar.snapshot();
        assert!(reply_snap.stage_envelope.height < 140.0);
        assert!(avatar.contains_interactive_point(Point2::new(
            reply_snap.bar_center.x,
            reply_snap.popover_top_y + 24.0
        )));
        assert!(!avatar.contains_interactive_point(Point2::new(
            reply_snap.bar_center.x,
            reply_snap.popover_top_y + 90.0
        )));

        // 4. Returning home from open menu immediately snaps menu_reveal to 0.0.
        avatar.set_menu_open(true);
        for _ in 0..20 {
            avatar.step(1.0 / 60.0);
        }
        assert!(avatar.menu_visible());
        avatar.return_home();
        assert!(!avatar.menu_visible());
        assert_eq!(avatar.snapshot().menu_reveal, 0.0);
    }

    #[test]
    fn top_pinned_composer_cycle_keeps_exact_vertical_envelope() {
        let geom = test_geometry();
        let mut avatar = CompanionMachine::new(geom);
        avatar.spawn_from_pinch_off(
            PinchOffSpawn {
                center: Point2::new(1009.0, 45.0),
                velocity: (0.0, 0.0),
            },
            Point2::new(1009.0, 45.0),
        );
        avatar.set_perched_window_bounds(Some(Rect2::new(0.0, 33.0, 1512.0, 873.0)));
        avatar.release_pointer(Some((77, Point2::new(1009.0, 33.0))));
        for _ in 0..80 {
            avatar.step(1.0 / 60.0);
        }
        let idle_env = avatar.snapshot().stage_envelope;
        assert_eq!(idle_env.y, 17.0);
        assert_eq!(idle_env.width, AVATAR_COMPACT_WIDTH_PT);
        assert_eq!(idle_env.height, AVATAR_COMPACT_HEIGHT_PT);

        avatar.set_perch_ui(PerchUiState::ComposerOpen);
        for _ in 0..45 {
            avatar.step(1.0 / 60.0);
            let env = avatar.snapshot().stage_envelope;
            assert_eq!(env.y, 17.0);
            assert_eq!(env.height, AVATAR_COMPACT_HEIGHT_PT);
        }

        avatar.set_perch_ui(PerchUiState::Idle);
        for _ in 0..60 {
            avatar.step(1.0 / 60.0);
            let env = avatar.snapshot().stage_envelope;
            assert_eq!(env.y, 17.0);
            assert_eq!(env.height, AVATAR_COMPACT_HEIGHT_PT);
        }
        assert_eq!(avatar.snapshot().stage_envelope, idle_env);
    }
}
