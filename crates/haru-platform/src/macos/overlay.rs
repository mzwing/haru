//! Accessory `NSWindow` overlays, non-activating `NSPanel` text input, and pointer monitors.

use std::cell::{Cell, RefCell};
use std::mem;
use std::ptr::{self, NonNull};
use std::rc::Rc;
use std::sync::{Arc, Once, OnceLock};

use block2::RcBlock;
use objc2::encode::{Encode, Encoding, RefEncode};
use objc2::ffi::{class_getInstanceMethod, class_replaceMethod, method_getTypeEncoding};
use objc2::rc::Retained;
use objc2::runtime::{AnyClass, AnyObject, AnyProtocol, Bool, ClassBuilder, Imp, Sel};
use objc2::{AnyThread as _, ClassType, MainThreadMarker, msg_send, sel};
use objc2_app_kit::{
    NSApplication, NSApplicationActivationPolicy, NSColor, NSEvent, NSEventMask,
    NSEventModifierFlags, NSEventType, NSFloatingWindowLevel, NSStatusWindowLevel, NSTrackingArea,
    NSTrackingAreaOptions, NSView, NSWindow, NSWindowCollectionBehavior,
};
use objc2_core_graphics::CGEvent;
use objc2_foundation::{NSArray, NSPoint, NSRect, NSString, ns_string};
use raw_window_handle::{RawWindowHandle, WindowHandle};

use crate::macos::screen;
use crate::{OverlayLevel, Point, Rect};

/// Kind of pointer event observed by [`PointerMonitor`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PointerEventKind {
    /// Pointer moved without a pressed button.
    Moved,
    /// Primary mouse button pressed down.
    LeftMouseDown,
    /// Pointer moved while the primary button is held.
    LeftMouseDragged,
    /// Primary mouse button released.
    LeftMouseUp,
    /// Secondary mouse button pressed down.
    RightMouseDown,
    /// Auxiliary mouse button pressed down.
    OtherMouseDown,
}

/// Pointer event normalized into top-left global logical screen coordinates.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PointerEvent {
    /// Event kind.
    pub kind: PointerEventKind,
    /// Global pointer location in top-left logical points.
    pub location: Point,
    /// `true` when AppKit routed the event directly to one of Haru's own overlay windows.
    pub is_local: bool,
}

/// RAII guard owning global and local `NSEvent` pointer monitors.
///
/// Both monitors are registered on the main thread and removed automatically in [`Drop`] using
/// `NSEvent::removeMonitor`, preventing leaked handlers or dangling callbacks. Keep the guard
/// alive on the main thread for the duration of event observation and drop it on the main thread.
pub struct PointerMonitor {
    global_monitor: Option<Retained<AnyObject>>,
    local_monitor: Option<Retained<AnyObject>>,
    // Keep the callback blocks alive until after both monitors are removed in Drop.
    _global_block: RcBlock<dyn Fn(NonNull<NSEvent>)>,
    _local_block: RcBlock<dyn Fn(NonNull<NSEvent>) -> *mut NSEvent>,
    _marker: MainThreadMarker,
}

impl std::fmt::Debug for PointerMonitor {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PointerMonitor")
            .field("has_global_monitor", &self.global_monitor.is_some())
            .field("has_local_monitor", &self.local_monitor.is_some())
            .finish_non_exhaustive()
    }
}

impl PointerMonitor {
    /// Installs observational global and local pointer monitors on the main thread.
    ///
    /// Returns `None` when called off the main thread. Global pointer monitoring requires no
    /// Accessibility prompt for mouse events on macOS.
    #[must_use]
    pub fn install<F>(callback: F) -> Option<Self>
    where
        F: Fn(PointerEvent) + 'static,
    {
        let marker = MainThreadMarker::new()?;
        let shared_cb = Arc::new(callback);
        let mask = NSEventMask::MouseMoved
            | NSEventMask::LeftMouseDown
            | NSEventMask::LeftMouseDragged
            | NSEventMask::LeftMouseUp
            | NSEventMask::RightMouseDown
            | NSEventMask::OtherMouseDown;

        let global_cb = Arc::clone(&shared_cb);
        let global_block = RcBlock::new(move |event_ptr: NonNull<NSEvent>| {
            // SAFETY: AppKit guarantees the event pointer is valid for the callback duration.
            let event = unsafe { event_ptr.as_ref() };
            if let Some(pointer_event) = translate_event(event, false) {
                global_cb(pointer_event);
            }
        });

        let local_cb = Arc::clone(&shared_cb);
        let local_block = RcBlock::new(move |event_ptr: NonNull<NSEvent>| -> *mut NSEvent {
            // SAFETY: AppKit guarantees the event pointer is valid for the callback duration.
            let event = unsafe { event_ptr.as_ref() };
            if let Some(pointer_event) = translate_event(event, true) {
                local_cb(pointer_event);
            }
            // Return the original event unmodified so normal widget handling proceeds.
            event_ptr.as_ptr()
        });

        let global_monitor =
            NSEvent::addGlobalMonitorForEventsMatchingMask_handler(mask, &global_block);
        // SAFETY: `local_block` is heap-backed via `RcBlock`, returns the incoming event pointer
        // unmodified, and is retained in `Self` until after `removeMonitor` executes on drop.
        let local_monitor =
            unsafe { NSEvent::addLocalMonitorForEventsMatchingMask_handler(mask, &local_block) };

        Some(Self {
            global_monitor,
            local_monitor,
            _global_block: global_block,
            _local_block: local_block,
            _marker: marker,
        })
    }
}

impl Drop for PointerMonitor {
    fn drop(&mut self) {
        if let Some(monitor) = self.global_monitor.take() {
            // SAFETY: `monitor` was returned by `addGlobalMonitorForEventsMatchingMask_handler`
            // and is removed once on the same main thread via `_marker`.
            unsafe { NSEvent::removeMonitor(&monitor) };
        }
        if let Some(monitor) = self.local_monitor.take() {
            // SAFETY: `monitor` was returned by `addLocalMonitorForEventsMatchingMask_handler`
            // and is removed once on the same main thread via `_marker`.
            unsafe { NSEvent::removeMonitor(&monitor) };
        }
    }
}

/// Applies accessory activation policy, role-appropriate window level, Space behavior, and no shadow.
pub fn configure_overlay_window(window_handle: WindowHandle<'_>, level: OverlayLevel) {
    let RawWindowHandle::AppKit(handle) = window_handle.as_raw() else {
        return;
    };
    let Some(mtm) = MainThreadMarker::new() else {
        return;
    };

    let app = NSApplication::sharedApplication(mtm);
    app.setActivationPolicy(NSApplicationActivationPolicy::Accessory);

    let ns_view_ptr = handle.ns_view.as_ptr().cast::<NSView>();
    // SAFETY: `WindowHandle<'_>` borrows a live AppKit window on the main thread for this call.
    let ns_view = unsafe { &*ns_view_ptr };
    let Some(window) = ns_view.window() else {
        return;
    };

    install_non_activating_window_hooks(&window);
    let ns_level = overlay_window_level(level);
    window.setLevel(ns_level);
    window.setCollectionBehavior(
        NSWindowCollectionBehavior::CanJoinAllSpaces
            | NSWindowCollectionBehavior::Stationary
            | NSWindowCollectionBehavior::FullScreenAuxiliary
            | NSWindowCollectionBehavior::IgnoresCycle,
    );
    window.setOpaque(false);
    window.setBackgroundColor(Some(&NSColor::clearColor()));
    window.setHasShadow(false);
    window.setMovableByWindowBackground(false);
    window.setAcceptsMouseMovedEvents(true);
    set_window_prevents_activation_on_ns_window(&window, true);
    install_always_active_tracking_area(ns_view);
    configure_view_layer_transparency(ns_view);
}

const fn overlay_window_level(level: OverlayLevel) -> isize {
    match level {
        OverlayLevel::NotchHost => NSStatusWindowLevel + 1,
        OverlayLevel::FloatingAvatar => NSFloatingWindowLevel,
    }
}

