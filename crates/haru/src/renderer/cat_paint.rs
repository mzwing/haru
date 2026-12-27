//! Single-pass native Vello painter for Haru's notch lip, ferrofluid bridge, cat, and rim hood.

use std::f64::consts::{PI, TAU};

use anyrender::PaintScene;
use peniko::kurbo::{
    Affine, BezPath, Cap, Circle, Join, Point, Rect, RoundedRect, Size, Stroke, Vec2,
};
use peniko::{Color, Extend, Fill, Gradient};

const CORAL: Color = Color::from_rgb8(0xf9, 0x3e, 0x5a);
const CORAL_HI: Color = Color::from_rgb8(0xff, 0x70, 0x87);
const NOTCH_BLACK: Color = Color::from_rgb8(0x05, 0x05, 0x06);
const NOTCH_PILL_BG: Color = Color::from_rgb8(0x23, 0x25, 0x2c);
const FLUID_NECK_TOP: Color = Color::from_rgb8(0x1c, 0x1c, 0x21);
const WHITE: Color = Color::from_rgb8(0xfb, 0xfc, 0xfe);
const HOOD_BG_DARK: Color = Color::from_rgb8(0x16, 0x17, 0x1b);
const HOOD_BG_LIGHT: Color = Color::from_rgb8(0xf4, 0xf4, 0xf6);
const TRACK_BG_DARK: Color = Color::from_rgb8(0x27, 0x28, 0x2e);
const TRACK_BG_LIGHT: Color = Color::from_rgb8(0xe4, 0xe5, 0xe9);
const AMBER_DOT: Color = Color::from_rgb8(0xfb, 0xbf, 0x24);
const SKY_DOT: Color = Color::from_rgb8(0x38, 0xbd, 0xf8);
const EMERALD_DOT: Color = Color::from_rgb8(0x34, 0xd3, 0x99);
const HOOD_EDGE_DARK: Color = Color::from_rgba8(0xff, 0xff, 0xff, 20);
const HOOD_EDGE_LIGHT: Color = Color::from_rgba8(0x00, 0x00, 0x00, 20);

/// Input parameters synced from the physics machine into the Vello scene painter.
#[expect(
    clippy::struct_excessive_bools,
    reason = "independent visual feature flags synced from CompanionMachine"
)]
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CatPaintParams {
    /// Cat/bar center in stage-local logical points.
    pub cat_center: [f32; 2],
    /// Notch bridge attachment point in stage-local logical points, if any.
    pub bridge_anchor: Option<[f32; 2]>,
    /// Normalized gaze offset in `[-1.0, 1.0]`.
    pub gaze: [f32; 2],
    /// Velocity-coupled ear tilt angle in radians.
    pub ear_tilt_rad: f32,
    /// Ferrofluid notch stretch ratio in `[0.0, 1.0]`.
    pub stretch_ratio: f32,
    /// Horizontal cat-to-bar morph ratio in `[0.0, 1.0]`.
    pub bar_morph: f32,
    /// Docking morph progress in `[0.0, 1.0]` (`0` = detached cat, `1` = settled perched hood).
    pub perch_morph: f32,
    /// Ear visibility progress in `[0.0, 1.0]`.
    pub ear_emergence: f32,
    /// Stage-local vertical position of the perched window's top edge.
    pub rim_y: f32,
    /// Whether the perched hood rises upward above a floating window rim.
    pub above_rim: bool,
    /// Whether Haru is perched on a target window rim.
    pub perched: bool,
    /// Continuous happy smile blend in `[0.0, 1.0]`.
    pub happy_morph: f32,
    /// Floating coral heart animation progress in `[0.0, 1.0]`.
    pub heart_progress: f32,
    /// Whether an agent turn is currently running (renders the orbiting sky-blue dot).
    pub working: bool,
    /// Whether an approval decision is pending (renders the warm amber dot).
    pub pending_approval: bool,
    /// Whether the dark theme palette is active.
    pub dark_theme: bool,
    /// Orbit dot phase normalized to `[0.0, 1.0]`.
    pub arc_phase: f32,
    /// Elapsed animation time in seconds.
    pub time_secs: f32,
}

impl Default for CatPaintParams {
    fn default() -> Self {
        Self {
            cat_center: [160.0, 41.0],
            bridge_anchor: Some([160.0, 32.0]),
            gaze: [0.0, 0.0],
            ear_tilt_rad: 0.0,
            stretch_ratio: 0.0,
            bar_morph: 0.0,
            perch_morph: 1.0,
            ear_emergence: 0.0,
            rim_y: 32.0,
            above_rim: true,
            perched: false,
            happy_morph: 0.0,
            heart_progress: 0.0,
            working: false,
            pending_approval: false,
            dark_theme: true,
            arc_phase: 0.0,
            time_secs: 0.0,
        }
    }
}

