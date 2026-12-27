//! Unconditionally stable analytical damped harmonic oscillator springs.

use std::f64::consts::TAU;

/// Maximum time delta accepted per frame step (50 ms) to prevent jumps after sleep.
pub const MAX_DT_SECS: f64 = 0.05;

/// Default positional settle epsilon in logical points.
const DEFAULT_POS_EPS: f64 = 0.08;

/// Default velocity settle epsilon in logical points per second.
const DEFAULT_VEL_EPS: f64 = 0.25;

/// Critically-damped separator threshold around `zeta == 1.0`.
const CRITICAL_BAND: f64 = 1.0e-4;

/// Physical parameters defining a second-order spring.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SpringParams {
    /// Natural angular frequency `omega_n` in radians per second.
    pub angular_freq: f64,
    /// Damping ratio `zeta` (`0.86..=0.92` gives crisp low-overshoot motion).
    pub damping_ratio: f64,
}

impl SpringParams {
    /// Crisp horizontal morph between the perched cat tab and single-line rim bar.
    pub const BAR_MORPH: Self = Self::from_response_damping(0.22, 0.90);
    /// Slow tactile release when a pressed button surface springs back outward.
    pub const BUTTON_RELEASE: Self = Self::from_response_damping(0.18, 0.94);
    /// Smooth near-critically-damped glide when docking onto a window top rim.
    pub const DOCK_SETTLE: Self = Self::from_response_damping(0.24, 0.94);
    /// Tight pointer-follow spring during free drag.
    pub const DRAG_FOLLOW: Self = Self::from_response_damping(0.14, 0.90);
    /// Smooth emergence or tucking of Haru's rounded ears across mode transitions.
    pub const EAR_EMERGENCE: Self = Self::from_response_damping(0.18, 0.88);
    /// Responsive velocity-coupled tilt for Haru's rounded ears.
    pub const EAR_TILT: Self = Self::from_response_damping(0.16, 0.86);
    /// Fast-tier highlight glide across adjacent list rows.
    pub const FAST_HIGHLIGHT: Self = Self::from_response_damping(0.08, 1.0);
    /// Gentle bloom into happy crescent eyes.
    pub const HAPPY_ENTER: Self = Self::from_response_damping(0.15, 0.84);
    /// Calm critically damped relax back from happy eyes to resting pills.
    pub const HAPPY_EXIT: Self = Self::from_response_damping(0.20, 0.96);
    /// Viscous surface-tension cushion when pressing a detached Avatar Cat into the notch rim.
    pub const MERGE_RESIST: Self = Self::from_response_damping(0.24, 0.94);
    /// Viscous, low-overshoot ferrofluid coalescence draw-in when absorbing a returning Avatar Cat.
    pub const NOTCH_ABSORB: Self = Self::from_response_damping(0.38, 0.92);
    /// Cohesive surface-tension pull spring giving noticeable resistance before pinch-off.
    pub const NOTCH_PULL: Self = Self::from_response_damping(0.21, 0.93);
    /// Weightier notch snap-back after a cancelled pull or pinch-off.
    pub const NOTCH_SNAP: Self = Self::from_response_damping(0.26, 0.89);
    /// Calm landing settle when perching on a window top rim.
    pub const PERCH_SETTLE: Self = Self::from_response_damping(0.22, 0.86);
    /// Moderate-tier popover entrance matching design motion tokens.
    pub const POPOVER_ENTER: Self = Self::from_response_damping(0.16, 0.96);
    /// Crisp faster popover exit matching design motion tokens.
    pub const POPOVER_EXIT: Self = Self::from_response_damping(0.12, 1.0);
    /// Cohesive return glide back to the notch anchor.
    pub const RETURN_HOME: Self = Self::from_response_damping(0.34, 0.93);
    /// Moderate-tier sliding pill travel inside tab and segmented controls.
    pub const SEGMENT_SLIDE: Self = Self::from_response_damping(0.16, 0.95);
    /// Smooth critically-damped arrival fade as incoming tab text glides into place.
    pub const TAB_FADE_IN: Self = Self::from_response_damping(0.18, 1.0);
    /// Fast critically-damped exit dissolve so outgoing tab text clears ahead of height collapse.
    pub const TAB_FADE_OUT: Self = Self::from_response_damping(0.075, 1.0);
    /// Slow-tier near-critically-damped horizontal and height glide for full tab panes.
    pub const TAB_PANE_SLIDE: Self = Self::from_response_damping(0.24, 0.98);

    /// Constructs spring parameters from response duration (seconds) and damping ratio.
    #[must_use]
    pub const fn from_response_damping(response_secs: f64, damping_ratio: f64) -> Self {
        let clamped_response = if response_secs > 0.01 {
            response_secs
        } else {
            0.01
        };
        let clamped_damping = if damping_ratio > 0.0 {
            damping_ratio
        } else {
            0.0
        };
        Self {
            angular_freq: TAU / clamped_response,
            damping_ratio: clamped_damping,
        }
    }
}