fn ns_window_and_view_from_handle(
    raw_window: WindowHandle<'_>,
) -> Option<(Retained<NSWindow>, &NSView)> {
    let RawWindowHandle::AppKit(handle) = raw_window.as_raw() else {
        return None;
    };
    MainThreadMarker::new()?;
    let ns_view_ptr = handle.ns_view.as_ptr().cast::<NSView>();
    // SAFETY: `WindowHandle<'_>` borrows a live AppKit window on the main thread for this call.
    let ns_view = unsafe { &*ns_view_ptr };
    let window = ns_view.window()?;
    Some((window, ns_view))
}

fn ns_window_from_handle(raw_window: WindowHandle<'_>) -> Option<Retained<NSWindow>> {
    ns_window_and_view_from_handle(raw_window).map(|(window, _)| window)
}

/// Updates the native stacking level of `raw_window` without activating the application.
#[must_use]
pub fn set_overlay_level(raw_window: WindowHandle<'_>, level: OverlayLevel) -> bool {
    let Some(window) = ns_window_from_handle(raw_window) else {
        return false;
    };
    window.setLevel(overlay_window_level(level));
    true
}

/// Shows or hides `raw_window` using `orderFront:` / `orderOut:` so focus stays unchanged.
#[must_use]
pub fn set_overlay_visible(raw_window: WindowHandle<'_>, visible: bool) -> bool {
    let Some(window) = ns_window_from_handle(raw_window) else {
        return false;
    };
    if visible {
        window.orderFront(None);
    } else {
        window.orderOut(None);
    }
    true
}

/// Moves or resizes `raw_window` atomically in top-left global logical points.
#[must_use]
pub fn set_window_frame(raw_window: WindowHandle<'_>, rect: Rect) -> bool {
    let Some(window) = ns_window_from_handle(raw_window) else {
        return false;
    };
    let frame = screen::top_left_to_appkit_rect(rect, screen::primary_screen_height());
    window.setFrame_display(frame, false);
    true
}

struct SyncResizeGuard {
    transaction_cls: Option<&'static AnyClass>,
}

impl Drop for SyncResizeGuard {
    fn drop(&mut self) {
        if let Some(cls) = self.transaction_cls {
            // SAFETY: `cls` is `CATransaction` matching the earlier `+begin` on the main thread.
            let _: () = unsafe { msg_send![cls, commit] };
            // SAFETY: `cls` is `CATransaction` flushed on the main thread after committing so
            // updated layer bounds reach WindowServer without waiting for the outer runloop turn.
            let _: () = unsafe { msg_send![cls, flush] };
        }
    }
}

/// Updates `raw_window`'s frame and executes `render_fn` inside one `CATransaction`.
///
/// Implicit layer actions are disabled and `contentsGravity` anchors the existing drawable against
/// the stationary edge/center so `wgpu-hal`'s async `CAMetalLayer` presentation never stretches
/// across the new bounds during the resize frame.
#[must_use]
pub fn with_sync_resize_transaction(
    raw_window: WindowHandle<'_>,
    rect: Rect,
    render_fn: &mut dyn FnMut(),
) -> bool {
    let Some((window, ns_view)) = ns_window_and_view_from_handle(raw_window) else {
        return false;
    };

    let transaction_cls = AnyClass::get(c"CATransaction");
    if let Some(cls) = transaction_cls {
        // SAFETY: `cls` is the QuartzCore `CATransaction` class called on the main thread.
        let _: () = unsafe { msg_send![cls, begin] };
        // SAFETY: `cls` is the QuartzCore `CATransaction` class called on the main thread.
        let _: () = unsafe { msg_send![cls, setDisableActions: Bool::YES] };
    }
    let guard = SyncResizeGuard { transaction_cls };

    let old_frame = window.frame();
    let new_frame = screen::top_left_to_appkit_rect(rect, screen::primary_screen_height());
    let (gx, gy) = infer_resize_gravity(old_frame, new_frame);
    for layer in collect_view_layers(ns_view) {
        let gravity = gravity_for_layer(&layer, gx, gy);
        set_layer_contents_gravity(&layer, gravity);
    }
    window.setFrame_display(new_frame, false);
    render_fn();
    drop(guard);
    true
}

fn set_window_prevents_activation_on_ns_window(window: &NSWindow, prevents_activation: bool) {
    let sel = sel!(_setPreventsActivation:);
    // SAFETY: `window` is a live `NSWindow` queried on the main thread.
    let responds: Bool = unsafe { msg_send![window, respondsToSelector: sel] };
    if responds.as_bool() {
        let flag = if prevents_activation {
            Bool::YES
        } else {
            Bool::NO
        };
        // SAFETY: `respondsToSelector:` confirmed `window` implements `-_setPreventsActivation:`.
        let _: () = unsafe { msg_send![window, _setPreventsActivation: flag] };
    }
}

/// Installs an always-active tracking area once per `NSView` so hover works while inactive.
fn install_always_active_tracking_area(ns_view: &NSView) {
    let options = NSTrackingAreaOptions::MouseMoved
        | NSTrackingAreaOptions::MouseEnteredAndExited
        | NSTrackingAreaOptions::ActiveAlways
        | NSTrackingAreaOptions::InVisibleRect;
    let ns_view_addr = ptr::from_ref(ns_view);
    let already_installed = ns_view.trackingAreas().iter().any(|area| {
        area.options().contains(options)
            && area.owner().is_some_and(|owner| {
                ptr::eq(Retained::as_ptr(&owner).cast::<NSView>(), ns_view_addr)
            })
    });
    if already_installed {
        return;
    }
    let owner: &AnyObject = ns_view;
    // SAFETY: `ns_view` is a live `NSView` on the main thread; `InVisibleRect` tracks the full
    // visible bounds and `NSTrackingArea` keeps a weak/unretained reference to `owner`.
    let tracking_area = unsafe {
        NSTrackingArea::initWithRect_options_owner_userInfo(
            NSTrackingArea::alloc(),
            NSRect::ZERO,
            options,
            Some(owner),
            None,
        )
    };
    ns_view.addTrackingArea(&tracking_area);
}

fn collect_view_layers(ns_view: &NSView) -> Vec<Retained<AnyObject>> {
    // SAFETY: `ns_view` is a live `NSView` on the main thread; querying its optional `CALayer`
    // does not transfer ownership.
    let root_layer: Option<Retained<AnyObject>> = unsafe { msg_send![ns_view, layer] };
    let Some(root_layer) = root_layer else {
        return Vec::new();
    };
    let mut all_layers = Vec::new();
    let mut stack = vec![root_layer];
    while let Some(layer) = stack.pop() {
        // SAFETY: `layer` is a live `CALayer`; `sublayers` returns an optional array of child
        // `CALayer` objects (including any nested `CAMetalLayer`).
        let sublayers: Option<Retained<NSArray<AnyObject>>> =
            unsafe { msg_send![&layer, sublayers] };
        if let Some(sublayers) = sublayers {
            for sublayer in &sublayers {
                stack.push(sublayer);
            }
        }
        all_layers.push(layer);
    }
    all_layers
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum VisualX {
    Left,
    Center,
    Right,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum VisualY {
    Top,
    Center,
    Bottom,
}

fn infer_resize_gravity(old_frame: NSRect, new_frame: NSRect) -> (VisualX, VisualY) {
    let old_top = old_frame.origin.y + old_frame.size.height;
    let new_top = new_frame.origin.y + new_frame.size.height;
    let y = if (old_top - new_top).abs() <= 1.5 {
        VisualY::Top
    } else if (old_frame.origin.y - new_frame.origin.y).abs() <= 1.5 {
        VisualY::Bottom
    } else {
        VisualY::Center
    };
    let old_cx = old_frame.size.width.mul_add(0.5, old_frame.origin.x);
    let new_cx = new_frame.size.width.mul_add(0.5, new_frame.origin.x);
    let x = if (old_cx - new_cx).abs() <= 1.5 {
        VisualX::Center
    } else if (old_frame.origin.x - new_frame.origin.x).abs() <= 4.5 {
        VisualX::Left
    } else if ((old_frame.origin.x + old_frame.size.width)
        - (new_frame.origin.x + new_frame.size.width))
        .abs()
        <= 4.5
    {
        VisualX::Right
    } else {
        VisualX::Center
    };
    (x, y)
}

fn gravity_name(x: VisualX, y: VisualY, flipped: bool) -> &'static NSString {
    match (y, flipped, x) {
        (VisualY::Top, false, VisualX::Left) | (VisualY::Bottom, true, VisualX::Left) => {
            ns_string!("topLeft")
        }
        (VisualY::Top, false, VisualX::Center) | (VisualY::Bottom, true, VisualX::Center) => {
            ns_string!("top")
        }
        (VisualY::Top, false, VisualX::Right) | (VisualY::Bottom, true, VisualX::Right) => {
            ns_string!("topRight")
        }
        (VisualY::Bottom, false, VisualX::Left) | (VisualY::Top, true, VisualX::Left) => {
            ns_string!("bottomLeft")
        }
        (VisualY::Bottom, false, VisualX::Center) | (VisualY::Top, true, VisualX::Center) => {
            ns_string!("bottom")
        }
        (VisualY::Bottom, false, VisualX::Right) | (VisualY::Top, true, VisualX::Right) => {
            ns_string!("bottomRight")
        }
        (VisualY::Center, _, VisualX::Left) => ns_string!("left"),
        (VisualY::Center, _, VisualX::Center) => ns_string!("center"),
        (VisualY::Center, _, VisualX::Right) => ns_string!("right"),
    }
}

fn gravity_for_layer(layer: &AnyObject, x: VisualX, y: VisualY) -> &'static NSString {
    // SAFETY: `CALayer` implements `-contentsAreFlipped` returning `BOOL`.
    let flipped: Bool = unsafe { msg_send![layer, contentsAreFlipped] };
    gravity_name(x, y, flipped.as_bool())
}

