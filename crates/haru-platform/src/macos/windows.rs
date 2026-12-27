//! Zero-permission window enumeration, bundle-ID lookup, and `libproc` working-directory queries.

use std::collections::HashMap;
use std::ffi::OsStr;
use std::mem::MaybeUninit;
use std::os::unix::ffi::OsStrExt;
use std::path::PathBuf;
use std::{fs, ptr};

use objc2_app_kit::NSRunningApplication;
use objc2_core_foundation::{
    CFArray, CFDictionary, CFNumber, CFRetained, CFString, CFType, CGRect,
};
use objc2_core_graphics::{
    CGRectMakeWithDictionaryRepresentation, CGWindowListCopyWindowInfo, CGWindowListOption,
    kCGNullWindowID, kCGWindowAlpha, kCGWindowBounds, kCGWindowLayer, kCGWindowName,
    kCGWindowNumber, kCGWindowOwnerName, kCGWindowOwnerPID,
};

use crate::{Rect, WindowId, WindowSnapshot};

/// Lists visible standard application windows front-to-back without requiring permissions.
#[must_use]
pub fn list_visible_windows(exclude_pid: u32) -> Vec<WindowSnapshot> {
    let options =
        CGWindowListOption::OptionOnScreenOnly | CGWindowListOption::ExcludeDesktopElements;
    let Some(info_list) = CGWindowListCopyWindowInfo(options, kCGNullWindowID) else {
        return Vec::new();
    };

    let mut bundle_cache: HashMap<u32, Option<String>> = HashMap::new();
    let mut windows = Vec::new();
    let count = info_list.len();

    // SAFETY: CoreGraphics exports these window dictionary keys as immutable static CFStrings.
    let key_layer = unsafe { kCGWindowLayer };
    // SAFETY: CoreGraphics exports these window dictionary keys as immutable static CFStrings.
    let key_alpha = unsafe { kCGWindowAlpha };
    // SAFETY: CoreGraphics exports these window dictionary keys as immutable static CFStrings.
    let key_pid = unsafe { kCGWindowOwnerPID };
    // SAFETY: CoreGraphics exports these window dictionary keys as immutable static CFStrings.
    let key_number = unsafe { kCGWindowNumber };
    // SAFETY: CoreGraphics exports these window dictionary keys as immutable static CFStrings.
    let key_bounds = unsafe { kCGWindowBounds };
    // SAFETY: CoreGraphics exports these window dictionary keys as immutable static CFStrings.
    let key_owner_name = unsafe { kCGWindowOwnerName };
    // SAFETY: CoreGraphics exports these window dictionary keys as immutable static CFStrings.
    let key_name = unsafe { kCGWindowName };

    for index in 0..count {
        let Some(dict) = dict_at(&info_list, index) else {
            continue;
        };
        let layer = dict_i64(&dict, key_layer).unwrap_or(-1);
        if layer != 0 {
            continue;
        }
        let alpha = dict_f64(&dict, key_alpha).unwrap_or(1.0);
        if alpha <= 0.0 {
            continue;
        }
        let Some(pid_raw) = dict_i64(&dict, key_pid) else {
            continue;
        };
        let Ok(pid) = u32::try_from(pid_raw) else {
            continue;
        };
        if pid == 0 || pid == exclude_pid {
            continue;
        }
        let Some(id_raw) = dict_i64(&dict, key_number) else {
            continue;
        };
        let Ok(id_u32) = u32::try_from(id_raw) else {
            continue;
        };
        let Some(bounds) = dict_rect(&dict, key_bounds) else {
            continue;
        };

        let app_name = dict_string(&dict, key_owner_name).unwrap_or_default();
        let title = dict_string(&dict, key_name).filter(|s| !s.is_empty());
        let bundle_id = bundle_cache
            .entry(pid)
            .or_insert_with(|| lookup_bundle_id(pid))
            .clone();

        windows.push(WindowSnapshot {
            id: WindowId(id_u32),
            pid,
            app_name,
            bundle_id,
            title,
            bounds,
            z_order: windows.len(),
        });
    }

    windows
}

/// Returns `true` when `window_id` still exists in `WindowServer` across Spaces and minimized states.
#[must_use]
pub fn window_exists(window_id: WindowId) -> bool {
    CGWindowListCopyWindowInfo(CGWindowListOption::OptionIncludingWindow, window_id.0)
        .is_some_and(|list| !list.is_empty())
}