#[derive(Clone, Copy)]
struct EyeSpec {
    center: Point,
    spacing: f64,
    half_w: f64,
    half_h: f64,
    happy_span: f64,
    happy_thick: f64,
    arch_rise: f64,
    gaze: Vec2,
    happy_t: f64,
    alpha: f32,
}

/// Paints Haru's active silhouette, ferrofluid bridge, or rim hood directly into `scene`.
pub fn paint_cat_scene(scene: &mut impl PaintScene, params: CatPaintParams, scale: f64) {
    let base_tf = Affine::scale(scale.max(1.0));
    let center = Point::new(
        f64::from(params.cat_center[0]),
        f64::from(params.cat_center[1]),
    );
    let gaze = Vec2::new(
        f64::from(params.gaze[0].clamp(-1.0, 1.0)),
        f64::from(params.gaze[1].clamp(-1.0, 1.0)),
    );
    let stretch = f64::from(params.stretch_ratio.clamp(0.0, 1.0));
    let happy_t = f64::from(params.happy_morph.clamp(0.0, 1.0));
    let bar_morph = f64::from(params.bar_morph.clamp(0.0, 1.0));
    let ear_emergence = f64::from(params.ear_emergence.clamp(0.0, 1.0));
    let ear_tilt = f64::from(params.ear_tilt_rad);

    if params.perched {
        paint_perched_hood(
            scene,
            base_tf,
            center,
            gaze,
            ear_tilt,
            bar_morph,
            ear_emergence,
            happy_t,
            params,
        );
        return;
    }

    let Some(anchor_raw) = params.bridge_anchor else {
        paint_detached_cat(
            scene,
            base_tf,
            center,
            gaze,
            ear_tilt,
            stretch,
            ear_emergence,
            happy_t,
        );
        return;
    };

    let anchor = Point::new(f64::from(anchor_raw[0]), f64::from(anchor_raw[1]));
    paint_notch_host(
        scene, base_tf, anchor, center, gaze, stretch, happy_t, params,
    );
}

#[expect(
    clippy::too_many_arguments,
    reason = "perched hood painter keeps unpacked validated scalars from paint_cat_scene"
)]
fn paint_perched_hood(
    scene: &mut impl PaintScene,
    base_tf: Affine,
    center: Point,
    gaze: Vec2,
    ear_tilt: f64,
    bar_morph: f64,
    ear_emergence: f64,
    happy_t: f64,
    params: CatPaintParams,
) {
    let rim_y = f64::from(params.rim_y);
    let dir = if params.above_rim { -1.0 } else { 1.0 };
    let perch_raw = f64::from(params.perch_morph.clamp(0.0, 1.0));
    let perch_t = smoothstep(0.0, 1.0, perch_raw);
    let rim_rest_cy = 12.0_f64.mul_add(dir, rim_y);
    let near_rim = 1.0 - smoothstep(6.0, 44.0, (center.y - rim_rest_cy).abs());
    let hood_t = smoothstep(0.08, 1.0, perch_raw) * lerp(near_rim, 1.0, bar_morph);
    let (hood_bg, hood_edge, track_bg) = if params.dark_theme {
        (HOOD_BG_DARK, HOOD_EDGE_DARK, TRACK_BG_DARK)
    } else {
        (HOOD_BG_LIGHT, HOOD_EDGE_LIGHT, TRACK_BG_LIGHT)
    };
    if hood_t > 0.01 {
        paint_hood_shell(
            scene,
            base_tf,
            Point::new(center.x, rim_y),
            bar_morph,
            hood_t,
            !params.above_rim,
            hood_bg,
            hood_edge,
        );
    }

    // Keep the visible head within 2pt of center.y (cat_hit_rect) throughout the landing glide.
    let cat_docked_cy = (2.0 * perch_t).mul_add(dir, center.y);
    let inner_cy = lerp(cat_docked_cy, 17.0_f64.mul_add(dir, rim_y), bar_morph);
    let squash = happy_t * (1.0 - bar_morph);
    let settled_half_w = lerp(10.8, 150.0, bar_morph) * 0.05_f64.mul_add(squash, 1.0);
    let settled_half_h = lerp(7.4, 12.0, bar_morph) * 0.04_f64.mul_add(-squash, 1.0);
    let settled_r = lerp(5.5, 12.0, bar_morph);
    let inner_half_w = lerp(13.0, settled_half_w, perch_t);
    let inner_half_h = lerp(9.8, settled_half_h, perch_t);
    let inner_r = lerp(6.8, settled_r, perch_t);
    let inner_color = lerp_color(CORAL, track_bg, smoothstep(0.08, 0.52, bar_morph));
    let top_color = lerp_color(CORAL_HI, inner_color, perch_t);

    let inner_center = Point::new(center.x, inner_cy);
    let head_tf = base_tf * Affine::translate(inner_center.to_vec2());
    let body_grad = Gradient::new_linear(
        Point::new(0.0, -inner_half_h),
        Point::new(0.0, inner_half_h),
    )
    .with_extend(Extend::Pad)
    .with_stops([top_color, inner_color]);
    let ear_scale = ear_emergence * (1.0 - bar_morph);
    paint_cat_ears(
        scene,
        head_tf,
        inner_half_w,
        inner_half_h,
        ear_scale,
        ear_tilt,
        &body_grad,
    );
    let inner_rect = rounded_rect_centered(Point::ORIGIN, inner_half_w, inner_half_h, inner_r);
    scene.fill(Fill::NonZero, head_tf, &body_grad, None, &inner_rect);

    let eye_fade = 1.0 - smoothstep(0.04, 0.28, bar_morph);
    if eye_fade > 0.01 {
        #[expect(
            clippy::cast_possible_truncation,
            reason = "eye_fade is strictly bounded to [0.0, 1.0]"
        )]
        let alpha = eye_fade as f32;
        paint_expressive_eyes(
            scene,
            base_tf,
            EyeSpec {
                center: Point::new(center.x, inner_cy + 0.6),
                spacing: lerp(4.4, 4.1, perch_t),
                half_w: lerp(1.55, 1.45, perch_t),
                half_h: lerp(2.9, 2.55, perch_t),
                happy_span: lerp(3.0, 2.75, perch_t),
                happy_thick: lerp(0.92, 0.85, perch_t),
                arch_rise: lerp(1.9, 1.75, perch_t),
                gaze: Vec2::new(gaze.x * 3.0, gaze.y * 1.7),
                happy_t,
                alpha,
            },
        );
    }

    if bar_morph < 0.25 {
        let dot_fade = (1.0 - smoothstep(0.10, 0.25, bar_morph)) * smoothstep(0.55, 1.0, perch_t);
        if dot_fade > 0.01 {
            paint_perched_status_dot(
                scene,
                base_tf,
                inner_center,
                hood_bg,
                dot_fade,
                happy_t,
                params,
            );
        }
    }
}