/// One-dimensional damped harmonic oscillator with exact closed-form integration.
///
/// Closed-form integration stays unconditionally stable for any stiffness and time
/// step while preserving exact velocity continuity when targets change mid-flight.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Spring1D {
    value: f64,
    velocity: f64,
    target: f64,
    params: SpringParams,
}

impl Spring1D {
    /// Creates a settled spring at `initial` with the given parameters.
    #[must_use]
    pub const fn new(initial: f64, params: SpringParams) -> Self {
        Self {
            value: initial,
            velocity: 0.0,
            target: initial,
            params,
        }
    }

    /// Returns the current value.
    #[must_use]
    pub const fn value(self) -> f64 {
        self.value
    }

    /// Returns the current velocity.
    #[must_use]
    pub const fn velocity(self) -> f64 {
        self.velocity
    }

    /// Returns the target value.
    #[must_use]
    pub const fn target(self) -> f64 {
        self.target
    }

    /// Updates the target without disturbing position or velocity.
    pub const fn set_target(&mut self, target: f64) {
        self.target = target;
    }

    /// Switches spring tuning parameters while preserving position and velocity.
    pub const fn set_params(&mut self, params: SpringParams) {
        self.params = params;
    }

    /// Sets value and velocity explicitly, useful for velocity handoffs on release.
    pub const fn set_state(&mut self, value: f64, velocity: f64) {
        self.value = value;
        self.velocity = velocity;
    }

    /// Immediately settles the spring at `value` with zero velocity.
    pub const fn snap_to(&mut self, value: f64) {
        self.value = value;
        self.target = value;
        self.velocity = 0.0;
    }

    /// Advances the spring by `dt_secs`, clamped to [`MAX_DT_SECS`].
    ///
    /// When `reduced_motion` is true, snaps immediately to `target`.
    pub fn advance(&mut self, dt_secs: f64, reduced_motion: bool) {
        if reduced_motion {
            self.snap_to(self.target);
            return;
        }
        let dt = dt_secs.clamp(0.0, MAX_DT_SECS);
        if dt <= 0.0 {
            return;
        }

        let omega = self.params.angular_freq;
        let zeta = self.params.damping_ratio;
        let disp = self.value - self.target;
        let vel = self.velocity;

        let (next_disp, next_vel) = if zeta < 1.0 - CRITICAL_BAND {
            let omega_d = omega * (1.0 - zeta).mul_add(1.0 + zeta, 0.0).sqrt();
            let decay = (-zeta * omega * dt).exp();
            let (sin_t, cos_t) = (omega_d * dt).sin_cos();
            let coeff_b = (zeta * omega).mul_add(disp, vel) / omega_d;
            let d = decay * disp.mul_add(cos_t, coeff_b * sin_t);
            let v = decay
                * disp.mul_add(omega_d, zeta * omega * coeff_b).mul_add(
                    -sin_t,
                    coeff_b.mul_add(omega_d, -(zeta * omega * disp)) * cos_t,
                );
            (d, v)
        } else if zeta > 1.0 + CRITICAL_BAND {
            let spread = omega * zeta.mul_add(zeta, -1.0).sqrt();
            let r1 = (-zeta).mul_add(omega, spread);
            let r2 = (-zeta).mul_add(omega, -spread);
            let c1 = r2.mul_add(-disp, vel) / (r1 - r2);
            let c2 = disp - c1;
            let e1 = (r1 * dt).exp();
            let e2 = (r2 * dt).exp();
            let d = c1.mul_add(e1, c2 * e2);
            let v = (c1 * r1).mul_add(e1, c2 * r2 * e2);
            (d, v)
        } else {
            let decay = (-omega * dt).exp();
            let coeff_b = omega.mul_add(disp, vel);
            let d = decay * coeff_b.mul_add(dt, disp);
            let v = decay * (omega * coeff_b).mul_add(-dt, vel);
            (d, v)
        };

        self.value = self.target + next_disp;
        self.velocity = next_vel;

        if self.is_settled() {
            self.value = self.target;
            self.velocity = 0.0;
        }
    }

    /// Returns `true` when both residual offset and velocity are below settle epsilons.
    #[must_use]
    pub fn is_settled(self) -> bool {
        self.is_settled_within(DEFAULT_POS_EPS, DEFAULT_VEL_EPS)
    }

    /// Returns `true` when residual offset and velocity are within explicit bounds.
    #[must_use]
    pub fn is_settled_within(self, pos_eps: f64, vel_eps: f64) -> bool {
        (self.value - self.target).abs() <= pos_eps && self.velocity.abs() <= vel_eps
    }
}