fn set_layer_contents_gravity(layer: &AnyObject, gravity: &NSString) {
    // SAFETY: `CALayer` and `CAMetalLayer` implement `-setContentsGravity:(NSString *)`.
    let _: () = unsafe { msg_send![layer, setContentsGravity: gravity] };
}

/// Clears `opaque` on `ns_view`'s `CALayer` and descendant layers (including `wgpu`'s `CAMetalLayer`)
/// and replaces default `resize` gravity so async drawable swaps never stretch across resizing frames.
fn configure_view_layer_transparency(ns_view: &NSView) {
    let resize_gravity = ns_string!("resize");
    for layer in collect_view_layers(ns_view) {
        set_layer_non_opaque(&layer);
        // SAFETY: `CALayer` implements `-contentsGravity` returning an optional `NSString`.
        let current: Option<Retained<NSString>> = unsafe { msg_send![&layer, contentsGravity] };
        let should_default = current.is_none_or(|g| g.isEqualToString(resize_gravity));
        if should_default {
            let gravity = gravity_for_layer(&layer, VisualX::Center, VisualY::Top);
            set_layer_contents_gravity(&layer, gravity);
        }
    }
}

fn set_layer_non_opaque(layer: &AnyObject) {
    // SAFETY: `CALayer` and `CAMetalLayer` implement `-setOpaque:(BOOL)`.
    let _: () = unsafe { msg_send![layer, setOpaque: Bool::NO] };
}

/// Returns `true` when macOS enables Reduce Motion in Accessibility settings.
#[must_use]
pub fn prefers_reduced_motion() -> bool {
    let Some(cls) = AnyClass::get(c"NSWorkspace") else {
        return false;
    };
    // SAFETY: `+[NSWorkspace sharedWorkspace]` is a thread-safe AppKit singleton accessor taking no arguments.
    let workspace: Option<Retained<AnyObject>> = unsafe { msg_send![cls, sharedWorkspace] };
    let Some(ws) = workspace else {
        return false;
    };
    // SAFETY: `-[NSWorkspace accessibilityDisplayShouldReduceMotion]` is a read-only BOOL query taking no arguments.
    let reduce: Bool = unsafe { msg_send![&*ws, accessibilityDisplayShouldReduceMotion] };
    reduce.as_bool()
}

/// Returns the current global pointer position in top-left logical screen points.
#[must_use]
pub fn cursor_position() -> Point {
    if let Some(event) = CGEvent::new(None) {
        let loc = CGEvent::location(Some(&event));
        return Point::new(loc.x, loc.y);
    }
    let loc = NSEvent::mouseLocation();
    let primary_height = screen::primary_screen_height();
    Point::new(loc.x, primary_height - loc.y)
}

/// Keyboard and IME events emitted by [`ComposerInputPanel`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ComposerInputEvent {
    /// Committed text from direct typing or IME confirmation.
    Commit(String),
    /// Updated IME composition pre-edit string (empty when cleared).
    Preedit(String),
    /// Return or Enter pressed while no IME pre-edit was active.
    Submit,
    /// Escape pressed while no IME pre-edit was active.
    Cancel,
    /// Backspace pressed while no IME pre-edit was active.
    Backspace,
    /// `Cmd+Backspace` pressed while no IME pre-edit was active.
    ClearDraft,
    /// `Cmd+V` pressed.
    Paste,
    /// `Cmd+,` or `Ctrl+,` pressed.
    OpenSettings,
    /// The non-activating input panel resigned key focus externally.
    Blurred,
}

const NS_NOT_FOUND: usize = isize::MAX as usize;
const NS_WINDOW_STYLE_MASK_NONACTIVATING_PANEL: usize = 1 << 7;
const NS_BACKING_STORE_BUFFERED: usize = 2;

#[repr(C)]
#[derive(Clone, Copy)]
struct ObjcRange {
    location: usize,
    length: usize,
}

// SAFETY: `ObjcRange` matches Objective-C's `NSRange` (`_NSRange` with two `NSUInteger` fields).
unsafe impl Encode for ObjcRange {
    const ENCODING: Encoding = Encoding::Struct("_NSRange", &[usize::ENCODING, usize::ENCODING]);
}

// SAFETY: `RefEncode` matches Objective-C's `NSRange*` pointer encoding.
unsafe impl RefEncode for ObjcRange {
    const ENCODING_REF: Encoding = Encoding::Pointer(&Self::ENCODING);
}

type ConstrainFrameRectImp =
    unsafe extern "C-unwind" fn(*mut AnyObject, Sel, NSRect, *mut AnyObject) -> NSRect;
type BoolNoArgsImp = unsafe extern "C-unwind" fn(*mut AnyObject, Sel) -> Bool;
type ComposerInputCallback = Rc<dyn Fn(ComposerInputEvent)>;

static NON_ACTIVATING_HOOKS_ONCE: Once = Once::new();
static COMPOSER_PANEL_CLASS: OnceLock<&'static AnyClass> = OnceLock::new();
static COMPOSER_VIEW_CLASS: OnceLock<&'static AnyClass> = OnceLock::new();

struct InputOwner {
    panel_addr: usize,
    view_addr: usize,
    callback: ComposerInputCallback,
}

thread_local! {
    static INPUT_OWNER: RefCell<Option<InputOwner>> = const { RefCell::new(None) };
    static INPUT_MARKED_TEXT: RefCell<String> = const { RefCell::new(String::new()) };
    static INPUT_MARKED_UTF16_LEN: Cell<usize> = const { Cell::new(0) };
    static INPUT_HANDLED_IN_KEYDOWN: Cell<bool> = const { Cell::new(false) };
    static SUPPRESS_INPUT_RESIGN: Cell<bool> = const { Cell::new(false) };
}

fn set_marked_text_state(text: &str) {
    INPUT_MARKED_UTF16_LEN.set(text.encode_utf16().count());
    INPUT_MARKED_TEXT.with(|slot| {
        let mut buf = slot.borrow_mut();
        buf.clear();
        buf.push_str(text);
    });
}

fn take_marked_text_state() -> String {
    INPUT_MARKED_UTF16_LEN.set(0);
    INPUT_MARKED_TEXT.with(|slot| mem::take(&mut *slot.borrow_mut()))
}

fn clear_marked_text_state() {
    INPUT_MARKED_UTF16_LEN.set(0);
    INPUT_MARKED_TEXT.with(|slot| slot.borrow_mut().clear());
}

fn sanitize_committed_text(raw: &str) -> String {
    raw.chars()
        .map(|ch| if matches!(ch, '\r' | '\n') { ' ' } else { ch })
        .filter(|ch| !ch.is_control())
        .collect()
}