#[expect(
    clippy::too_many_arguments,
    reason = "hood shell helper keeps unpacked rim origin, morph ratios, and theme colors explicit"
)]
fn paint_hood_shell(
    scene: &mut impl PaintScene,
    base_tf: Affine,
    origin: Point,
    bar_morph: f64,
    hood_t: f64,
    down: bool,
    hood_bg: Color,
    hood_edge: Color,
) {
    let hood_w = lerp(46.0, 316.0, bar_morph) * lerp(0.72, 1.0, hood_t);
    let hood_h = lerp(2.0, lerp(26.0, 34.0, bar_morph), hood_t);
    let hood_r = lerp(8.5, 9.5, bar_morph) * hood_t;
    let (hood_fill, hood_stroke) = trapezoid_tab_paths(
        origin,
        hood_w.mul_add(0.5, 3.0),
        hood_w.mul_add(0.5, -2.0),
        hood_h,
        hood_r,
        down,
    );
    scene.fill(Fill::NonZero, base_tf, hood_bg, None, &hood_fill);
    // Clip the hairline inside the opaque hood fill so Vello GPU's straight-alpha output
    // cannot produce a bright white outer fringe against macOS's premultiplied Metal layer.
    scene.push_clip_layer(base_tf, &hood_fill);
    scene.stroke(&Stroke::new(2.0), base_tf, hood_edge, None, &hood_stroke);
    scene.pop_layer();
}

fn paint_perched_status_dot(
    scene: &mut impl PaintScene,
    base_tf: Affine,
    inner_center: Point,
    hood_bg: Color,
    dot_fade: f64,
    happy_t: f64,
    params: CatPaintParams,
) {
    if params.pending_approval {
        paint_status_dot(
            scene,
            base_tf,
            Point::new(inner_center.x + 12.0, inner_center.y - 8.5),
            3.3,
            1.3,
            hood_bg,
            AMBER_DOT,
            1.0,
            dot_fade,
        );
    } else if params.working {
        let theta = f64::from(params.arc_phase) * TAU;
        let orbit_pos = Point::new(
            theta.cos().mul_add(14.5, inner_center.x),
            theta.sin().mul_add(10.2, inner_center.y),
        );
        paint_status_dot(
            scene, base_tf, orbit_pos, 2.9, 1.2, hood_bg, SKY_DOT, 0.9, dot_fade,
        );
    } else if happy_t > 0.15 {
        let happy_dot_alpha = dot_fade * smoothstep(0.2, 0.7, happy_t);
        paint_status_dot(
            scene,
            base_tf,
            Point::new(inner_center.x + 11.5, inner_center.y - 8.0),
            2.8,
            1.2,
            hood_bg,
            EMERALD_DOT,
            1.0,
            happy_dot_alpha,
        );
    }
}

