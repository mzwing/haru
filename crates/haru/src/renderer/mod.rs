//! Single-pass native Vello renderer for Haru's cat silhouette, ferrofluid bridge, and rim hood.

mod cat_paint;
mod window_renderer;

pub use self::cat_paint::{CatPaintParams, paint_cat_scene};
pub use self::window_renderer::{HaruWindowRenderer, PreserveScene};
