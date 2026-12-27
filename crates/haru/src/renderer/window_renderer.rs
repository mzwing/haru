//! Transparent `anyrender_vello` window renderer preserving per-pixel alpha on macOS Metal.

use std::cell::{Cell, RefCell};
use std::fmt;
use std::rc::Rc;
use std::sync::{Arc, Mutex};

use anyrender::{Glyph, NormalizedCoord, PaintRef, PaintScene, WindowHandle, WindowRenderer};
use anyrender_vello::{VelloRendererOptions, VelloScenePainter, VelloWindowRenderer};
use peniko::kurbo::{Affine, Rect, Shape, Stroke};
use peniko::{BlendMode, Color, Fill, FontData, StyleRef};
use vello::AaConfig;

use crate::renderer::cat_paint::{CatPaintParams, paint_cat_scene};

type PostConfigureHook = Rc<dyn Fn()>;

/// Transparent Vello window renderer with a post-configure hook and single-pass cat painting.
///
/// `anyrender_vello::VelloWindowRenderer::new` defaults to an opaque white `base_color` and
/// `wgpu` Metal configures `CAMetalLayer` as opaque during `resume` and `set_size`. This wrapper
/// clears the scene with [`Color::TRANSPARENT`], paints Haru's vector cat scene first when
/// configured, and invokes an optional platform hook after surface configuration or resize.
#[derive(Clone)]
pub struct HaruWindowRenderer {
    inner: Rc<RefCell<VelloWindowRenderer>>,
    post_configure: Rc<RefCell<Option<PostConfigureHook>>>,
    cat_params: Option<Arc<Mutex<CatPaintParams>>>,
    scale_factor: Rc<Cell<f64>>,
    last_size: Rc<Cell<(u32, u32)>>,
    sync_rendered: Rc<Cell<bool>>,
}

impl fmt::Debug for HaruWindowRenderer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("HaruWindowRenderer")
            .field("active", &self.is_active())
            .field(
                "has_post_configure_hook",
                &self.post_configure.borrow().is_some(),
            )
            .field("has_cat_params", &self.cat_params.is_some())
            .field("scale_factor", &self.scale_factor.get())
            .finish_non_exhaustive()
    }
}

impl Default for HaruWindowRenderer {
    fn default() -> Self {
        Self::new()
    }
}

impl HaruWindowRenderer {
    /// Creates a new renderer clearing each frame to [`Color::TRANSPARENT`].
    #[must_use]
    pub fn new() -> Self {
        Self::build(None)
    }

    /// Creates a new renderer that paints `params` in the same Vello pass before DOM content.
    #[must_use]
    pub fn with_cat_params(params: Arc<Mutex<CatPaintParams>>) -> Self {
        Self::build(Some(params))
    }

    fn build(cat_params: Option<Arc<Mutex<CatPaintParams>>>) -> Self {
        let renderer = VelloWindowRenderer::with_options(VelloRendererOptions {
            base_color: Color::TRANSPARENT,
            antialiasing_method: AaConfig::Area,
            ..VelloRendererOptions::default()
        });
        Self {
            inner: Rc::new(RefCell::new(renderer)),
            post_configure: Rc::new(RefCell::new(None)),
            cat_params,
            scale_factor: Rc::new(Cell::new(1.0)),
            last_size: Rc::new(Cell::new((0, 0))),
            sync_rendered: Rc::new(Cell::new(false)),
        }
    }

    /// Updates the logical-to-device scale factor applied to [`paint_cat_scene`].
    pub fn set_scale_factor(&self, scale: f64) {
        self.scale_factor.set(scale);
    }

    /// Returns `true` when the active GPU surface already matches `(width, height)`.
    #[must_use]
    pub fn matches_size(&self, width: u32, height: u32) -> bool {
        self.is_active() && self.last_size.get() == (width, height)
    }

    /// Marks the current frame as already presented by a synchronous resize render.
    pub fn mark_sync_rendered(&self) {
        self.sync_rendered.set(true);
    }

    /// Clears any pending synchronous-render suppression before scheduling a normal redraw.
    pub fn clear_sync_rendered(&self) {
        self.sync_rendered.set(false);
    }

    /// Consumes the synchronous-render suppression flag.
    #[must_use]
    pub fn take_sync_rendered(&self) -> bool {
        self.sync_rendered.replace(false)
    }

    /// Resizes the underlying GPU surface only when dimensions changed since the last configure.
    pub fn resize_surface(&self, width: u32, height: u32) {
        if self.is_active() && self.last_size.get() == (width, height) {
            return;
        }
        self.last_size.set((width, height));
        self.inner.borrow_mut().set_size(width, height);
        self.run_post_configure();
    }