#[expect(
    clippy::too_many_arguments,
    reason = "detached cat painter keeps unpacked validated scalars from paint_cat_scene"
)]
fn paint_detached_cat(
    scene: &mut impl PaintScene,
    base_tf: Affine,
    center: Point,
    gaze: Vec2,
    ear_tilt: f64,
    stretch: f64,
    ear_emergence: f64,
    happy_t: f64,
) {
    let drop_scale = 0.18_f64.mul_add(-stretch, 1.0);
    let sx = 0.14_f64.mul_add(-stretch, 1.0) * drop_scale;
    let sy = 0.12_f64.mul_add(stretch, 1.0) * drop_scale;
    let head_tf = base_tf * Affine::translate(center.to_vec2()) * Affine::scale_non_uniform(sx, sy);

    let gradient = Gradient::new_linear(Point::new(0.0, -10.0), Point::new(0.0, 12.0))
        .with_extend(Extend::Pad)
        .with_stops([CORAL_HI, CORAL]);
    let ear_scale = (ear_emergence * (1.0 - stretch)).max(0.0);
    paint_cat_ears(scene, head_tf, 13.0, 9.8, ear_scale, ear_tilt, &gradient);
    let head_rect = rounded_rect_centered(Point::ORIGIN, 13.0, 9.8, lerp(6.8, 9.2, stretch));
    scene.fill(Fill::NonZero, head_tf, &gradient, None, &head_rect);

    let eye_fade = 1.0 - smoothstep(0.35, 0.88, stretch);
    if eye_fade > 0.01 {
        #[expect(
            clippy::cast_possible_truncation,
            reason = "eye_fade is strictly bounded to [0.0, 1.0]"
        )]
        let alpha = eye_fade as f32;
        paint_expressive_eyes(
            scene,
            base_tf,
            EyeSpec {
                center: Point::new(center.x, center.y + 0.6),
                spacing: 4.4,
                half_w: 1.55,
                half_h: 2.9,
                happy_span: 3.0,
                happy_thick: 0.92,
                arch_rise: 1.9,
                gaze: Vec2::new(gaze.x * 3.0, gaze.y * 1.7),
                happy_t,
                alpha,
            },
        );
    }
}

#[expect(
    clippy::too_many_arguments,
    reason = "notch host painter keeps unpacked validated scalars from paint_cat_scene"
)]
fn paint_notch_host(
    scene: &mut impl PaintScene,
    base_tf: Affine,
    anchor: Point,
    center: Point,
    gaze: Vec2,
    stretch: f64,
    happy_t: f64,
    params: CatPaintParams,
) {
    // Draw the emerging bridge and cat head behind the permanent black notch housing so lateral
    // pulls extrude cleanly from the lip shoulders without painting coral across the tab core.
    if stretch > 0.015 {
        paint_ferrofluid_bridge(scene, base_tf, anchor, center, gaze, stretch);
    }

    let lip_h = 1.8_f64.mul_add((happy_t * PI * 0.5).sin(), 20.0);
    let (lip_fill, _) = trapezoid_tab_paths(anchor, 33.0, 26.0, lip_h, 7.5, true);
    scene.fill(Fill::NonZero, base_tf, NOTCH_BLACK, None, &lip_fill);

    let base_pill = Point::new(anchor.x, 0.5_f64.mul_add(-happy_t, anchor.y + 10.2));
    let pill_center = Point::new(
        gaze.x.mul_add(2.8, base_pill.x),
        gaze.y.mul_add(1.3, base_pill.y),
    );
    let pill_rect = rounded_rect_centered(pill_center, 13.5, 6.6, 6.6);
    scene.fill(Fill::NonZero, base_tf, NOTCH_PILL_BG, None, &pill_rect);

    let strain_t = smoothstep(0.18, 0.34, stretch);
    if strain_t < 0.99 {
        #[expect(
            clippy::cast_possible_truncation,
            reason = "1.0 - strain_t is strictly bounded to [0.0, 1.0]"
        )]
        let alpha = (1.0 - strain_t) as f32;
        paint_expressive_eyes(
            scene,
            base_tf,
            EyeSpec {
                center: pill_center,
                spacing: 3.3,
                half_w: 1.45,
                half_h: 2.05,
                happy_span: 2.8,
                happy_thick: 0.82,
                arch_rise: 1.75,
                gaze: Vec2::new(gaze.x * 3.1, gaze.y * 1.2),
                happy_t,
                alpha,
            },
        );
    }
    if strain_t > 0.01 {
        #[expect(
            clippy::cast_possible_truncation,
            reason = "strain_t is strictly bounded to [0.0, 1.0]"
        )]
        let alpha = strain_t as f32;
        paint_strained_eyes(scene, base_tf, pill_center, 3.1, alpha);
    }

    let heart_p = f64::from(params.heart_progress.clamp(0.0, 1.0));
    if heart_p > 0.01 && heart_p < 0.99 && stretch < 0.32 {
        let h_scale =
            smoothstep(0.0, 0.22, heart_p) * 0.18_f64.mul_add(-smoothstep(0.72, 1.0, heart_p), 1.0);
        let h_alpha = smoothstep(0.0, 0.18, heart_p)
            * (1.0 - smoothstep(0.70, 1.0, heart_p))
            * (1.0 - smoothstep(0.12, 0.32, stretch));
        if h_alpha > 0.01 {
            let inv = 1.0 - heart_p;
            let heart_pos = Point::new(
                0.55_f64.mul_add((heart_p * 5.0).sin(), pill_center.x),
                pill_center.y + lerp(-5.2, -9.0, inv.mul_add(-inv, 1.0)),
            );
            let path = heart_path(heart_pos, 2.35 * h_scale.max(0.25));
            #[expect(
                clippy::cast_possible_truncation,
                reason = "h_alpha is strictly bounded to [0.0, 1.0]"
            )]
            let alpha = h_alpha as f32;
            scene.fill(
                Fill::NonZero,
                base_tf,
                CORAL_HI.with_alpha(alpha),
                None,
                &path,
            );
        }
    }
}