/// Two-dimensional damped spring composing independent `x` and `y` oscillators.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Spring2D {
    /// Horizontal oscillator.
    pub x: Spring1D,
    /// Vertical oscillator.
    pub y: Spring1D,
}

impl Spring2D {
    /// Creates a settled 2D spring at `(x, y)`.
    #[must_use]
    pub const fn new(x: f64, y: f64, params: SpringParams) -> Self {
        Self {
            x: Spring1D::new(x, params),
            y: Spring1D::new(y, params),
        }
    }

    /// Returns the current `(x, y)` value.
    #[must_use]
    pub const fn value(self) -> (f64, f64) {
        (self.x.value(), self.y.value())
    }

    /// Returns the current `(vx, vy)` velocity.
    #[must_use]
    pub const fn velocity(self) -> (f64, f64) {
        (self.x.velocity(), self.y.velocity())
    }

    /// Updates the target coordinates while preserving velocity continuity.
    pub const fn set_target(&mut self, x: f64, y: f64) {
        self.x.set_target(x);
        self.y.set_target(y);
    }

    /// Updates the tuning parameters on both axes while preserving state.
    pub const fn set_params(&mut self, params: SpringParams) {
        self.x.set_params(params);
        self.y.set_params(params);
    }

    /// Sets both position and velocity explicitly.
    pub const fn set_state(&mut self, x: f64, y: f64, vx: f64, vy: f64) {
        self.x.set_state(x, vx);
        self.y.set_state(y, vy);
    }

    /// Snaps immediately to `(x, y)` with zero velocity.
    pub const fn snap_to(&mut self, x: f64, y: f64) {
        self.x.snap_to(x);
        self.y.snap_to(y);
    }

    /// Advances both axes by `dt_secs`, clamped to [`MAX_DT_SECS`].
    pub fn advance(&mut self, dt_secs: f64, reduced_motion: bool) {
        self.x.advance(dt_secs, reduced_motion);
        self.y.advance(dt_secs, reduced_motion);
    }

    /// Returns `true` when both axes are settled.
    #[must_use]
    pub fn is_settled(self) -> bool {
        self.x.is_settled() && self.y.is_settled()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spring_converges_and_settles_with_low_overshoot() {
        let mut spring = Spring1D::new(0.0, SpringParams::NOTCH_SNAP);
        spring.set_target(100.0);

        let mut max_value = 0.0_f64;
        for _ in 0..90 {
            spring.advance(1.0 / 60.0, false);
            max_value = max_value.max(spring.value());
        }

        assert!(spring.is_settled(), "spring should settle within 1.5s");
        assert!((spring.value() - 100.0).abs() < f64::EPSILON);
        assert!(
            max_value < 101.0,
            "zeta=0.88 should stay calm without large overshoot (got {max_value})"
        );
    }

    #[test]
    fn spring_clamps_large_dt_and_stays_finite() {
        let mut spring = Spring1D::new(0.0, SpringParams::PERCH_SETTLE);
        spring.set_target(120.0);
        spring.advance(10.0, false);

        assert!(spring.value().is_finite());
        assert!(spring.velocity().is_finite());
        assert!(
            spring.value() > 0.0 && spring.value() < 120.0,
            "clamped 50ms step should advance smoothly without teleporting (got {})",
            spring.value()
        );
    }

    #[test]
    fn spring_preserves_velocity_across_target_retargeting() {
        let mut spring = Spring1D::new(0.0, SpringParams::DRAG_FOLLOW);
        spring.set_target(100.0);
        spring.advance(1.0 / 60.0, false);
        let vel_before = spring.velocity();

        spring.set_target(-40.0);
        assert!(
            (spring.velocity() - vel_before).abs() < f64::EPSILON,
            "retargeting must preserve velocity continuity"
        );
        assert!(vel_before > 0.0);
    }

    #[test]
    fn reduced_motion_snaps_without_residual_velocity() {
        let mut spring = Spring2D::new(10.0, 20.0, SpringParams::RETURN_HOME);
        spring.set_target(200.0, 300.0);
        spring.advance(1.0 / 60.0, true);

        assert_eq!(spring.value(), (200.0, 300.0));
        assert_eq!(spring.velocity(), (0.0, 0.0));
        assert!(spring.is_settled());
    }

    #[test]
    fn critical_and_overdamped_branches_converge() {
        let mut critical = Spring1D::new(0.0, SpringParams::from_response_damping(0.2, 1.0));
        let mut overdamped = Spring1D::new(0.0, SpringParams::from_response_damping(0.2, 1.35));
        critical.set_target(80.0);
        overdamped.set_target(80.0);

        for _ in 0..120 {
            critical.advance(1.0 / 60.0, false);
            overdamped.advance(1.0 / 60.0, false);
        }

        assert!(critical.is_settled());
        assert!(overdamped.is_settled());
    }
}