/// Resolves the canonical current working directory of `pid` using `proc_pidinfo`.
#[must_use]
pub fn resolve_process_cwd(pid: u32) -> Option<PathBuf> {
    let pid_i32 = i32::try_from(pid).ok()?;
    let mut vpi = MaybeUninit::<libc::proc_vnodepathinfo>::uninit();
    let expected_size = i32::try_from(size_of::<libc::proc_vnodepathinfo>()).ok()?;

    // SAFETY: `vpi` is a properly aligned writable buffer of `expected_size` bytes for the kernel
    // to populate with `PROC_PIDVNODEPATHINFO`.
    let bytes_written = unsafe {
        libc::proc_pidinfo(
            pid_i32,
            libc::PROC_PIDVNODEPATHINFO,
            0,
            vpi.as_mut_ptr().cast::<libc::c_void>(),
            expected_size,
        )
    };
    if bytes_written != expected_size {
        return None;
    }

    // SAFETY: `proc_pidinfo` reported writing the full `proc_vnodepathinfo` struct.
    let initialized = unsafe { vpi.assume_init() };
    let path_cchars = initialized.pvi_cdir.vip_path.as_flattened();
    let nul_pos = path_cchars.iter().position(|&ch| ch == 0)?;
    if nul_pos == 0 {
        return None;
    }
    let raw_bytes: Vec<u8> = path_cchars[..nul_pos]
        .iter()
        .map(|&ch| u8::from_ne_bytes(ch.to_ne_bytes()))
        .collect();
    let path = PathBuf::from(OsStr::from_bytes(&raw_bytes));
    fs::canonicalize(path).ok()
}

/// Looks up the reverse-DNS bundle identifier for a running process.
fn lookup_bundle_id(pid: u32) -> Option<String> {
    let pid_i32 = i32::try_from(pid).ok()?;
    let app = NSRunningApplication::runningApplicationWithProcessIdentifier(pid_i32)?;
    app.bundleIdentifier().map(|id| id.to_string())
}

/// Retains a borrowed CoreFoundation object pointer as an owned `CFType`.
///
/// # Safety
///
/// `value_ptr` must be null or point to a valid CoreFoundation object that stays alive for the
/// duration of the retain call.
unsafe fn retain_cftype(value_ptr: *const libc::c_void) -> Option<CFRetained<CFType>> {
    let raw = ptr::NonNull::new(value_ptr.cast_mut().cast::<CFType>())?;
    // SAFETY: The caller guarantees `raw` points to a live CoreFoundation object while retaining.
    Some(unsafe { CFRetained::retain(raw) })
}

/// Extracts a retained `CFDictionary` entry at `index` from a `CFArray`.
fn dict_at(array: &CFArray, index: usize) -> Option<CFRetained<CFDictionary>> {
    let cf_index = isize::try_from(index).ok()?;
    // SAFETY: `index < array.len()` is checked by callers.
    let value_ptr = unsafe { array.value_at_index(cf_index) };
    // SAFETY: The borrowed element stays valid while `array` lives.
    let value = unsafe { retain_cftype(value_ptr) }?;
    value.downcast::<CFDictionary>().ok()
}

/// Reads a `CFType` value for `key` from `dict`.
fn dict_value(dict: &CFDictionary, key: &CFString) -> Option<CFRetained<CFType>> {
    let key_ptr = ptr::from_ref(key).cast::<libc::c_void>();
    // SAFETY: `dict` is a valid `CFDictionary` and `key` is a valid static `CFString`.
    let value_ptr = unsafe { dict.value(key_ptr) };
    // SAFETY: The borrowed value stays valid while `dict` lives.
    unsafe { retain_cftype(value_ptr) }
}

/// Reads an integer `CFNumber` entry from a CoreGraphics window dictionary.
fn dict_i64(dict: &CFDictionary, key: &CFString) -> Option<i64> {
    let value = dict_value(dict, key)?;
    let number = value.downcast::<CFNumber>().ok()?;
    number.as_i64()
}

/// Reads a floating-point `CFNumber` entry from a CoreGraphics window dictionary.
fn dict_f64(dict: &CFDictionary, key: &CFString) -> Option<f64> {
    let value = dict_value(dict, key)?;
    let number = value.downcast::<CFNumber>().ok()?;
    number.as_f64()
}

/// Reads a `CFString` entry from a CoreGraphics window dictionary.
fn dict_string(dict: &CFDictionary, key: &CFString) -> Option<String> {
    let value = dict_value(dict, key)?;
    let cf_str = value.downcast::<CFString>().ok()?;
    Some(cf_str.to_string())
}

/// Reads a `CGRect` encoded inside a `CFDictionary` entry.
fn dict_rect(dict: &CFDictionary, key: &CFString) -> Option<Rect> {
    let value = dict_value(dict, key)?;
    let rect_dict = value.downcast::<CFDictionary>().ok()?;
    let mut cg_rect = CGRect::ZERO;
    #[expect(
        ffi_unwind_calls,
        reason = "objc2-core-graphics binds CGRectMakeWithDictionaryRepresentation as extern C-unwind"
    )]
    // SAFETY: `rect_dict` is a valid `CFDictionary` and `cg_rect` is a valid writable `CGRect`.
    let ok = unsafe { CGRectMakeWithDictionaryRepresentation(Some(&rect_dict), &raw mut cg_rect) };
    if !ok {
        return None;
    }
    Some(Rect::new(
        cg_rect.origin.x,
        cg_rect.origin.y,
        cg_rect.size.width,
        cg_rect.size.height,
    ))
}