    /// Registers a callback invoked after `resume` and `set_size` reconfigure the GPU surface.
    pub fn set_post_configure_hook(&self, hook: impl Fn() + 'static) {
        self.post_configure.borrow_mut().replace(Rc::new(hook));
    }

    /// Paints the vector cat scene first, then runs `draw_fn` while suppressing `PaintScene::reset`.
    ///
    /// `blitz_paint::paint_scene` starts by calling `scene.reset()`, which would otherwise erase
    /// everything drawn by [`paint_cat_scene`] before the DOM layer is encoded.
    pub fn render_overlay<F>(&self, draw_fn: F)
    where
        F: FnOnce(&mut PreserveScene<'_, VelloScenePainter<'_, '_>>),
    {
        let params = self.cat_params.as_ref().map(|slot| {
            slot.lock()
                .map_or_else(|poisoned| *poisoned.into_inner(), |guard| *guard)
        });
        let scale = self.scale_factor.get();
        self.inner.borrow_mut().render(|painter| {
            painter.reset();
            if let Some(params) = params {
                paint_cat_scene(painter, params, scale);
            }
            let mut wrapped = PreserveScene(painter);
            draw_fn(&mut wrapped);
        });
    }

    fn run_post_configure(&self) {
        let hook = self.post_configure.borrow().as_ref().map(Rc::clone);
        if let Some(hook) = hook {
            hook();
        }
    }
}

impl WindowRenderer for HaruWindowRenderer {
    type ScenePainter<'a>
        = <VelloWindowRenderer as WindowRenderer>::ScenePainter<'a>
    where
        Self: 'a;

    fn is_active(&self) -> bool {
        self.inner.borrow().is_active()
    }

    fn resume(&mut self, window: Arc<dyn WindowHandle>, width: u32, height: u32) {
        self.last_size.set((width, height));
        self.inner.borrow_mut().resume(window, width, height);
        self.run_post_configure();
    }

    fn suspend(&mut self) {
        self.last_size.set((0, 0));
        self.sync_rendered.set(false);
        self.inner.borrow_mut().suspend();
    }

    fn set_size(&mut self, width: u32, height: u32) {
        self.resize_surface(width, height);
    }

    fn render<F: FnOnce(&mut Self::ScenePainter<'_>)>(&mut self, draw_fn: F) {
        self.inner.borrow_mut().render(draw_fn);
    }
}

/// Forwards [`PaintScene`] commands while turning `reset` into a no-op to preserve base layers.
#[derive(Debug)]
pub struct PreserveScene<'a, S>(pub &'a mut S);

impl<S: PaintScene> PaintScene for PreserveScene<'_, S> {
    fn reset(&mut self) {}

    fn push_layer(
        &mut self,
        blend: impl Into<BlendMode>,
        alpha: f32,
        transform: Affine,
        clip: &impl Shape,
    ) {
        self.0.push_layer(blend, alpha, transform, clip);
    }

    fn pop_layer(&mut self) {
        self.0.pop_layer();
    }

    fn stroke<'a>(
        &mut self,
        style: &Stroke,
        transform: Affine,
        brush: impl Into<PaintRef<'a>>,
        brush_transform: Option<Affine>,
        shape: &impl Shape,
    ) {
        self.0
            .stroke(style, transform, brush, brush_transform, shape);
    }

    fn fill<'a>(
        &mut self,
        style: Fill,
        transform: Affine,
        brush: impl Into<PaintRef<'a>>,
        brush_transform: Option<Affine>,
        shape: &impl Shape,
    ) {
        self.0.fill(style, transform, brush, brush_transform, shape);
    }

    fn draw_glyphs<'a, 's: 'a>(
        &'s mut self,
        font: &'a FontData,
        font_size: f32,
        hint: bool,
        normalized_coords: &'a [NormalizedCoord],
        style: impl Into<StyleRef<'a>>,
        brush: impl Into<PaintRef<'a>>,
        brush_alpha: f32,
        transform: Affine,
        glyph_transform: Option<Affine>,
        glyphs: impl Iterator<Item = Glyph>,
    ) {
        self.0.draw_glyphs(
            font,
            font_size,
            hint,
            normalized_coords,
            style,
            brush,
            brush_alpha,
            transform,
            glyph_transform,
            glyphs,
        );
    }

    fn draw_box_shadow(
        &mut self,
        transform: Affine,
        rect: Rect,
        brush: Color,
        radius: f64,
        std_dev: f64,
    ) {
        self.0
            .draw_box_shadow(transform, rect, brush, radius, std_dev);
    }
}
