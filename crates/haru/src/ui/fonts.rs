//! System UI font registration aligning `parley` / Blitz text rendering with the host OS.

use std::iter;

use blitz_dom::FontContext;
use haru_platform::PlatformBackend;
use parley::fontique::{FamilyId, Script};
use peniko::Blob;

/// Builds a [`FontContext`] keeping `GenericFamily::SystemUi` mapped to the host OS UI font
/// (`.SF NS` on macOS) while registering renderable CJK fallback fonts for Han script.
#[must_use]
pub fn build_system_font_context(backend: &dyn PlatformBackend) -> FontContext {
    let mut font_ctx = FontContext::default();
    let mut family_ids: Vec<FamilyId> = Vec::new();
    for blob in backend.load_system_ui_fonts() {
        for (family_id, _) in font_ctx.collection.register_fonts(Blob::new(blob), None) {
            if !family_ids.contains(&family_id) {
                family_ids.push(family_id);
            }
        }
    }
    // Leave GenericFamily::SystemUi untouched so fontique resolves slot 0 to .SF NS instead of
    // shadowing it with user-registered CJK families.
    if let Some(pingfang_sc) = font_ctx.collection.family_id("PingFang SC") {
        font_ctx
            .collection
            .append_fallbacks(Script(*b"Hani"), iter::once(pingfang_sc));
    } else if !family_ids.is_empty() {
        font_ctx
            .collection
            .append_fallbacks(Script(*b"Hani"), family_ids.into_iter());
    }
    font_ctx
}