fn paint_ferrofluid_bridge(
    scene: &mut impl PaintScene,
    base_tf: Affine,
    anchor: Point,
    center: Point,
    gaze: Vec2,
    stretch: f64,
) {
    let root = Point::new(anchor.x, anchor.y + 10.2);
    let delta = center - root;
    let dist = delta.hypot();
    let u = if dist > 1e-4 {
        delta / dist
    } else {
        Vec2::new(0.0, 1.0)
    };
    // Keep a continuous +90 degree normal so pulling across horizontal never twists the neck.
    let n = Vec2::new(-u.y, u.x);

    if dist > 5.0 {
        let attach = center - u * 3.5;
        let seg_len = (dist - 3.5).max(2.0);
        let half_seg = seg_len * 0.50;
        let mid = root + u * half_seg;
        let base_r = lerp(9.4, 6.0, stretch);
        let neck_r = lerp(7.8, 1.25, (stretch * 1.15).clamp(0.0, 1.0));
        let attach_r = lerp(8.2, 6.4, stretch);

        let root_pos = root + n * base_r;
        let root_neg = root - n * base_r;
        let waist_pos = mid + n * neck_r;
        let waist_neg = mid - n * neck_r;
        let attach_pos = attach + n * attach_r;
        let attach_neg = attach - n * attach_r;

        let h_end = half_seg * 0.45;
        let h_waist = half_seg * 0.42;

        let mut bridge = BezPath::new();
        bridge.move_to(root_pos);
        bridge.curve_to(root_pos + u * h_end, waist_pos - u * h_waist, waist_pos);
        bridge.curve_to(waist_pos + u * h_waist, attach_pos - u * h_end, attach_pos);
        bridge.line_to(attach_neg);
        bridge.curve_to(attach_neg - u * h_end, waist_neg + u * h_waist, waist_neg);
        bridge.curve_to(waist_neg - u * h_waist, root_neg + u * h_end, root_neg);
        bridge.close_path();

        let gradient = Gradient::new_linear(root, root + u * dist.max(18.0))
            .with_extend(Extend::Pad)
            .with_stops([
                (0.0_f32, NOTCH_BLACK),
                (0.24_f32, FLUID_NECK_TOP),
                (0.76_f32, CORAL),
                (1.0_f32, CORAL),
            ]);
        scene.fill(Fill::NonZero, base_tf, &gradient, None, &bridge);
    }

    let emergence = smoothstep(8.0, 22.0, dist);
    let along_x = 0.65_f64.mul_add(-(u.y * u.y), u.x * u.x);
    let along_y = 0.65_f64.mul_add(-(u.x * u.x), u.y * u.y);
    let head_half_width = lerp(10.8, 12.4, stretch) * (0.10 * stretch).mul_add(along_x, 1.0);
    let head_half_height = lerp(8.4, 9.5, stretch) * (0.10 * stretch).mul_add(along_y, 1.0);
    let head_r = lerp(8.2, 6.8, smoothstep(0.15, 0.75, stretch));
    let ear_scale = smoothstep(0.16, 0.72, stretch) * smoothstep(14.0, 26.0, dist);
    let ear_tilt = (u.x * 0.14 * stretch).clamp(-0.18, 0.18);
    let head_tf = base_tf * Affine::translate(center.to_vec2());
    let head_gradient = Gradient::new_linear(
        Point::new(0.0, -head_half_height),
        Point::new(0.0, head_half_height),
    )
    .with_extend(Extend::Pad)
    .with_stops([
        lerp_color(FLUID_NECK_TOP, CORAL_HI, emergence),
        lerp_color(FLUID_NECK_TOP, CORAL, emergence),
    ]);
    paint_cat_ears(
        scene,
        head_tf,
        head_half_width,
        head_half_height,
        ear_scale,
        ear_tilt,
        &head_gradient,
    );
    let head_rect = rounded_rect_centered(Point::ORIGIN, head_half_width, head_half_height, head_r);
    scene.fill(Fill::NonZero, head_tf, &head_gradient, None, &head_rect);

    let eye_fade = smoothstep(14.0, 26.0, dist) * smoothstep(0.10, 0.36, stretch);
    if eye_fade > 0.01 {
        #[expect(
            clippy::cast_possible_truncation,
            reason = "eye_fade is strictly bounded to [0.0, 1.0]"
        )]
        let alpha = eye_fade as f32;
        paint_expressive_eyes(
            scene,
            base_tf,
            EyeSpec {
                center: Point::new(center.x, center.y + 0.5),
                spacing: lerp(3.6, 4.3, stretch),
                half_w: 1.48,
                half_h: lerp(2.3, 2.85, stretch),
                happy_span: 2.9,
                happy_thick: 0.9,
                arch_rise: 1.85,
                gaze: Vec2::new(gaze.x * 2.6, gaze.y * 1.5),
                happy_t: 0.0,
                alpha,
            },
        );
    }
}

