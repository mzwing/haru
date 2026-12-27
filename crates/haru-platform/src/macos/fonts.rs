//! Discovers renderable macOS system CJK UI fonts living outside `/System/Library/Fonts/`.

use std::fs::{self, File};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::SystemTime;

use memmap2::Mmap;

use crate::SharedFontBlob;

const ASSETS_V2_DIR: &str = "/System/Library/AssetsV2";
const FONT_ASSET_DIR_PREFIX: &str = "com_apple_MobileAsset_Font";
const SUPPLEMENT_PINGFANG_PATH: &str = "/System/Library/Fonts/Supplement/PingFang.ttc";

/// Memory-maps the newest SFNT-renderable `PingFang.ttc` residing outside `/System/Library/Fonts/`.
#[must_use]
pub fn load_system_ui_fonts() -> Vec<SharedFontBlob> {
    let mut best: Option<(SystemTime, SharedFontBlob)> = None;
    for candidate in pingfang_candidates() {
        let Ok(meta) = fs::metadata(&candidate) else {
            continue;
        };
        if !meta.is_file() {
            continue;
        }
        let modified = meta.modified().unwrap_or(SystemTime::UNIX_EPOCH);
        if best.as_ref().is_some_and(|(prev, _)| modified <= *prev) {
            continue;
        }
        let Ok(file) = File::open(&candidate) else {
            continue;
        };
        // SAFETY: OS-managed font assets under `/System/Library/` are immutable regular files
        // during process lifetime and mapped strictly read-only.
        let Ok(mmap) = (unsafe { Mmap::map(&file) }) else {
            continue;
        };
        if !has_renderable_outlines(&mmap) {
            continue;
        }
        let blob: SharedFontBlob = Arc::new(mmap);
        best = Some((modified, blob));
    }

    best.into_iter().map(|(_, blob)| blob).collect()
}

fn pingfang_candidates() -> Vec<PathBuf> {
    let mut paths = Vec::new();
    let supplement = Path::new(SUPPLEMENT_PINGFANG_PATH);
    if supplement.exists() {
        paths.push(supplement.to_path_buf());
    }

    let Ok(font_dirs) = fs::read_dir(ASSETS_V2_DIR) else {
        return paths;
    };
    for font_dir_entry in font_dirs.flatten() {
        let dir_name = font_dir_entry.file_name();
        if !dir_name
            .to_string_lossy()
            .starts_with(FONT_ASSET_DIR_PREFIX)
        {
            continue;
        }
        let Ok(assets) = fs::read_dir(font_dir_entry.path()) else {
            continue;
        };
        for asset_entry in assets.flatten() {
            let candidate = asset_entry.path().join("AssetData").join("PingFang.ttc");
            if candidate.exists() {
                paths.push(candidate);
            }
        }
    }
    paths
}

/// Checks that an SFNT or TTC font contains standard outlines (`glyf`, `CFF `, or `CFF2`) and
/// rejects CoreText-only `hvgl` glyph tables that `skrifa` cannot rasterize.
fn has_renderable_outlines(bytes: &[u8]) -> bool {
    let Some(header_prefix) = bytes.get(0..12) else {
        return false;
    };
    let face_offset = if header_prefix[0..4] == *b"ttcf" {
        let num_fonts = u32::from_be_bytes([
            header_prefix[8],
            header_prefix[9],
            header_prefix[10],
            header_prefix[11],
        ]);
        if num_fonts == 0 {
            return false;
        }
        let Some(first_offset_bytes) = bytes.get(12..16) else {
            return false;
        };
        let Ok(offset) = usize::try_from(u32::from_be_bytes([
            first_offset_bytes[0],
            first_offset_bytes[1],
            first_offset_bytes[2],
            first_offset_bytes[3],
        ])) else {
            return false;
        };
        offset
    } else {
        0
    };

    let Some(face_end) = face_offset.checked_add(12) else {
        return false;
    };
    let Some(face_header) = bytes.get(face_offset..face_end) else {
        return false;
    };
    let num_tables = usize::from(u16::from_be_bytes([face_header[4], face_header[5]]));
    let Some(dir_len) = num_tables.checked_mul(16) else {
        return false;
    };
    let Some(dir_end) = face_end.checked_add(dir_len) else {
        return false;
    };
    let Some(directory) = bytes.get(face_end..dir_end) else {
        return false;
    };

    let mut has_outline = false;
    for entry in directory.as_chunks::<16>().0 {
        let tag = &entry[0..4];
        if tag == b"hvgl" {
            return false;
        }
        if matches!(tag, b"glyf" | b"CFF " | b"CFF2") {
            has_outline = true;
        }
    }
    has_outline
}

#[cfg(test)]
mod tests {
    use super::*;

    fn synthetic_sfnt(tags: &[[u8; 4]]) -> Vec<u8> {
        let mut bytes = vec![0_u8, 1, 0, 0];
        let count = u16::try_from(tags.len()).expect("table count fits in u16");
        bytes.extend_from_slice(&count.to_be_bytes());
        bytes.extend_from_slice(&[0_u8; 6]);
        for tag in tags {
            bytes.extend_from_slice(tag);
            bytes.extend_from_slice(&[0_u8; 12]);
        }
        bytes
    }

    #[test]
    fn outline_check_accepts_standard_sfnt_and_rejects_hvgl() {
        assert!(has_renderable_outlines(&synthetic_sfnt(&[*b"CFF "])));
        assert!(has_renderable_outlines(&synthetic_sfnt(&[*b"glyf"])));
        assert!(has_renderable_outlines(&synthetic_sfnt(&[*b"CFF2"])));
        assert!(!has_renderable_outlines(&synthetic_sfnt(&[*b"hvgl"])));
        assert!(!has_renderable_outlines(&synthetic_sfnt(&[
            *b"CFF ", *b"hvgl",
        ])));
        assert!(!has_renderable_outlines(&synthetic_sfnt(&[*b"cmap"])));
        assert!(!has_renderable_outlines(b"short"));
    }

    #[test]
    fn outline_check_parses_ttc_first_face() {
        let sfnt = synthetic_sfnt(&[*b"CFF "]);
        let mut ttc = Vec::new();
        ttc.extend_from_slice(b"ttcf");
        ttc.extend_from_slice(&1_u16.to_be_bytes());
        ttc.extend_from_slice(&0_u16.to_be_bytes());
        ttc.extend_from_slice(&1_u32.to_be_bytes());
        ttc.extend_from_slice(&16_u32.to_be_bytes());
        ttc.extend_from_slice(&sfnt);
        assert!(has_renderable_outlines(&ttc));
    }
}