fn emit_from_view(view_ptr: *mut AnyObject, event: ComposerInputEvent) {
    let view_addr = view_ptr as usize;
    let cb = INPUT_OWNER.with(|slot| {
        slot.borrow()
            .as_ref()
            .filter(|owner| owner.view_addr == view_addr)
            .map(|owner| Rc::clone(&owner.callback))
    });
    if let Some(callback) = cb {
        callback(event);
    }
}

fn emit_from_panel(panel_ptr: *mut AnyObject, event: ComposerInputEvent) {
    let panel_addr = panel_ptr as usize;
    let cb = INPUT_OWNER.with(|slot| {
        slot.borrow()
            .as_ref()
            .filter(|owner| owner.panel_addr == panel_addr)
            .map(|owner| Rc::clone(&owner.callback))
    });
    if let Some(callback) = cb {
        callback(event);
    }
}

struct SuppressResignGuard(bool);

impl SuppressResignGuard {
    fn new() -> Self {
        Self(SUPPRESS_INPUT_RESIGN.replace(true))
    }
}

impl Drop for SuppressResignGuard {
    fn drop(&mut self) {
        SUPPRESS_INPUT_RESIGN.set(self.0);
    }
}

const unsafe extern "C-unwind" fn unconstrained_frame_rect(
    _this: *mut AnyObject,
    _cmd: Sel,
    frame_rect: NSRect,
    _screen: *mut AnyObject,
) -> NSRect {
    frame_rect
}

const unsafe extern "C-unwind" fn never_become_key_or_main(
    _this: *mut AnyObject,
    _cmd: Sel,
) -> Bool {
    Bool::NO
}

/// Returns `true` when `instance` is an instance of `target_cls` or a subclass (including KVO
/// dynamic subclasses such as `NSKVONotifying_WinitWindow`).
fn is_object_kind_of_class(instance: &AnyObject, target_cls: &AnyClass) -> bool {
    // SAFETY: `instance` is a live Objective-C object and `target_cls` is a registered class.
    let is_kind: Bool = unsafe { msg_send![instance, isKindOfClass: target_cls] };
    is_kind.as_bool()
}

/// Replaces `sel` directly on `target_cls` using the method's existing Objective-C type encoding.
#[expect(
    ffi_unwind_calls,
    reason = "Objective-C runtime method lookup and replacement use C-unwind ABI on Apple platforms"
)]
unsafe fn replace_method_on_class(target_cls: &AnyClass, sel: Sel, replacement_imp: Imp) -> bool {
    // SAFETY: `target_cls` is a live Objective-C subclass verified by the caller.
    let method = unsafe { class_getInstanceMethod(target_cls, sel) };
    if method.is_null() {
        return false;
    }
    // SAFETY: `method` is verified non-null immediately above.
    let encoding = unsafe { method_getTypeEncoding(method) };
    if encoding.is_null() {
        return false;
    }
    // SAFETY: caller guarantees `replacement_imp` matches the selector's ABI and `target_cls` is
    // a verified subclass (never `base_cls`).
    let _ = unsafe {
        class_replaceMethod(
            ptr::from_ref(target_cls).cast_mut(),
            sel,
            replacement_imp,
            encoding,
        )
    };
    true
}

/// Overrides `constrainFrameRect:toScreen:`, `canBecomeKeyWindow`, and `canBecomeMainWindow`
/// directly on `target_cls` (never `base_cls`) so subclasses and KVO dynamic subclasses stay
/// unconstrained, non-key, and non-main.
fn install_non_activating_hooks_on_class(
    instance: &AnyObject,
    target_cls: &AnyClass,
    base_cls: &AnyClass,
) -> bool {
    if ptr::eq(target_cls, base_cls) || !is_object_kind_of_class(instance, target_cls) {
        return false;
    }
    let frame_fn: ConstrainFrameRectImp = unconstrained_frame_rect;
    // SAFETY: `unconstrained_frame_rect` matches `constrainFrameRect:toScreen:`.
    let frame_imp: Imp = unsafe { mem::transmute::<ConstrainFrameRectImp, Imp>(frame_fn) };
    let bool_fn: BoolNoArgsImp = never_become_key_or_main;
    // SAFETY: `never_become_key_or_main` matches `canBecomeKeyWindow` and `canBecomeMainWindow`.
    let bool_imp: Imp = unsafe { mem::transmute::<BoolNoArgsImp, Imp>(bool_fn) };

    // SAFETY: `target_cls` is a verified subclass distinct from `base_cls`.
    let frame_ok = unsafe {
        replace_method_on_class(target_cls, sel!(constrainFrameRect:toScreen:), frame_imp)
    };
    // SAFETY: `target_cls` is a verified subclass distinct from `base_cls`.
    let key_ok = unsafe { replace_method_on_class(target_cls, sel!(canBecomeKeyWindow), bool_imp) };
    // SAFETY: `target_cls` is a verified subclass distinct from `base_cls`.
    let main_ok =
        unsafe { replace_method_on_class(target_cls, sel!(canBecomeMainWindow), bool_imp) };
    frame_ok && key_ok && main_ok
}

/// Locks `WinitWindow` overlays to unconstrained, non-key, non-main windows so clicks, drags,
/// popovers, and winit's launch activation hook never steal focus or clamp frames below `33pt`.
fn install_non_activating_window_hooks(window: &NSWindow) {
    let Some(winit_cls) = AnyClass::get(c"WinitWindow") else {
        return;
    };
    // Use `isKindOfClass:` because winit's KVO observer swizzles `isa` to
    // `NSKVONotifying_WinitWindow`.
    if !is_object_kind_of_class(window, winit_cls) {
        return;
    }
    NON_ACTIVATING_HOOKS_ONCE.call_once(|| {
        let _ = install_non_activating_hooks_on_class(window, winit_cls, NSWindow::class());
    });
}

const extern "C-unwind" fn panel_can_become_key(_this: *mut AnyObject, _cmd: Sel) -> Bool {
    Bool::YES
}

const extern "C-unwind" fn panel_can_become_main(_this: *mut AnyObject, _cmd: Sel) -> Bool {
    Bool::NO
}

unsafe extern "C-unwind" fn panel_resign_key_window(this: *mut AnyObject, _cmd: Sel) {
    if this.is_null() {
        return;
    }
    // SAFETY: AppKit supplies a live non-null `HaruComposerInputPanel` receiver.
    let panel = unsafe { &*this };
    if let Some(ns_panel_cls) = AnyClass::get(c"NSPanel") {
        // SAFETY: `panel` is a live `HaruComposerInputPanel` whose superclass is `NSPanel`.
        let _: () = unsafe { msg_send![super(panel, ns_panel_cls), resignKeyWindow] };
    }
    if !SUPPRESS_INPUT_RESIGN.get() {
        emit_from_panel(this, ComposerInputEvent::Blurred);
    }
}

const extern "C-unwind" fn input_view_accepts_first_responder(
    _this: *mut AnyObject,
    _cmd: Sel,
) -> Bool {
    Bool::YES
}

const extern "C-unwind" fn input_view_touch_bar(
    _this: *mut AnyObject,
    _cmd: Sel,
) -> *mut AnyObject {
    ptr::null_mut()
}

extern "C-unwind" fn input_view_has_marked_text(_this: *mut AnyObject, _cmd: Sel) -> Bool {
    if INPUT_MARKED_UTF16_LEN.get() > 0 {
        Bool::YES
    } else {
        Bool::NO
    }
}

extern "C-unwind" fn input_view_marked_range(_this: *mut AnyObject, _cmd: Sel) -> ObjcRange {
    let len = INPUT_MARKED_UTF16_LEN.get();
    if len > 0 {
        ObjcRange {
            location: 0,
            length: len,
        }
    } else {
        ObjcRange {
            location: NS_NOT_FOUND,
            length: 0,
        }
    }
}

const extern "C-unwind" fn input_view_selected_range(
    _this: *mut AnyObject,
    _cmd: Sel,
) -> ObjcRange {
    ObjcRange {
        location: NS_NOT_FOUND,
        length: 0,
    }
}