fn paint_cat_ears<'a>(
    scene: &mut impl PaintScene,
    head_tf: Affine,
    half_w: f64,
    half_h: f64,
    ear_scale: f64,
    ear_tilt: f64,
    brush: impl Into<anyrender::PaintRef<'a>> + Copy,
) {
    if ear_scale <= 0.02 {
        return;
    }
    let ear_x = half_w * 0.52;
    let ear_y = -half_h * 0.58;
    let ew = half_w * 0.34 * ear_scale;
    let eh = half_h * 0.56 * ear_scale;
    let er = 1.45 * ear_scale;
    let ear = filleted_ear_path(ew, eh, er);

    let left_tf =
        head_tf * Affine::translate(Vec2::new(-ear_x, ear_y)) * Affine::rotate(-0.22 + ear_tilt);
    let right_tf =
        head_tf * Affine::translate(Vec2::new(ear_x, ear_y)) * Affine::rotate(0.22 + ear_tilt);
    scene.fill(Fill::NonZero, left_tf, brush, None, &ear);
    scene.fill(Fill::NonZero, right_tf, brush, None, &ear);
}

fn filleted_ear_path(half_base: f64, height: f64, radius: f64) -> BezPath {
    let slope_len = half_base.hypot(height).max(0.001);
    let nx = height / slope_len;
    let ny = -half_base / slope_len;
    let left_offset = Vec2::new(-nx * radius, ny * radius);
    let right_offset = Vec2::new(nx * radius, ny * radius);

    let base_y = radius * 0.9;
    let left_tip = Point::new(0.0, -height) + left_offset;
    let right_tip = Point::new(0.0, -height) + right_offset;
    let left_base = Point::new(-half_base, 0.0) + left_offset;
    let right_base = Point::new(half_base, 0.0) + right_offset;
    let apex_ctrl = Point::new(0.0, radius.mul_add(-1.42, -height));

    let mut path = BezPath::new();
    path.move_to(Point::new(left_base.x, base_y));
    path.quad_to(left_base, left_tip);
    path.quad_to(apex_ctrl, right_tip);
    path.quad_to(right_base, Point::new(right_base.x, base_y));
    path.close_path();
    path
}

fn paint_expressive_eyes(scene: &mut impl PaintScene, base_tf: Affine, spec: EyeSpec) {
    let ht = spec.happy_t.clamp(0.0, 1.0);
    let lift = 0.30_f64.mul_add(-ht, -(ht * PI).sin() * 0.85);
    let active_gaze = spec.gaze * 0.78_f64.mul_add(-ht, 1.0);
    let eye_base = Point::new(
        spec.center.x + active_gaze.x,
        spec.center.y + lift + active_gaze.y,
    );
    let rx = lerp(spec.half_w, spec.happy_span, smoothstep(0.05, 0.92, ht));
    let ry = lerp(spec.half_h, spec.happy_thick, smoothstep(0.0, 0.72, ht));
    let arch = spec.arch_rise * smoothstep(0.12, 1.0, ht);
    let color = WHITE.with_alpha(spec.alpha);

    for side in [-1.0_f64, 1.0_f64] {
        let eye_center = Point::new(side.mul_add(spec.spacing, eye_base.x), eye_base.y);
        if rx <= ry && arch < 0.15 {
            let pill = rounded_rect_centered(eye_center, rx, ry, rx);
            scene.fill(Fill::NonZero, base_tf, color, None, &pill);
        } else {
            // Quadratic Bézier with control y = -2 * arch reproduces y = -arch * (1 - (x / seg)^2).
            let seg = (rx - ry).max(0.0);
            let mut path = BezPath::new();
            path.move_to(Point::new(eye_center.x - seg, eye_center.y));
            path.quad_to(
                Point::new(eye_center.x, 2.0_f64.mul_add(-arch, eye_center.y)),
                Point::new(eye_center.x + seg, eye_center.y),
            );
            let stroke = Stroke::new(ry * 2.0)
                .with_caps(Cap::Round)
                .with_join(Join::Round);
            scene.stroke(&stroke, base_tf, color, None, &path);
        }
    }
}