extern "C-unwind" fn input_view_valid_attributes(
    _this: *mut AnyObject,
    _cmd: Sel,
) -> *mut AnyObject {
    let attrs: Retained<NSArray<NSString>> = NSArray::new();
    Retained::autorelease_return(attrs).cast::<AnyObject>()
}

const unsafe extern "C-unwind" fn input_view_attributed_substring(
    _this: *mut AnyObject,
    _cmd: Sel,
    _range: ObjcRange,
    _actual_range: *mut ObjcRange,
) -> *mut AnyObject {
    ptr::null_mut()
}

const extern "C-unwind" fn input_view_character_index_for_point(
    _this: *mut AnyObject,
    _cmd: Sel,
    _point: NSPoint,
) -> usize {
    0
}

unsafe extern "C-unwind" fn input_view_first_rect(
    this: *mut AnyObject,
    _cmd: Sel,
    range: ObjcRange,
    actual_range: *mut ObjcRange,
) -> NSRect {
    if !actual_range.is_null() {
        // SAFETY: AppKit supplies a valid writable out-pointer when `actual_range` is non-null.
        unsafe { *actual_range = range };
    }
    if this.is_null() {
        return NSRect::ZERO;
    }
    // SAFETY: `this` is a live `HaruComposerInputView` subclass of `NSView`.
    let view = unsafe { &*this.cast::<NSView>() };
    view.window().map_or(NSRect::ZERO, |window| window.frame())
}

unsafe extern "C-unwind" fn input_view_set_marked_text(
    this: *mut AnyObject,
    _cmd: Sel,
    string_obj: *mut AnyObject,
    _selected_range: ObjcRange,
    _replacement_range: ObjcRange,
) {
    let text = if string_obj.is_null() {
        String::new()
    } else {
        extract_objc_string(string_obj).unwrap_or_default()
    };
    set_marked_text_state(&text);
    INPUT_HANDLED_IN_KEYDOWN.set(true);
    emit_from_view(this, ComposerInputEvent::Preedit(text));
}

extern "C-unwind" fn input_view_unmark_text(this: *mut AnyObject, _cmd: Sel) {
    let marked = take_marked_text_state();
    if !marked.is_empty() {
        INPUT_HANDLED_IN_KEYDOWN.set(true);
        let clean = sanitize_committed_text(&marked);
        if clean.is_empty() {
            emit_from_view(this, ComposerInputEvent::Preedit(String::new()));
        } else {
            emit_from_view(this, ComposerInputEvent::Commit(clean));
        }
    }
}

unsafe extern "C-unwind" fn input_view_insert_text(
    this: *mut AnyObject,
    _cmd: Sel,
    string_obj: *mut AnyObject,
    _replacement_range: ObjcRange,
) {
    let had_marked = INPUT_MARKED_UTF16_LEN.get() > 0;
    clear_marked_text_state();
    INPUT_HANDLED_IN_KEYDOWN.set(true);
    if string_obj.is_null() {
        if had_marked {
            emit_from_view(this, ComposerInputEvent::Preedit(String::new()));
        }
        return;
    }
    let Some(raw) = extract_objc_string(string_obj) else {
        if had_marked {
            emit_from_view(this, ComposerInputEvent::Preedit(String::new()));
        }
        return;
    };
    let clean = sanitize_committed_text(&raw);
    if !clean.is_empty() {
        emit_from_view(this, ComposerInputEvent::Commit(clean));
    } else if had_marked {
        emit_from_view(this, ComposerInputEvent::Preedit(String::new()));
    }
}

const extern "C-unwind" fn input_view_do_command(_this: *mut AnyObject, _cmd: Sel, _selector: Sel) {
}

unsafe extern "C-unwind" fn input_view_key_down(
    this: *mut AnyObject,
    _cmd: Sel,
    event_ptr: *mut NSEvent,
) {
    if this.is_null() || event_ptr.is_null() {
        return;
    }
    // SAFETY: AppKit supplies a live `HaruComposerInputView` receiver for `keyDown:`.
    let view = unsafe { &*this.cast::<NSView>() };
    // SAFETY: AppKit supplies a valid non-null `NSEvent` for the duration of `keyDown:`.
    let event = unsafe { &*event_ptr };
    let flags = event.modifierFlags();
    let has_cmd = flags.contains(NSEventModifierFlags::Command);
    let has_ctrl = flags.contains(NSEventModifierFlags::Control);
    let key_code = event.keyCode();
    let had_marked = INPUT_MARKED_UTF16_LEN.get() > 0;
    let chars_ign = event.charactersIgnoringModifiers().map(|s| s.to_string());

    if (has_cmd || has_ctrl) && (key_code == 43 || chars_ign.as_deref() == Some(",")) {
        emit_from_view(this, ComposerInputEvent::OpenSettings);
        return;
    }
    if has_cmd {
        if key_code == 9
            || chars_ign
                .as_deref()
                .is_some_and(|s| s.eq_ignore_ascii_case("v"))
        {
            emit_from_view(this, ComposerInputEvent::Paste);
        } else if key_code == 51 && !had_marked {
            emit_from_view(this, ComposerInputEvent::ClearDraft);
        }
        return;
    }

    INPUT_HANDLED_IN_KEYDOWN.set(false);
    let events = NSArray::from_slice(&[event]);
    // SAFETY: `view` is a live `HaruComposerInputView` handling `keyDown:` on the main thread.
    let _: () = unsafe { msg_send![view, interpretKeyEvents: &*events] };

    if !INPUT_HANDLED_IN_KEYDOWN.get() && !had_marked {
        match key_code {
            36 | 76 => emit_from_view(this, ComposerInputEvent::Submit),
            53 => emit_from_view(this, ComposerInputEvent::Cancel),
            51 => emit_from_view(this, ComposerInputEvent::Backspace),
            _ => {}
        }
    }
}

fn composer_panel_class() -> Option<&'static AnyClass> {
    if let Some(cls) = COMPOSER_PANEL_CLASS.get() {
        return Some(*cls);
    }
    let ns_panel_cls = AnyClass::get(c"NSPanel")?;
    let mut builder = ClassBuilder::new(c"HaruComposerInputPanel", ns_panel_cls)?;
    let can_become_key: extern "C-unwind" fn(*mut AnyObject, Sel) -> Bool = panel_can_become_key;
    let can_become_main: extern "C-unwind" fn(*mut AnyObject, Sel) -> Bool = panel_can_become_main;
    let constrain_frame: ConstrainFrameRectImp = unconstrained_frame_rect;
    let resign_key: unsafe extern "C-unwind" fn(*mut AnyObject, Sel) = panel_resign_key_window;
    // SAFETY: signature matches `-[NSWindow canBecomeKeyWindow]`.
    unsafe { builder.add_method(sel!(canBecomeKeyWindow), can_become_key) };
    // SAFETY: signature matches `-[NSWindow canBecomeMainWindow]`.
    unsafe { builder.add_method(sel!(canBecomeMainWindow), can_become_main) };
    // SAFETY: signature matches `-[NSWindow constrainFrameRect:toScreen:]`.
    unsafe { builder.add_method(sel!(constrainFrameRect:toScreen:), constrain_frame) };
    // SAFETY: signature matches `-[NSWindow resignKeyWindow]`.
    unsafe { builder.add_method(sel!(resignKeyWindow), resign_key) };
    let cls = builder.register();
    let _ = COMPOSER_PANEL_CLASS.set(cls);
    Some(cls)
}

fn composer_view_class() -> Option<&'static AnyClass> {
    if let Some(cls) = COMPOSER_VIEW_CLASS.get() {
        return Some(*cls);
    }
    let mut builder = ClassBuilder::new(c"HaruComposerInputView", NSView::class())?;
    if let Some(protocol) = AnyProtocol::get(c"NSTextInputClient") {
        let _ = builder.add_protocol(protocol);
    }
    let accepts_fr: extern "C-unwind" fn(*mut AnyObject, Sel) -> Bool =
        input_view_accepts_first_responder;
    let touch_bar: extern "C-unwind" fn(*mut AnyObject, Sel) -> *mut AnyObject =
        input_view_touch_bar;
    let has_marked: extern "C-unwind" fn(*mut AnyObject, Sel) -> Bool = input_view_has_marked_text;
    let marked_range: extern "C-unwind" fn(*mut AnyObject, Sel) -> ObjcRange =
        input_view_marked_range;
    let selected_range: extern "C-unwind" fn(*mut AnyObject, Sel) -> ObjcRange =
        input_view_selected_range;
    let valid_attrs: extern "C-unwind" fn(*mut AnyObject, Sel) -> *mut AnyObject =
        input_view_valid_attributes;
    let attr_sub: unsafe extern "C-unwind" fn(
        *mut AnyObject,
        Sel,
        ObjcRange,
        *mut ObjcRange,
    ) -> *mut AnyObject = input_view_attributed_substring;
    let char_idx: extern "C-unwind" fn(*mut AnyObject, Sel, NSPoint) -> usize =
        input_view_character_index_for_point;
    let first_rect: unsafe extern "C-unwind" fn(
        *mut AnyObject,
        Sel,
        ObjcRange,
        *mut ObjcRange,
    ) -> NSRect = input_view_first_rect;
    let set_marked: unsafe extern "C-unwind" fn(
        *mut AnyObject,
        Sel,
        *mut AnyObject,
        ObjcRange,
        ObjcRange,
    ) = input_view_set_marked_text;
    let unmark: extern "C-unwind" fn(*mut AnyObject, Sel) = input_view_unmark_text;
    let insert_text: unsafe extern "C-unwind" fn(*mut AnyObject, Sel, *mut AnyObject, ObjcRange) =
        input_view_insert_text;
    let do_cmd: extern "C-unwind" fn(*mut AnyObject, Sel, Sel) = input_view_do_command;
    let key_down: unsafe extern "C-unwind" fn(*mut AnyObject, Sel, *mut NSEvent) =
        input_view_key_down;
    // SAFETY: signature matches `-[NSResponder acceptsFirstResponder]`.
    unsafe { builder.add_method(sel!(acceptsFirstResponder), accepts_fr) };
    // SAFETY: signature matches `-[NSResponder touchBar]`.
    unsafe { builder.add_method(sel!(touchBar), touch_bar) };
    // SAFETY: signature matches `-[NSTextInputClient hasMarkedText]`.
    unsafe { builder.add_method(sel!(hasMarkedText), has_marked) };
    // SAFETY: signature matches `-[NSTextInputClient markedRange]`.
    unsafe { builder.add_method(sel!(markedRange), marked_range) };
    // SAFETY: signature matches `-[NSTextInputClient selectedRange]`.
    unsafe { builder.add_method(sel!(selectedRange), selected_range) };
    // SAFETY: signature matches `-[NSTextInputClient validAttributesForMarkedText]`.
    unsafe { builder.add_method(sel!(validAttributesForMarkedText), valid_attrs) };
    let attr_sel = sel!(attributedSubstringForProposedRange:actualRange:);
    // SAFETY: signature matches `-[NSTextInputClient attributedSubstringForProposedRange:actualRange:]`.
    unsafe { builder.add_method(attr_sel, attr_sub) };
    // SAFETY: signature matches `-[NSTextInputClient characterIndexForPoint:]`.
    unsafe { builder.add_method(sel!(characterIndexForPoint:), char_idx) };
    // SAFETY: signature matches `-[NSTextInputClient firstRectForCharacterRange:actualRange:]`.
    unsafe { builder.add_method(sel!(firstRectForCharacterRange:actualRange:), first_rect) };
    let marked_sel = sel!(setMarkedText:selectedRange:replacementRange:);
    // SAFETY: signature matches `-[NSTextInputClient setMarkedText:selectedRange:replacementRange:]`.
    unsafe { builder.add_method(marked_sel, set_marked) };
    // SAFETY: signature matches `-[NSTextInputClient unmarkText]`.
    unsafe { builder.add_method(sel!(unmarkText), unmark) };
    // SAFETY: signature matches `-[NSTextInputClient insertText:replacementRange:]`.
    unsafe { builder.add_method(sel!(insertText:replacementRange:), insert_text) };
    // SAFETY: signature matches `-[NSTextInputClient doCommandBySelector:]`.
    unsafe { builder.add_method(sel!(doCommandBySelector:), do_cmd) };
    // SAFETY: signature matches `-[NSResponder keyDown:]`.
    unsafe { builder.add_method(sel!(keyDown:), key_down) };
    let cls = builder.register();
    let _ = COMPOSER_VIEW_CLASS.set(cls);
    Some(cls)
}

fn discard_input_context_marked_text(view: &NSView) {
    // SAFETY: `view` is a live `HaruComposerInputView` queried on the main thread.
    let input_context: Option<Retained<AnyObject>> = unsafe { msg_send![view, inputContext] };
    if let Some(ctx) = input_context {
        // SAFETY: `NSTextInputContext` implements `-discardMarkedText`.
        let _: () = unsafe { msg_send![&ctx, discardMarkedText] };
    }
}

/// Non-activating `NSPanel` hosting `NSTextInputClient` keyboard and IME input for `ComposerBar`
/// while keeping the user's foreground application active.
pub struct ComposerInputPanel {
    panel: Retained<NSWindow>,
    view: Retained<NSView>,
    active: bool,
    last_rect: Option<Rect>,
    last_level: OverlayLevel,
    _marker: MainThreadMarker,
}

impl std::fmt::Debug for ComposerInputPanel {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ComposerInputPanel")
            .field("active", &self.active)
            .field("last_rect", &self.last_rect)
            .field("last_level", &self.last_level)
            .finish_non_exhaustive()
    }
}

impl ComposerInputPanel {
    /// Creates a borderless transparent non-activating `NSPanel` on the main thread.
    ///
    /// Returns `None` when called off the main thread or if AppKit fails to allocate the panel.
    #[must_use]
    pub fn new<F>(callback: F) -> Option<Self>
    where
        F: Fn(ComposerInputEvent) + 'static,
    {
        let marker = MainThreadMarker::new()?;
        if INPUT_OWNER.with(|slot| slot.borrow().is_some()) {
            return None;
        }
        let panel_cls = composer_panel_class()?;
        let view_cls = composer_view_class()?;
        let initial_rect = NSRect::new(
            NSPoint::new(0.0, 0.0),
            objc2_foundation::NSSize::new(2.0, 40.0),
        );

        // SAFETY: `panel_cls` is a registered `NSPanel` subclass allocated on the main thread.
        let panel_alloc: *mut AnyObject = unsafe { msg_send![panel_cls, alloc] };
        if panel_alloc.is_null() {
            return None;
        }
        // SAFETY: `panel_alloc` is freshly allocated and initialized with standard `NSWindow` args.
        let panel_raw: *mut NSWindow = unsafe {
            msg_send![
                panel_alloc,
                initWithContentRect: initial_rect,
                styleMask: NS_WINDOW_STYLE_MASK_NONACTIVATING_PANEL,
                backing: NS_BACKING_STORE_BUFFERED,
                defer: Bool::NO,
            ]
        };
        // SAFETY: `initWithContentRect:styleMask:backing:defer:` returns an owning +1 reference
        // (or null on failure).
        let panel = unsafe { Retained::from_raw(panel_raw) }?;

        // SAFETY: `view_cls` is a registered `NSView` subclass allocated on the main thread.
        let view_alloc: *mut AnyObject = unsafe { msg_send![view_cls, alloc] };
        if view_alloc.is_null() {
            return None;
        }
        // SAFETY: `view_alloc` is freshly allocated and initialized with `initWithFrame:`.
        let view_raw: *mut NSView = unsafe { msg_send![view_alloc, initWithFrame: initial_rect] };
        // SAFETY: `initWithFrame:` returns an owning +1 reference (or null on failure).
        let view = unsafe { Retained::from_raw(view_raw) }?;

        // SAFETY: `NSWindow` implements `-setReleasedWhenClosed:`.
        let _: () = unsafe { msg_send![&*panel, setReleasedWhenClosed: Bool::NO] };
        // SAFETY: `NSPanel` implements `-setFloatingPanel:`.
        let _: () = unsafe { msg_send![&*panel, setFloatingPanel: Bool::YES] };
        // SAFETY: `NSPanel` implements `-setBecomesKeyOnlyIfNeeded:`.
        let _: () = unsafe { msg_send![&*panel, setBecomesKeyOnlyIfNeeded: Bool::NO] };
        panel.setHidesOnDeactivate(false);
        panel.setLevel(NSFloatingWindowLevel);
        panel.setCollectionBehavior(
            NSWindowCollectionBehavior::CanJoinAllSpaces
                | NSWindowCollectionBehavior::Stationary
                | NSWindowCollectionBehavior::FullScreenAuxiliary
                | NSWindowCollectionBehavior::IgnoresCycle,
        );
        panel.setOpaque(false);
        panel.setBackgroundColor(Some(&NSColor::clearColor()));
        panel.setHasShadow(false);
        panel.setIgnoresMouseEvents(true);
        panel.setContentView(Some(&view));

        INPUT_OWNER.with(|slot| {
            *slot.borrow_mut() = Some(InputOwner {
                panel_addr: ptr::from_ref(&*panel) as usize,
                view_addr: ptr::from_ref(&*view) as usize,
                callback: Rc::new(callback),
            });
        });
        clear_marked_text_state();

        Some(Self {
            panel,
            view,
            active: false,
            last_rect: None,
            last_level: OverlayLevel::FloatingAvatar,
            _marker: marker,
        })
    }