fn paint_strained_eyes(
    scene: &mut impl PaintScene,
    base_tf: Affine,
    center: Point,
    spacing: f64,
    alpha: f32,
) {
    let stroke = Stroke::new(1.44)
        .with_caps(Cap::Round)
        .with_join(Join::Round);
    let color = WHITE.with_alpha(alpha);

    let mut left = BezPath::new();
    left.move_to(Point::new(center.x - spacing - 1.7, center.y - 1.6));
    left.line_to(Point::new(center.x - spacing + 1.1, center.y));
    left.line_to(Point::new(center.x - spacing - 1.7, center.y + 1.6));
    scene.stroke(&stroke, base_tf, color, None, &left);

    let mut right = BezPath::new();
    right.move_to(Point::new(center.x + spacing + 1.7, center.y - 1.6));
    right.line_to(Point::new(center.x + spacing - 1.1, center.y));
    right.line_to(Point::new(center.x + spacing + 1.7, center.y + 1.6));
    scene.stroke(&stroke, base_tf, color, None, &right);
}

#[expect(
    clippy::too_many_arguments,
    reason = "status dot helper keeps halo and fade inputs explicit"
)]
fn paint_status_dot(
    scene: &mut impl PaintScene,
    base_tf: Affine,
    center: Point,
    radius: f64,
    halo_pad: f64,
    halo_color: Color,
    dot_color: Color,
    halo_opacity: f64,
    fade: f64,
) {
    if fade <= 0.01 {
        return;
    }
    #[expect(
        clippy::cast_possible_truncation,
        reason = "fade and halo_opacity are bounded to [0.0, 1.0]"
    )]
    let (halo_alpha, dot_alpha) = ((halo_opacity * fade) as f32, fade as f32);
    scene.fill(
        Fill::NonZero,
        base_tf,
        halo_color.with_alpha(halo_alpha),
        None,
        &Circle::new(center, radius + halo_pad),
    );
    scene.fill(
        Fill::NonZero,
        base_tf,
        dot_color.with_alpha(dot_alpha),
        None,
        &Circle::new(center, radius),
    );
}

fn trapezoid_tab_paths(
    origin: Point,
    half_base: f64,
    half_top: f64,
    height: f64,
    r: f64,
    down: bool,
) -> (BezPath, BezPath) {
    let dir = if down { 1.0_f64 } else { -1.0_f64 };
    let to_stage = |lx: f64, ly: f64| Point::new(origin.x + lx, dir.mul_add(ly, origin.y));

    let fr = 6.0_f64.min(height * 0.45);
    let ro = r.min(height * 0.48).min(half_top * 0.85);
    let slope_dx = half_base - half_top;
    let wall_len = slope_dx.hypot(height).max(0.001);
    let nx = height / wall_len;
    let ny = slope_dx / wall_len;

    // Solve circle centers tangent to both the rim/outer horizontal line and the slanted wall.
    let fillet_cx = half_base + fr * (1.0 - ny) / nx;
    let outer_cx = half_top - ro * (1.0 - ny) / nx;

    let right_fillet_center = to_stage(fillet_cx, fr);
    let right_fillet_start = to_stage(fillet_cx, 0.0);
    let right_fillet_end = to_stage(fr.mul_add(-nx, fillet_cx), fr.mul_add(-ny, fr));

    let right_outer_center = to_stage(outer_cx, height - ro);
    let right_outer_start = to_stage(ro.mul_add(nx, outer_cx), ro.mul_add(ny, height - ro));
    let right_outer_end = to_stage(outer_cx, height);

    let left_outer_center = to_stage(-outer_cx, height - ro);
    let left_outer_start = to_stage(-outer_cx, height);
    let left_outer_end = to_stage(ro.mul_add(-nx, -outer_cx), ro.mul_add(ny, height - ro));

    let left_fillet_center = to_stage(-fillet_cx, fr);
    let left_fillet_start = to_stage(fr.mul_add(nx, -fillet_cx), fr.mul_add(-ny, fr));
    let left_fillet_end = to_stage(-fillet_cx, 0.0);

    // Build an open path omitting the flush rim edge so the 1pt border never seams along rim_y.
    let mut stroke_path = BezPath::new();
    stroke_path.move_to(right_fillet_start);
    push_circular_arc(
        &mut stroke_path,
        right_fillet_center,
        right_fillet_start,
        right_fillet_end,
    );
    stroke_path.line_to(right_outer_start);
    push_circular_arc(
        &mut stroke_path,
        right_outer_center,
        right_outer_start,
        right_outer_end,
    );
    stroke_path.line_to(left_outer_start);
    push_circular_arc(
        &mut stroke_path,
        left_outer_center,
        left_outer_start,
        left_outer_end,
    );
    stroke_path.line_to(left_fillet_start);
    push_circular_arc(
        &mut stroke_path,
        left_fillet_center,
        left_fillet_start,
        left_fillet_end,
    );

    let mut fill_path = stroke_path.clone();
    fill_path.close_path();
    (fill_path, stroke_path)
}