    /// Synchronizes panel visibility, caret frame, stacking level, and non-activating key focus.
    pub fn sync(&mut self, caret_rect: Option<Rect>, level: OverlayLevel, request_key: bool) {
        let Some(rect) = caret_rect else {
            if self.active {
                self.active = false;
                clear_marked_text_state();
                discard_input_context_marked_text(&self.view);
                let _guard = SuppressResignGuard::new();
                self.panel.orderOut(None);
            }
            return;
        };

        if self.last_level != level {
            self.panel.setLevel(overlay_window_level(level));
            self.last_level = level;
        }
        if self.last_rect != Some(rect) {
            let frame = screen::top_left_to_appkit_rect(rect, screen::primary_screen_height());
            self.panel.setFrame_display(frame, false);
            self.last_rect = Some(rect);
        }

        if request_key && (!self.active || !self.panel.isKeyWindow()) {
            clear_marked_text_state();
            discard_input_context_marked_text(&self.view);
            let _ = self.panel.makeFirstResponder(Some(&self.view));
            self.panel.makeKeyAndOrderFront(None);
            self.active = true;
        }
    }
}

impl Drop for ComposerInputPanel {
    fn drop(&mut self) {
        let view_addr = ptr::from_ref(&*self.view) as usize;
        let removed = INPUT_OWNER.with(|slot| {
            let mut borrow = slot.borrow_mut();
            if borrow
                .as_ref()
                .is_some_and(|owner| owner.view_addr == view_addr)
            {
                borrow.take()
            } else {
                None
            }
        });
        if removed.is_some() {
            clear_marked_text_state();
            discard_input_context_marked_text(&self.view);
        }
        drop(removed);
        let _guard = SuppressResignGuard::new();
        self.panel.orderOut(None);
    }
}

fn extract_objc_string(obj: *mut AnyObject) -> Option<String> {
    if obj.is_null() {
        return None;
    }
    // SAFETY: `obj` is verified non-null immediately above.
    let obj_ref = unsafe { &*obj };
    let string_sel = sel!(string);
    // SAFETY: `obj_ref` is a live Objective-C object queried for `-string`.
    let is_attr: Bool = unsafe { msg_send![obj_ref, respondsToSelector: string_sel] };
    let ns_str: *mut AnyObject = if is_attr.as_bool() {
        // SAFETY: `respondsToSelector:` confirmed `obj_ref` responds to `-string`.
        unsafe { msg_send![obj_ref, string] }
    } else {
        obj
    };
    if ns_str.is_null() {
        return None;
    }
    // SAFETY: `ns_str` is verified non-null immediately above.
    let candidate = unsafe { &*ns_str };
    if !is_object_kind_of_class(candidate, NSString::class()) {
        return None;
    }
    // SAFETY: `is_object_kind_of_class` verified `ns_str` is an `NSString` instance.
    let text = unsafe { &*ns_str.cast::<NSString>() };
    Some(text.to_string())
}

/// Translates an `NSEvent` into a [`PointerEvent`] in top-left logical coordinates using the
/// originating event location and monitor provenance.
fn translate_event(event: &NSEvent, from_local_monitor: bool) -> Option<PointerEvent> {
    let kind = match event.r#type() {
        NSEventType::MouseMoved => PointerEventKind::Moved,
        NSEventType::LeftMouseDown => PointerEventKind::LeftMouseDown,
        NSEventType::LeftMouseDragged => PointerEventKind::LeftMouseDragged,
        NSEventType::LeftMouseUp => PointerEventKind::LeftMouseUp,
        NSEventType::RightMouseDown => PointerEventKind::RightMouseDown,
        NSEventType::OtherMouseDown => PointerEventKind::OtherMouseDown,
        _ => return None,
    };
    let primary_height = screen::primary_screen_height();
    let event_loc = event.locationInWindow();
    // SAFETY: `event` is a live `NSEvent` querying its optional owning `NSWindow`.
    let event_window: Option<Retained<NSWindow>> = unsafe { msg_send![event, window] };
    let (location, is_local) = event_window.map_or_else(
        || (Point::new(event_loc.x, primary_height - event_loc.y), false),
        |window| {
            let screen_pt = window
                .convertRectToScreen(NSRect::new(event_loc, objc2_foundation::NSSize::ZERO))
                .origin;
            (
                Point::new(screen_pt.x, primary_height - screen_pt.y),
                from_local_monitor,
            )
        },
    );
    Some(PointerEvent {
        kind,
        location,
        is_local,
    })
}

#[cfg(test)]
mod tests {
    use std::ffi::c_void;

    use objc2::define_class;
    use objc2_foundation::{NSObject, NSSize, ns_string};

    use super::*;

    define_class!(
        #[unsafe(super(NSObject))]
        #[name = "HaruKvoTestBase"]
        struct KvoTestBase;

        impl KvoTestBase {
            #[unsafe(method(constrainFrameRect:toScreen:))]
            fn constrain_frame_rect(
                &self,
                mut frame_rect: NSRect,
                _screen: Option<&AnyObject>,
            ) -> NSRect {
                frame_rect.origin.y -= 33.0;
                frame_rect
            }

            #[unsafe(method(canBecomeKeyWindow))]
            fn can_become_key_window(&self) -> Bool {
                Bool::YES
            }

            #[unsafe(method(canBecomeMainWindow))]
            fn can_become_main_window(&self) -> Bool {
                Bool::YES
            }

            #[unsafe(method(theme))]
            fn theme(&self) -> i32 {
                0
            }

            #[unsafe(method(setTheme:))]
            fn set_theme(&self, _value: i32) {}
        }
    );

    define_class!(
        #[unsafe(super(KvoTestBase, NSObject))]
        #[name = "HaruKvoTestChild"]
        struct KvoTestChild;
    );

    define_class!(
        #[unsafe(super(NSObject))]
        #[name = "HaruKvoTestObserver"]
        struct KvoTestObserver;

        impl KvoTestObserver {
            #[unsafe(method(observeValueForKeyPath:ofObject:change:context:))]
            fn observe_value(
                &self,
                _key_path: Option<&NSString>,
                _object: Option<&AnyObject>,
                _change: Option<&AnyObject>,
                _context: *mut c_void,
            ) {
            }
        }
    );

    #[test]
    fn non_activating_hooks_apply_to_kvo_swizzled_window_subclass() {
        let full_rect = NSRect::new(NSPoint::new(0.0, 76.0), NSSize::new(1512.0, 906.0));
        // SAFETY: `KvoTestBase`, `KvoTestChild`, and `KvoTestObserver` inherit `NSObject`'s `-init`.
        let base: Retained<KvoTestBase> = unsafe { msg_send![KvoTestBase::alloc(), init] };
        // SAFETY: `KvoTestChild` inherits `NSObject`'s `-init`.
        let child: Retained<KvoTestChild> = unsafe { msg_send![KvoTestChild::alloc(), init] };
        // SAFETY: `KvoTestObserver` inherits `NSObject`'s `-init`.
        let observer: Retained<KvoTestObserver> =
            unsafe { msg_send![KvoTestObserver::alloc(), init] };
        let key_path = ns_string!("theme");
        // SAFETY: `observer` implements `observeValueForKeyPath:ofObject:change:context:` and is
        // removed before either object drops.
        unsafe {
            let _: () = msg_send![
                &*child,
                addObserver: &*observer,
                forKeyPath: key_path,
                options: 0_usize,
                context: ptr::null_mut::<c_void>(),
            ];
        }
        // KVO replaces the instance `isa` with `NSKVONotifying_HaruKvoTestChild`.
        assert!(
            !ptr::eq(child.class(), KvoTestChild::class()),
            "KVO observer must swizzle the instance isa away from KvoTestChild"
        );
        assert!(
            !install_non_activating_hooks_on_class(
                &base,
                KvoTestBase::class(),
                KvoTestBase::class()
            ),
            "base class guard must refuse patching KvoTestBase"
        );
        // SAFETY: `constrainFrameRect:toScreen:` is declared on `KvoTestBase` and inherited here.
        let initial_child: NSRect = unsafe {
            msg_send![
                &*child,
                constrainFrameRect: full_rect,
                toScreen: ptr::null::<AnyObject>(),
            ]
        };
        assert!(
            (initial_child.origin.y - (full_rect.origin.y - 33.0)).abs() < f64::EPSILON,
            "child must inherit -33pt clamping before hook installation, got {initial_child:?}"
        );
        assert!(
            install_non_activating_hooks_on_class(
                &child,
                KvoTestChild::class(),
                KvoTestBase::class()
            ),
            "hooks must match KVO-swizzled subclass via isKindOfClass:"
        );
        // SAFETY: `constrainFrameRect:toScreen:` was replaced on `KvoTestChild` with matching ABI.
        let hooked_child: NSRect = unsafe {
            msg_send![
                &*child,
                constrainFrameRect: full_rect,
                toScreen: ptr::null::<AnyObject>(),
            ]
        };
        assert!(
            (hooked_child.origin.x - full_rect.origin.x).abs() < f64::EPSILON
                && (hooked_child.origin.y - full_rect.origin.y).abs() < f64::EPSILON
                && (hooked_child.size.width - full_rect.size.width).abs() < f64::EPSILON
                && (hooked_child.size.height - full_rect.size.height).abs() < f64::EPSILON,
            "KVO-swizzled child must keep unconstrained rect {full_rect:?}, got {hooked_child:?}"
        );
        // SAFETY: `canBecomeKeyWindow` and `canBecomeMainWindow` were replaced on `KvoTestChild`.
        let child_key: Bool = unsafe { msg_send![&*child, canBecomeKeyWindow] };
        // SAFETY: `canBecomeMainWindow` matches the replaced `Bool` signature.
        let child_main: Bool = unsafe { msg_send![&*child, canBecomeMainWindow] };
        assert!(
            !child_key.as_bool(),
            "KVO-swizzled child must not become key"
        );
        assert!(
            !child_main.as_bool(),
            "KVO-swizzled child must not become main"
        );
        // SAFETY: `constrainFrameRect:toScreen:` remains intact on `KvoTestBase`.
        let base_after: NSRect = unsafe {
            msg_send![
                &*base,
                constrainFrameRect: full_rect,
                toScreen: ptr::null::<AnyObject>(),
            ]
        };
        assert!(
            (base_after.origin.y - (full_rect.origin.y - 33.0)).abs() < f64::EPSILON,
            "patching KvoTestChild must leave KvoTestBase untouched, got {base_after:?}"
        );
        // SAFETY: `canBecomeKeyWindow` and `canBecomeMainWindow` remain intact on `KvoTestBase`.
        let base_key: Bool = unsafe { msg_send![&*base, canBecomeKeyWindow] };
        // SAFETY: `canBecomeMainWindow` remains intact on `KvoTestBase`.
        let base_main: Bool = unsafe { msg_send![&*base, canBecomeMainWindow] };
        assert!(
            base_key.as_bool(),
            "patching KvoTestChild must leave KvoTestBase key behavior"
        );
        assert!(
            base_main.as_bool(),
            "patching KvoTestChild must leave KvoTestBase main behavior"
        );
        // SAFETY: matches the earlier `addObserver:forKeyPath:options:context:` call.
        let _: () = unsafe { msg_send![&*child, removeObserver: &*observer, forKeyPath: key_path] };
    }

    #[test]
    fn marked_text_state_commits_on_unmark_and_clears_before_discard() {
        set_marked_text_state("你好\n\x07world");
        assert_eq!(
            INPUT_MARKED_UTF16_LEN.get(),
            "你好\n\x07world".encode_utf16().count()
        );
        let confirmed = take_marked_text_state();
        assert_eq!(sanitize_committed_text(&confirmed), "你好 world");
        assert_eq!(INPUT_MARKED_UTF16_LEN.get(), 0);
        assert_eq!(take_marked_text_state(), "");

        // Clearing on insertText or teardown prevents a subsequent unmarkText from committing.
        set_marked_text_state("zhong");
        clear_marked_text_state();
        assert_eq!(INPUT_MARKED_UTF16_LEN.get(), 0);
        assert_eq!(take_marked_text_state(), "");
    }

    #[test]
    fn infer_resize_gravity_anchors_stationary_edges_and_flips_for_layer_coords() {
        let rect =
            |x: f64, y: f64, w: f64, h: f64| NSRect::new(NSPoint::new(x, y), NSSize::new(w, h));

        // Top-centered composer expand and retract on a Y=33 window.
        assert_eq!(
            infer_resize_gravity(
                rect(961.0, 893.0, 96.0, 72.0),
                rect(831.0, 893.0, 356.0, 72.0)
            ),
            (VisualX::Center, VisualY::Top)
        );
        assert_eq!(
            infer_resize_gravity(
                rect(831.0, 893.0, 356.0, 72.0),
                rect(961.0, 893.0, 96.0, 72.0)
            ),
            (VisualX::Center, VisualY::Top)
        );

        // Production NotchHost envelopes share the top screen edge (AppKit top = 982pt).
        assert_eq!(
            infer_resize_gravity(
                rect(708.0, 924.0, 96.0, 58.0),
                rect(586.0, 470.0, 340.0, 512.0)
            ),
            (VisualX::Center, VisualY::Top)
        );
        assert_eq!(
            infer_resize_gravity(
                rect(586.0, 470.0, 340.0, 512.0),
                rect(708.0, 924.0, 96.0, 58.0)
            ),
            (VisualX::Center, VisualY::Top)
        );

        // Bottom-anchored popover near display bottom keeps origin.y fixed.
        assert_eq!(
            infer_resize_gravity(
                rect(700.0, 120.0, 96.0, 72.0),
                rect(570.0, 120.0, 356.0, 260.0)
            ),
            (VisualX::Center, VisualY::Bottom)
        );

        // Left-clamped and right-clamped asymmetric resizes keep the clamped edge stationary.
        assert_eq!(
            infer_resize_gravity(
                rect(12.0, 893.0, 96.0, 72.0),
                rect(12.0, 893.0, 356.0, 72.0)
            ),
            (VisualX::Left, VisualY::Top)
        );
        assert_eq!(
            infer_resize_gravity(
                rect(1404.0, 893.0, 96.0, 72.0),
                rect(1144.0, 893.0, 356.0, 72.0)
            ),
            (VisualX::Right, VisualY::Top)
        );

        assert_eq!(
            gravity_name(VisualX::Center, VisualY::Top, false),
            ns_string!("top")
        );
        assert_eq!(
            gravity_name(VisualX::Center, VisualY::Top, true),
            ns_string!("bottom")
        );
        assert_eq!(
            gravity_name(VisualX::Left, VisualY::Bottom, false),
            ns_string!("bottomLeft")
        );
        assert_eq!(
            gravity_name(VisualX::Left, VisualY::Bottom, true),
            ns_string!("topLeft")
        );
        assert_eq!(
            gravity_name(VisualX::Right, VisualY::Center, true),
            ns_string!("right")
        );
    }
}