fn rounded_rect_centered(center: Point, half_w: f64, half_h: f64, radius: f64) -> RoundedRect {
    RoundedRect::from_rect(
        Rect::from_center_size(center, Size::new(half_w * 2.0, half_h * 2.0)),
        radius,
    )
}

fn push_circular_arc(path: &mut BezPath, center: Point, start: Point, end: Point) {
    let u = start - center;
    let v = end - center;
    let sweep = u.cross(v).atan2(u.dot(v));
    let k = (4.0 / 3.0) * (sweep * 0.25).tan();
    let c1 = Point::new(k.mul_add(-u.y, start.x), k.mul_add(u.x, start.y));
    let c2 = Point::new(k.mul_add(v.y, end.x), k.mul_add(-v.x, end.y));
    path.curve_to(c1, c2, end);
}

fn heart_path(center: Point, size: f64) -> BezPath {
    let mut path = BezPath::new();
    let bottom = Point::new(center.x, 0.95_f64.mul_add(size, center.y));
    let cleft = Point::new(center.x, 0.35_f64.mul_add(-size, center.y));
    path.move_to(bottom);
    path.curve_to(
        Point::new(
            1.05_f64.mul_add(-size, center.x),
            0.25_f64.mul_add(size, center.y),
        ),
        Point::new(
            1.15_f64.mul_add(-size, center.x),
            0.95_f64.mul_add(-size, center.y),
        ),
        cleft,
    );
    path.curve_to(
        Point::new(
            1.15_f64.mul_add(size, center.x),
            0.95_f64.mul_add(-size, center.y),
        ),
        Point::new(
            1.05_f64.mul_add(size, center.x),
            0.25_f64.mul_add(size, center.y),
        ),
        bottom,
    );
    path.close_path();
    path
}

fn lerp(a: f64, b: f64, t: f64) -> f64 {
    (b - a).mul_add(t, a)
}

fn smoothstep(edge0: f64, edge1: f64, x: f64) -> f64 {
    let t = ((x - edge0) / (edge1 - edge0).max(1e-6)).clamp(0.0, 1.0);
    t * t * 2.0_f64.mul_add(-t, 3.0)
}

fn lerp_color(a: Color, b: Color, t: f64) -> Color {
    if t <= 0.0 {
        return a;
    }
    if t >= 1.0 {
        return b;
    }
    #[expect(
        clippy::cast_possible_truncation,
        reason = "interpolation parameter is clamped to [0.0, 1.0] for f32 color channels"
    )]
    let f = t as f32;
    let [r0, g0, b0, a0] = a.components;
    let [r1, g1, b1, a1] = b.components;
    Color::new([
        (r1 - r0).mul_add(f, r0),
        (g1 - g0).mul_add(f, g0),
        (b1 - b0).mul_add(f, b0),
        (a1 - a0).mul_add(f, a0),
    ])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn trapezoid_tab_starts_and_ends_flush_on_rim() {
        let (fill, stroke) =
            trapezoid_tab_paths(Point::new(160.0, 32.0), 33.0, 26.0, 20.0, 7.5, true);
        assert_ne!(fill.elements(), []);
        assert_ne!(stroke.elements(), []);
        let first = stroke.elements()[0];
        assert!(matches!(first, peniko::kurbo::PathEl::MoveTo(pt) if (pt.y - 32.0).abs() < 1e-6));
        let last = stroke.elements()[stroke.elements().len() - 1];
        assert!(
            matches!(last, peniko::kurbo::PathEl::CurveTo(_, _, pt) if (pt.y - 32.0).abs() < 1e-6)
        );
    }

    #[test]
    fn smoothstep_and_lerp_color_match_endpoints() {
        assert!((smoothstep(0.08, 0.52, 0.0) - 0.0).abs() < 1e-6);
        assert!((smoothstep(0.08, 0.52, 1.0) - 1.0).abs() < 1e-6);
        assert_eq!(lerp_color(CORAL, TRACK_BG_DARK, 0.0), CORAL);
        assert_eq!(lerp_color(CORAL, TRACK_BG_DARK, 1.0), TRACK_BG_DARK);
    }
}
