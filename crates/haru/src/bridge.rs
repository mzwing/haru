//! Native integration bridge connecting `haru-core`, `haru-platform`, `haru-acp`, and Dioxus UI.

use std::cell::RefCell;
use std::collections::VecDeque;
use std::path::{self, Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::time::{Duration, Instant};
use std::{fs, io, mem, process, task, thread};

use anyrender::WindowRenderer as _;
use blitz_shell::{BlitzApplication, BlitzShellEvent, ControlFlow, EventLoop, View, WindowConfig};
use dioxus::document::{Document, NoOpDocument};
use dioxus::history::MemoryHistory;
use dioxus::prelude::*;
use dioxus_native::{DioxusDocument, DocumentConfig, LogicalSize, WindowAttributes};
use haru_acp::{
    AcpCommand, AcpEvent, AcpHandle, AgentSpec, AnchorTarget, McpServerSpec, OperationPhase,
    PromptFrame, SessionCacheSnapshot, spawn_acp_runtime,
};
use haru_core::{
    AgentProfile, Catalog, HaruConfig, InteractionConfig, McpServerConfig, State, VisitKind,
    config_file_path, discover_installed_agents, state_file_path,
};
#[cfg(target_os = "macos")]
use haru_platform::find_dock_candidate;
use haru_platform::{
    AnchorTrackUpdate, CaptureQuality, CapturedFrame, OcclusionState, OverlayLevel,
    PlatformBackend, Point, WarmFrameCache, WindowAnchor, WindowId, default_backend,
    evaluate_anchored_window,
};
use jiff::ZonedDateTime;
use raw_window_handle::HasWindowHandle;
use tokio::sync::mpsc as tokio_mpsc;
use winit::application::ApplicationHandler;
use winit::dpi::LogicalPosition;
use winit::event::{ElementState, StartCause, WindowEvent};
use winit::event_loop::{ActiveEventLoop, EventLoopProxy};
use winit::keyboard::{Key, NamedKey};
#[cfg(target_os = "macos")]
use winit::platform::macos::{EventLoopBuilderExtMacOS as _, WindowAttributesExtMacOS as _};
use winit::window::{Theme, WindowId as WinitWindowId, WindowLevel};

use crate::physics::{
    CompanionMachine, NotchGeometry, NotchHostMachine, NotchHostMode, PerchUiState, PinchOffSpawn,
    Point2, Rect2, Spring1D, SpringParams, StageMode,
};
use crate::renderer::{CatPaintParams, HaruWindowRenderer};
use crate::ui::{
    AgentOptionVm, CacheTelemetryVm, ComposerVm, ControlId, HaruApp, HaruViewModel, ListGroup,
    LocaleCopy, LocalePrefVm, MotionPrefVm, NotchPopoverTab, PanelAnimVm, PermissionChoiceVm,
    PermissionPromptVm, ReplyCardVm, SettingsVm, StatusMenuVm, ThemeMode, UiLocale, VisionMode,
    WindowRole, build_system_font_context, empty_shared_str, list_row_offset_y,
    visible_composer_window,
};

const ANIMATION_FRAME_INTERVAL: Duration = Duration::from_millis(8);
const WORKING_ORBIT_FRAME_INTERVAL: Duration = Duration::from_millis(33);
const PERCH_POLL_INTERVAL: Duration = Duration::from_millis(100);
const PERCH_IDLE_POLL_INTERVAL: Duration = Duration::from_millis(500);
const STABLE_ANCHOR_POLLS_BEFORE_BACKOFF: u32 = 5;
const PERMISSION_HOLD_DURATION: Duration = Duration::from_millis(300);
const POPOVER_FOCUS_GRACE: Duration = Duration::from_millis(150);
const HAPPY_EYES_DURATION_SECS: f64 = 1.25;
const COMPLETION_HAPPY_DURATION_SECS: f64 = 2.2;
const PERCH_DRAG_HYSTERESIS_PT: f64 = 5.0;
const MIN_DOCK_PULL_DRAG_DT_SECS: f64 = 0.05;
const GAZE_REDRAW_DELTA: f64 = 0.03;

#[derive(Debug, Clone, Copy, Default)]
struct Dirty {
    notch: bool,
    avatar: bool,
}

impl Dirty {
    const AVATAR: Self = Self {
        notch: false,
        avatar: true,
    };
    const BOTH: Self = Self {
        notch: true,
        avatar: true,
    };
    const NONE: Self = Self {
        notch: false,
        avatar: false,
    };
    const NOTCH: Self = Self {
        notch: true,
        avatar: false,
    };

    const fn or(self, other: Self) -> Self {
        Self {
            notch: self.notch || other.notch,
            avatar: self.avatar || other.avatar,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ReactionTarget {
    NotchHost,
    Avatar,
}

#[derive(Debug, Clone)]
enum UiAction {
    CycleVision,
    DismissReply,
    SelectPermission {
        request_id: u64,
        option_id: String,
    },
    SelectAgent(String),
    Feed(ReactionTarget),
    ReturnNotch,
    RecallAvatar,
    ResetSession,
    OpenSettings,
    SelectPopoverTab(NotchPopoverTab),
    ClosePopover,
    SetVision(VisionMode),
    SetDetachDistance(f64),
    SetMotionPref(MotionPrefVm),
    SetLocalePref(LocalePrefVm),
    OpenConfigFile,
    ReloadConfig,
    PressControl(Option<ControlId>),
    HoverRow {
        group: ListGroup,
        index: Option<usize>,
    },
    Quit,
}

#[derive(Debug)]
struct WarmFramePayload {
    epoch: u64,
    quality: CaptureQuality,
    frame: CapturedFrame,
}

#[derive(Debug)]
struct CaptureResult {
    epoch: u64,
    target: AnchorTarget,
    prompt: String,
    frame: Option<PromptFrame>,
    visual_tile_threshold: f32,
    error: Option<String>,
}

#[derive(Debug)]
enum WakeEvent {
    AcpAvailable,
    WarmFrameReady(Arc<Mutex<Option<WarmFramePayload>>>),
    CaptureReady(Arc<Mutex<Option<CaptureResult>>>),
    #[cfg(target_os = "macos")]
    PointerFlush,
    #[cfg(target_os = "macos")]
    ComposerInput(haru_platform::macos::ComposerInputEvent),
    Action(UiAction),
}

struct CaptureSubmitJob {
    epoch: u64,
    window_id: WindowId,
    quality: CaptureQuality,
    target: AnchorTarget,
    prompt: String,
    force_hd: bool,
    visual_tile_threshold: f32,
}

#[derive(Default)]
struct CaptureQueueState {
    warm: Option<(u64, WindowId, CaptureQuality)>,
    submits: VecDeque<CaptureSubmitJob>,
    stop: bool,
}

#[derive(Clone)]
struct CaptureQueue {
    shared: Arc<(Mutex<CaptureQueueState>, Condvar)>,
}

impl CaptureQueue {
    fn new() -> Self {
        Self {
            shared: Arc::new((Mutex::new(CaptureQueueState::default()), Condvar::new())),
        }
    }

    fn set_warm(&self, epoch: u64, window_id: WindowId, quality: CaptureQuality) {
        let (lock, condvar) = &*self.shared;
        let mut guard = lock.lock().unwrap_or_else(PoisonError::into_inner);
        guard.warm = Some((epoch, window_id, quality));
        drop(guard);
        condvar.notify_one();
    }

    fn clear_warm(&self) {
        let (lock, _condvar) = &*self.shared;
        let mut guard = lock.lock().unwrap_or_else(PoisonError::into_inner);
        guard.warm = None;
    }

    fn push_submit(&self, job: CaptureSubmitJob) {
        let (lock, condvar) = &*self.shared;
        let mut guard = lock.lock().unwrap_or_else(PoisonError::into_inner);
        guard.submits.push_back(job);
        drop(guard);
        condvar.notify_one();
    }

    fn stop(&self) {
        let (lock, condvar) = &*self.shared;
        let mut guard = lock.lock().unwrap_or_else(PoisonError::into_inner);
        guard.stop = true;
        guard.warm = None;
        guard.submits.clear();
        drop(guard);
        condvar.notify_all();
    }
}

#[derive(Clone)]
struct UiActionSink {
    proxy: EventLoopProxy<BlitzShellEvent>,
}

impl UiActionSink {
    fn emit(&self, action: UiAction) {
        drop(
            self.proxy
                .send_event(BlitzShellEvent::embedder_event(WakeEvent::Action(action))),
        );
    }
}

#[derive(Clone)]
struct VmSignalSlot(Rc<RefCell<Option<Signal<HaruViewModel>>>>);

/// Launches the standalone spatial Haru desktop companion with live platform and ACP wiring.
pub fn run(config_path: Option<&Path>) {
    let backend = default_backend();
    let event_loop = create_non_activating_event_loop();
    let proxy = event_loop.create_proxy();

    let (acp_tx, acp_rx) = tokio_mpsc::unbounded_channel();
    let state_path = state_file_path();
    let state_dir = state_path
        .as_deref()
        .and_then(Path::parent)
        .map(Path::to_path_buf);
    let acp = spawn_acp_runtime(state_dir, acp_tx);
    let acp_wake_pending = Arc::new(AtomicBool::new(false));
    let (bridge_tx, bridge_rx) = tokio_mpsc::unbounded_channel();
    let wake_handle = spawn_acp_forwarder(
        acp_rx,
        bridge_tx,
        proxy.clone(),
        Arc::clone(&acp_wake_pending),
    );

    let capture_queue = CaptureQueue::new();
    let capture_handle =
        spawn_capture_worker(Arc::clone(&backend), capture_queue.clone(), proxy.clone());
    let mut bridge = BridgeState::new(
        config_path,
        backend,
        acp,
        bridge_rx,
        capture_queue.clone(),
        state_path,
    );
    bridge.capture_worker_available = capture_handle.is_some();
    bridge.acp_available = wake_handle.is_some();
    if wake_handle.is_none() {
        eprintln!("haru: failed to spawn ACP event forwarder thread");
    }
    bridge.configure_initial_agent();

    let font_ctx = build_system_font_context(bridge.backend.as_ref());

    let notch_attrs =
        overlay_window_attributes("Haru Notch", bridge.notch_host.stage_envelope(), false);
    let notch_vm_slot = VmSignalSlot(Rc::new(RefCell::new(None)));
    let notch_window = build_window_config(
        notch_attrs,
        bridge.build_notch_view_model(),
        Arc::clone(&bridge.notch_paint_params),
        proxy.clone(),
        notch_vm_slot.clone(),
        ReactionTarget::NotchHost,
        font_ctx.clone(),
    );

    let avatar_attrs = overlay_window_attributes("Haru", bridge.avatar.stage_envelope(), false);
    let avatar_vm_slot = VmSignalSlot(Rc::new(RefCell::new(None)));
    let avatar_window = build_window_config(
        avatar_attrs,
        bridge.build_avatar_view_model(),
        Arc::clone(&bridge.avatar_paint_params),
        proxy.clone(),
        avatar_vm_slot.clone(),
        ReactionTarget::Avatar,
        font_ctx,
    );

    let mut app = HaruApplication {
        pending_notch_window: Some(notch_window),
        pending_avatar_window: Some(avatar_window),
        inner: BlitzApplication::new(proxy.clone()),
        proxy,
        notch_vm_slot,
        avatar_vm_slot,
        bridge,
        acp_wake_pending,
        pending_actions: VecDeque::new(),
        modifiers_cmd_or_ctrl: false,
        #[cfg(target_os = "macos")]
        pointer_monitor: None,
        #[cfg(target_os = "macos")]
        pointer_queue: Arc::new(Mutex::new(VecDeque::new())),
        #[cfg(target_os = "macos")]
        pointer_wake_pending: Arc::new(AtomicBool::new(false)),
        #[cfg(target_os = "macos")]
        composer_input: None,
        notch_window_id: None,
        avatar_window_id: None,
    };

    drop(event_loop.run_app(&mut app));
    capture_queue.stop();
    app.bridge.acp.shutdown_and_join();
    drop(app);
    if let Some(handle) = capture_handle {
        drop(handle.join());
    }
    if let Some(handle) = wake_handle {
        drop(handle.join());
    }
}

fn create_non_activating_event_loop() -> EventLoop<BlitzShellEvent> {
    let mut builder = EventLoop::<BlitzShellEvent>::with_user_event();
    #[cfg(target_os = "macos")]
    builder.with_activate_ignoring_other_apps(false);
    let event_loop = builder
        .build()
        .expect("event loop creation must succeed on supported desktop hosts");
    event_loop.set_control_flow(ControlFlow::Wait);
    event_loop
}

fn overlay_window_attributes(title: &str, env: Rect2, visible: bool) -> WindowAttributes {
    let attrs = WindowAttributes::default()
        .with_title(title)
        .with_transparent(true)
        .with_decorations(false)
        .with_resizable(false)
        .with_visible(visible)
        .with_active(false)
        .with_window_level(WindowLevel::AlwaysOnTop)
        .with_inner_size(LogicalSize::new(env.width, env.height))
        .with_position(LogicalPosition::new(env.x, env.y));
    #[cfg(target_os = "macos")]
    let attrs = attrs.with_accepts_first_mouse(true);
    attrs
}

fn build_window_config(
    attrs: WindowAttributes,
    initial_vm: HaruViewModel,
    paint_params: Arc<Mutex<CatPaintParams>>,
    proxy: EventLoopProxy<BlitzShellEvent>,
    vm_slot: VmSignalSlot,
    reaction_target: ReactionTarget,
    font_ctx: blitz_dom::FontContext,
) -> WindowConfig<HaruWindowRenderer> {
    let mut vdom = VirtualDom::new(connected_haru_app);
    vdom.insert_any_root_context(Box::new(UiActionSink { proxy }));
    vdom.insert_any_root_context(Box::new(vm_slot));
    vdom.insert_any_root_context(Box::new(reaction_target));
    vdom.insert_any_root_context(Box::new(initial_vm));

    let doc = DioxusDocument::new(
        vdom,
        DocumentConfig {
            font_ctx: Some(font_ctx),
            navigation_provider: None,
            html_parser_provider: Some(Arc::new(blitz_html::HtmlProvider)),
            ..Default::default()
        },
    );
    let renderer = HaruWindowRenderer::with_cat_params(paint_params);
    WindowConfig::with_attributes(Box::new(doc), renderer, attrs)
}

fn spawn_acp_forwarder(
    mut rx: tokio_mpsc::UnboundedReceiver<AcpEvent>,
    tx: tokio_mpsc::UnboundedSender<AcpEvent>,
    proxy: EventLoopProxy<BlitzShellEvent>,
    wake_pending: Arc<AtomicBool>,
) -> Option<thread::JoinHandle<()>> {
    thread::Builder::new()
        .name("haru-acp-wake".to_owned())
        .spawn(move || {
            while let Some(event) = rx.blocking_recv() {
                if tx.send(event).is_err() {
                    break;
                }
                if !wake_pending.swap(true, Ordering::AcqRel)
                    && proxy
                        .send_event(BlitzShellEvent::embedder_event(WakeEvent::AcpAvailable))
                        .is_err()
                {
                    break;
                }
            }
        })
        .ok()
}

fn spawn_capture_worker(
    backend: Arc<dyn PlatformBackend>,
    queue: CaptureQueue,
    proxy: EventLoopProxy<BlitzShellEvent>,
) -> Option<thread::JoinHandle<()>> {
    thread::Builder::new()
        .name("haru-capture".to_owned())
        .spawn(move || {
            loop {
                let (lock, condvar) = &*queue.shared;
                let mut guard = lock.lock().unwrap_or_else(PoisonError::into_inner);
                while !guard.stop && guard.submits.is_empty() && guard.warm.is_none() {
                    guard = condvar.wait(guard).unwrap_or_else(PoisonError::into_inner);
                }
                if guard.stop {
                    break;
                }
                // Prioritize prompt submissions over speculative warm captures.
                let next_submit = guard.submits.pop_front();
                let next_warm = if next_submit.is_none() {
                    guard.warm.take()
                } else {
                    None
                };
                drop(guard);

                if let Some(job) = next_submit {
                    let (frame, error) = match backend.capture_window(job.window_id, job.quality) {
                        Ok(captured) => (
                            Some(PromptFrame {
                                dhash64: captured.fingerprint.dhash64,
                                tiles_16x16: captured.fingerprint.tiles_16x16,
                                png_bytes: captured.png_bytes,
                                force_hd: job.force_hd,
                            }),
                            None,
                        ),
                        Err(err) => (None, Some(err.to_string())),
                    };
                    let payload = Arc::new(Mutex::new(Some(CaptureResult {
                        epoch: job.epoch,
                        target: job.target,
                        prompt: job.prompt,
                        frame,
                        visual_tile_threshold: job.visual_tile_threshold,
                        error,
                    })));
                    if proxy
                        .send_event(BlitzShellEvent::embedder_event(WakeEvent::CaptureReady(
                            payload,
                        )))
                        .is_err()
                    {
                        break;
                    }
                } else if let Some((epoch, window_id, quality)) = next_warm
                    && let Ok(frame) = backend.capture_window(window_id, quality)
                {
                    let payload = Arc::new(Mutex::new(Some(WarmFramePayload {
                        epoch,
                        quality,
                        frame,
                    })));
                    if proxy
                        .send_event(BlitzShellEvent::embedder_event(WakeEvent::WarmFrameReady(
                            payload,
                        )))
                        .is_err()
                    {
                        break;
                    }
                }
            }
        })
        .ok()
}

#[derive(Clone)]
struct RootHandlers {
    cycle_vision: EventHandler<()>,
    dismiss_reply: EventHandler<()>,
    select_permission: EventHandler<(u64, String)>,
    select_agent: EventHandler<String>,
    feed: EventHandler<()>,
    return_notch: EventHandler<()>,
    recall_avatar: EventHandler<()>,
    reset_session: EventHandler<()>,
    open_settings: EventHandler<()>,
    select_popover_tab: EventHandler<NotchPopoverTab>,
    close_popover: EventHandler<()>,
    set_vision: EventHandler<VisionMode>,
    set_detach_distance: EventHandler<f64>,
    set_motion_pref: EventHandler<MotionPrefVm>,
    set_locale_pref: EventHandler<LocalePrefVm>,
    open_config: EventHandler<()>,
    reload_config: EventHandler<()>,
    press_control: EventHandler<Option<ControlId>>,
    hover_row: EventHandler<(ListGroup, Option<usize>)>,
    quit: EventHandler<()>,
}

impl RootHandlers {
    fn new(sink: UiActionSink, reaction_target: ReactionTarget) -> Self {
        let s_vision = sink.clone();
        let s_dismiss = sink.clone();
        let s_perm = sink.clone();
        let s_agent = sink.clone();
        let s_feed = sink.clone();
        let s_return = sink.clone();
        let s_recall = sink.clone();
        let s_reset = sink.clone();
        let s_open_settings = sink.clone();
        let s_tab = sink.clone();
        let s_close_pop = sink.clone();
        let s_set_vision = sink.clone();
        let s_detach = sink.clone();
        let s_motion = sink.clone();
        let s_locale = sink.clone();
        let s_open_cfg = sink.clone();
        let s_reload_cfg = sink.clone();
        let s_press = sink.clone();
        let s_hover = sink.clone();
        Self {
            cycle_vision: EventHandler::new(move |()| s_vision.emit(UiAction::CycleVision)),
            dismiss_reply: EventHandler::new(move |()| s_dismiss.emit(UiAction::DismissReply)),
            select_permission: EventHandler::new(move |(request_id, option_id)| {
                s_perm.emit(UiAction::SelectPermission {
                    request_id,
                    option_id,
                });
            }),
            select_agent: EventHandler::new(move |id| s_agent.emit(UiAction::SelectAgent(id))),
            feed: EventHandler::new(move |()| s_feed.emit(UiAction::Feed(reaction_target))),
            return_notch: EventHandler::new(move |()| s_return.emit(UiAction::ReturnNotch)),
            recall_avatar: EventHandler::new(move |()| s_recall.emit(UiAction::RecallAvatar)),
            reset_session: EventHandler::new(move |()| s_reset.emit(UiAction::ResetSession)),
            open_settings: EventHandler::new(move |()| {
                s_open_settings.emit(UiAction::OpenSettings);
            }),
            select_popover_tab: EventHandler::new(move |tab| {
                s_tab.emit(UiAction::SelectPopoverTab(tab));
            }),
            close_popover: EventHandler::new(move |()| s_close_pop.emit(UiAction::ClosePopover)),
            set_vision: EventHandler::new(move |mode| s_set_vision.emit(UiAction::SetVision(mode))),
            set_detach_distance: EventHandler::new(move |dist| {
                s_detach.emit(UiAction::SetDetachDistance(dist));
            }),
            set_motion_pref: EventHandler::new(move |pref| {
                s_motion.emit(UiAction::SetMotionPref(pref));
            }),
            set_locale_pref: EventHandler::new(move |pref| {
                s_locale.emit(UiAction::SetLocalePref(pref));
            }),
            open_config: EventHandler::new(move |()| s_open_cfg.emit(UiAction::OpenConfigFile)),
            reload_config: EventHandler::new(move |()| s_reload_cfg.emit(UiAction::ReloadConfig)),
            press_control: EventHandler::new(move |control| {
                s_press.emit(UiAction::PressControl(control));
            }),
            hover_row: EventHandler::new(move |(group, index)| {
                s_hover.emit(UiAction::HoverRow { group, index });
            }),
            quit: EventHandler::new(move |()| sink.emit(UiAction::Quit)),
        }
    }
}

fn connected_haru_app() -> Element {
    let sink = use_context::<UiActionSink>();
    let slot = use_context::<VmSignalSlot>();
    let reaction_target = use_context::<ReactionTarget>();
    let initial = use_context::<HaruViewModel>();
    let vm = use_signal(move || initial);
    slot.0.borrow_mut().replace(vm);

    // Allocate root handlers once so 60fps signal updates never accumulate callbacks.
    let handlers = use_hook(move || RootHandlers::new(sink, reaction_target));

    rsx! {
        HaruApp {
            vm: vm(),
            on_cycle_vision: handlers.cycle_vision,
            on_dismiss_reply: handlers.dismiss_reply,
            on_select_permission: handlers.select_permission,
            on_select_agent: handlers.select_agent,
            on_feed: handlers.feed,
            on_return_notch: handlers.return_notch,
            on_recall_avatar: handlers.recall_avatar,
            on_reset_session: handlers.reset_session,
            on_open_settings: handlers.open_settings,
            on_select_popover_tab: handlers.select_popover_tab,
            on_close_popover: handlers.close_popover,
            on_set_vision: handlers.set_vision,
            on_set_detach_distance: handlers.set_detach_distance,
            on_set_motion_pref: handlers.set_motion_pref,
            on_set_locale_pref: handlers.set_locale_pref,
            on_open_config: handlers.open_config,
            on_reload_config: handlers.reload_config,
            on_press_control: handlers.press_control,
            on_hover_row: handlers.hover_row,
            on_quit: handlers.quit,
        }
    }
}

struct HaruApplication {
    pending_notch_window: Option<WindowConfig<HaruWindowRenderer>>,
    pending_avatar_window: Option<WindowConfig<HaruWindowRenderer>>,
    inner: BlitzApplication<HaruWindowRenderer>,
    proxy: EventLoopProxy<BlitzShellEvent>,
    notch_vm_slot: VmSignalSlot,
    avatar_vm_slot: VmSignalSlot,
    bridge: BridgeState,
    acp_wake_pending: Arc<AtomicBool>,
    pending_actions: VecDeque<UiAction>,
    modifiers_cmd_or_ctrl: bool,
    #[cfg(target_os = "macos")]
    pointer_monitor: Option<haru_platform::macos::PointerMonitor>,
    #[cfg(target_os = "macos")]
    pointer_queue: Arc<Mutex<VecDeque<haru_platform::macos::PointerEvent>>>,
    #[cfg(target_os = "macos")]
    pointer_wake_pending: Arc<AtomicBool>,
    #[cfg(target_os = "macos")]
    composer_input: Option<haru_platform::macos::ComposerInputPanel>,
    notch_window_id: Option<WinitWindowId>,
    avatar_window_id: Option<WinitWindowId>,
}

impl HaruApplication {
    fn init_overlay_window(
        &mut self,
        config: WindowConfig<HaruWindowRenderer>,
        event_loop: &ActiveEventLoop,
        level: OverlayLevel,
    ) -> WinitWindowId {
        let mut view = View::init(config, event_loop, &self.proxy);
        let renderer = view.renderer.clone();
        renderer.set_scale_factor(view.window.scale_factor());
        let window_id = view.window_id();

        if let Ok(handle) = view.window.window_handle() {
            self.bridge.backend.configure_overlay_window(handle, level);
            if level == OverlayLevel::NotchHost
                && !self.bridge.backend.set_overlay_visible(handle, true)
            {
                view.window.set_visible(true);
            }
        }

        let window_for_hook = Arc::clone(&view.window);
        let backend_for_hook = Arc::clone(&self.bridge.backend);
        let high_level_for_hook = Arc::clone(&self.bridge.avatar_high_level);
        renderer.set_post_configure_hook(move || {
            if let Ok(handle) = window_for_hook.window_handle() {
                let active_level = if level == OverlayLevel::FloatingAvatar
                    && high_level_for_hook.load(Ordering::Acquire)
                {
                    OverlayLevel::NotchHost
                } else {
                    level
                };
                backend_for_hook.configure_overlay_window(handle, active_level);
            }
        });

        let doc = view.downcast_doc_mut::<DioxusDocument>();
        doc.vdom.in_scope(ScopeId::ROOT, || {
            let document: Rc<dyn Document> = Rc::new(NoOpDocument);
            provide_context(document);
        });
        let history: Rc<dyn History> = Rc::new(MemoryHistory::default());
        doc.vdom
            .in_scope(ScopeId::ROOT, move || provide_context(history));
        doc.initial_build();
        view.request_redraw();

        self.inner.windows.insert(window_id, view);
        window_id
    }

    fn sync_dirty(&mut self, dirty: Dirty) {
        if dirty.notch {
            self.sync_notch_window();
        }
        if dirty.avatar {
            self.sync_avatar_window();
        }
        if dirty.avatar || self.bridge.composer_focus_requested {
            self.sync_composer_focus();
        }
    }

    #[cfg(target_os = "macos")]
    fn sync_composer_focus(&mut self) {
        let request_key = mem::take(&mut self.bridge.composer_focus_requested);
        let caret = self.bridge.composer_caret_rect();
        let level = if self.bridge.avatar.needs_notch_window_level() {
            OverlayLevel::NotchHost
        } else {
            OverlayLevel::FloatingAvatar
        };
        if let Some(panel) = self.composer_input.as_mut() {
            panel.sync(caret, level, request_key);
        }
    }

    #[cfg(not(target_os = "macos"))]
    fn sync_composer_focus(&mut self) {
        if mem::take(&mut self.bridge.composer_focus_requested)
            && let Some(window_id) = self.avatar_window_id
            && let Some(view) = self.inner.windows.get(&window_id)
        {
            view.window.focus_window();
        }
    }

    fn handle_window_blurred(&mut self, window_id: WinitWindowId) {
        if Some(window_id) == self.notch_window_id
            && self.bridge.notch_host.popover_open()
            && self
                .bridge
                .panel_motion
                .popover_opened_at
                .is_none_or(|opened| opened.elapsed() >= POPOVER_FOCUS_GRACE)
        {
            self.bridge.close_notch_popover();
            self.sync_dirty(Dirty::NOTCH);
        } else if Some(window_id) == self.avatar_window_id
            && self.bridge.avatar.snapshot().menu_open
            && self
                .bridge
                .panel_motion
                .menu_opened_at
                .is_none_or(|opened| opened.elapsed() >= POPOVER_FOCUS_GRACE)
        {
            self.bridge.close_avatar_menu();
            self.sync_dirty(Dirty::AVATAR);
        }
        #[cfg(not(target_os = "macos"))]
        if Some(window_id) == self.avatar_window_id
            && self.bridge.avatar.perch_ui() == PerchUiState::ComposerOpen
            && !self.bridge.composer_focus_requested
        {
            self.bridge.restore_perch_ui();
            self.sync_dirty(Dirty::AVATAR);
        }
    }

    fn sync_notch_window(&mut self) {
        let Some(window_id) = self.notch_window_id else {
            return;
        };
        let Some(view) = self.inner.windows.get_mut(&window_id) else {
            return;
        };

        self.bridge.theme = match view.current_theme() {
            Theme::Dark => ThemeMode::Dark,
            Theme::Light => ThemeMode::Light,
        };
        self.bridge.sync_popover_hit_height();
        self.bridge.sync_notch_paint_params();
        let snap = self.bridge.notch_host.snapshot();
        self.bridge.last_notch_gaze = snap.gaze_offset;
        let vm = self.bridge.build_notch_view_model();

        #[cfg(target_os = "macos")]
        {
            let cursor_pt = Point2::new(self.bridge.last_pointer.x, self.bridge.last_pointer.y);
            let hit_test = self.bridge.pointer_down_on_notch
                || self.bridge.notch_host.contains_interactive_point(cursor_pt);
            if self.bridge.last_notch_hit_test != Some(hit_test) {
                drop(view.window.set_cursor_hittest(hit_test));
                self.bridge.last_notch_hit_test = Some(hit_test);
            }
        }

        let doc = view.downcast_doc_mut::<DioxusDocument>();
        if let Some(mut signal) = *self.notch_vm_slot.0.borrow() {
            doc.vdom.in_scope(ScopeId::ROOT, move || signal.set(vm));
        }
        poll_view_for_envelope(view, self.bridge.last_notch_envelope, snap.stage_envelope);
        apply_stage_envelope(
            view,
            self.bridge.backend.as_ref(),
            snap.stage_envelope,
            &mut self.bridge.last_notch_envelope,
        );
    }

    fn sync_avatar_window(&mut self) {
        let Some(window_id) = self.avatar_window_id else {
            return;
        };
        let Some(view) = self.inner.windows.get_mut(&window_id) else {
            return;
        };

        self.bridge.theme = match view.current_theme() {
            Theme::Dark => ThemeMode::Dark,
            Theme::Light => ThemeMode::Light,
        };
        self.bridge.sync_menu_hit_height();
        self.bridge.sync_reply_hit_height();
        self.bridge.sync_permission_hit_height();
        self.bridge.sync_avatar_paint_params();
        let snap = self.bridge.avatar.snapshot();
        self.bridge.last_avatar_gaze = snap.gaze_offset;
        let visible = snap.mode != StageMode::Hidden
            && !(snap.mode == StageMode::WindowPerch && snap.occluded);

        #[cfg(target_os = "macos")]
        {
            let cursor_pt = Point2::new(self.bridge.last_pointer.x, self.bridge.last_pointer.y);
            let hit_test = visible
                && (self.bridge.pointer_down_on_avatar
                    || self.bridge.avatar.contains_interactive_point(cursor_pt));
            if self.bridge.last_avatar_hit_test != Some(hit_test) {
                drop(view.window.set_cursor_hittest(hit_test));
                self.bridge.last_avatar_hit_test = Some(hit_test);
            }
        }

        if !visible {
            if self.bridge.last_avatar_visible != Some(false) {
                let handled_natively = view
                    .window
                    .window_handle()
                    .is_ok_and(|handle| self.bridge.backend.set_overlay_visible(handle, false));
                if !handled_natively {
                    view.window.set_visible(false);
                }
                self.bridge.last_avatar_visible = Some(false);
            }
            #[cfg(not(target_os = "macos"))]
            {
                self.bridge.last_ime_cursor_area = None;
            }
            return;
        }

        #[cfg(not(target_os = "macos"))]
        sync_avatar_ime_area(
            view,
            self.bridge.composer_caret_rect(),
            snap.stage_envelope,
            &mut self.bridge.last_ime_cursor_area,
        );

        let vm = self.bridge.build_avatar_view_model();
        let doc = view.downcast_doc_mut::<DioxusDocument>();
        if let Some(mut signal) = *self.avatar_vm_slot.0.borrow() {
            doc.vdom.in_scope(ScopeId::ROOT, move || signal.set(vm));
        }
        poll_view_for_envelope(view, self.bridge.last_avatar_envelope, snap.stage_envelope);

        // Keep FloatingAvatar below IME bars once settled; `constrainFrameRect:toScreen:` already
        // prevents AppKit from clamping frames below the menu bar during perched resizes.
        let high_level = self.bridge.avatar.needs_notch_window_level();
        self.bridge
            .avatar_high_level
            .store(high_level, Ordering::Release);
        sync_window_level(
            view,
            self.bridge.backend.as_ref(),
            if high_level {
                OverlayLevel::NotchHost
            } else {
                OverlayLevel::FloatingAvatar
            },
            &mut self.bridge.last_avatar_level,
        );
        apply_stage_envelope(
            view,
            self.bridge.backend.as_ref(),
            snap.stage_envelope,
            &mut self.bridge.last_avatar_envelope,
        );

        if self.bridge.last_avatar_visible != Some(true) {
            let handled_natively = view
                .window
                .window_handle()
                .is_ok_and(|handle| self.bridge.backend.set_overlay_visible(handle, true));
            if !handled_natively {
                view.window.set_visible(true);
            }
            self.bridge.last_avatar_visible = Some(true);
        }
    }

    #[cfg(target_os = "macos")]
    fn drain_pointer_events(&mut self) -> Dirty {
        let mut dirty = Dirty::NONE;
        let mut shader_gaze_now = false;
        loop {
            let next = {
                let mut guard = self
                    .pointer_queue
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner);
                if let Some(event) = guard.pop_front() {
                    event
                } else {
                    self.pointer_wake_pending.store(false, Ordering::Release);
                    break;
                }
            };
            let (ev_dirty, ev_gaze) = self.bridge.handle_pointer_event(next);
            dirty = dirty.or(ev_dirty);
            shader_gaze_now |= ev_gaze;
        }
        if shader_gaze_now {
            self.flush_gaze_shader_only(Instant::now());
        }
        dirty
    }

    fn flush_gaze_shader_only(&mut self, now: Instant) {
        self.bridge.pending_gaze_flush = None;
        self.bridge.last_gaze_redraw = now;
        let notch_gaze = self.bridge.notch_host.snapshot().gaze_offset;
        if notch_gaze.distance_to(self.bridge.last_notch_gaze) >= GAZE_REDRAW_DELTA {
            self.bridge.last_notch_gaze = notch_gaze;
            self.bridge.sync_notch_paint_params();
            if let Some(window_id) = self.notch_window_id
                && let Some(view) = self.inner.windows.get(&window_id)
            {
                view.renderer.clear_sync_rendered();
                view.request_redraw();
            }
        }
        let avatar_snap = self.bridge.avatar.snapshot();
        if avatar_snap.mode != StageMode::Hidden
            && !avatar_snap.occluded
            && avatar_snap.bar_morph < 0.25
            && avatar_snap
                .gaze_offset
                .distance_to(self.bridge.last_avatar_gaze)
                >= GAZE_REDRAW_DELTA
        {
            self.bridge.last_avatar_gaze = avatar_snap.gaze_offset;
            self.bridge.sync_avatar_paint_params();
            if let Some(window_id) = self.avatar_window_id
                && let Some(view) = self.inner.windows.get(&window_id)
            {
                view.renderer.clear_sync_rendered();
                view.request_redraw();
            }
        }
    }

    fn drain_work(&mut self, event_loop: &ActiveEventLoop, initial_dirty: Dirty) {
        self.acp_wake_pending.store(false, Ordering::Release);
        let mut dirty = initial_dirty.or(self.bridge.drain_acp_events());
        while let Some(action) = self.pending_actions.pop_front() {
            if matches!(action, UiAction::Quit) {
                event_loop.exit();
                return;
            }
            dirty = dirty.or(self.bridge.handle_action(action));
        }
        dirty = dirty.or(self.bridge.flush_permission_hold());
        let now = Instant::now();
        let any_anim = self.bridge.notch_host.is_animating()
            || self.bridge.avatar.is_animating()
            || self.bridge.panel_motion.is_animating();
        let promote_from_orbit =
            self.bridge.orbit_throttled_frame && self.bridge.has_interactive_animation();
        if any_anim
            && (promote_from_orbit
                || self
                    .bridge
                    .next_anim_frame
                    .is_none_or(|deadline| now >= deadline))
        {
            self.bridge.prepare_animation_wake(now);
            let (anim_dirty, shader_only) = self.bridge.step_animations(now);
            dirty = dirty.or(anim_dirty);
            if shader_only.notch && !dirty.notch {
                self.bridge.sync_notch_paint_params();
                if let Some(window_id) = self.notch_window_id
                    && let Some(view) = self.inner.windows.get(&window_id)
                {
                    view.renderer.clear_sync_rendered();
                    view.request_redraw();
                }
            }
            if shader_only.avatar && !dirty.avatar {
                self.bridge.sync_avatar_paint_params();
                if let Some(window_id) = self.avatar_window_id
                    && let Some(view) = self.inner.windows.get(&window_id)
                {
                    view.renderer.clear_sync_rendered();
                    view.request_redraw();
                }
            }
            let still_anim = self.bridge.notch_host.is_animating()
                || self.bridge.avatar.is_animating()
                || self.bridge.panel_motion.is_animating();
            let is_orbit_only = still_anim
                && !self.bridge.notch_host.is_animating()
                && !self.bridge.panel_motion.is_animating()
                && self.bridge.avatar.is_only_working_orbit_animating();
            let frame_interval = if is_orbit_only {
                WORKING_ORBIT_FRAME_INTERVAL
            } else {
                ANIMATION_FRAME_INTERVAL
            };
            self.bridge.orbit_throttled_frame = is_orbit_only;
            self.bridge.next_anim_frame = still_anim.then_some(now + frame_interval);
        } else if !any_anim {
            self.bridge.orbit_throttled_frame = false;
            self.bridge.next_anim_frame = None;
        }
        if self
            .bridge
            .pending_gaze_flush
            .is_some_and(|deadline| now >= deadline)
        {
            self.flush_gaze_shader_only(now);
        }
        self.sync_dirty(dirty);
    }

    #[cfg(not(target_os = "macos"))]
    fn append_ime_commit(&mut self, text: &str) {
        let dirty = self.bridge.append_composer_commit(text);
        self.sync_dirty(dirty);
    }

    fn handle_key_event(
        &mut self,
        window_id: WinitWindowId,
        event: &winit::event::KeyEvent,
    ) -> bool {
        if event.state != ElementState::Pressed {
            return false;
        }
        if self.modifiers_cmd_or_ctrl
            && let Key::Character(ch) = &event.logical_key
            && ch.as_str() == ","
        {
            self.bridge.open_settings_tab();
            self.sync_dirty(Dirty::NOTCH);
            return true;
        }
        if matches!(&event.logical_key, Key::Named(NamedKey::Escape)) {
            let dirty = if Some(window_id) == self.notch_window_id {
                self.bridge.handle_notch_escape()
            } else {
                self.bridge.handle_escape()
            };
            if dirty.notch || dirty.avatar {
                self.sync_dirty(dirty);
                return true;
            }
            return false;
        }
        let avatar_interactive = Some(window_id) == self.avatar_window_id
            && self.bridge.avatar.mode() == StageMode::WindowPerch
            && !self.bridge.avatar.snapshot().occluded;
        if !avatar_interactive {
            return false;
        }
        if !event.repeat
            && self.bridge.avatar.perch_ui() == PerchUiState::PermissionPrompt
            && let Key::Character(ch) = &event.logical_key
            && let Some(digit) = ch.chars().next().and_then(|c| c.to_digit(10))
            && (1..=9).contains(&digit)
            && self.bridge.select_permission_index((digit - 1) as usize)
        {
            self.sync_dirty(Dirty::AVATAR);
            return true;
        }

        if self.bridge.avatar.perch_ui() == PerchUiState::ComposerOpen {
            if matches!(&event.logical_key, Key::Named(NamedKey::Enter)) {
                if self.bridge.ime_preedit.is_empty() && self.bridge.submit_prompt() {
                    self.sync_dirty(Dirty::AVATAR);
                    return true;
                }
            } else if matches!(&event.logical_key, Key::Named(NamedKey::Backspace)) {
                if self.modifiers_cmd_or_ctrl {
                    if !self.bridge.draft.is_empty() {
                        self.bridge.draft.clear();
                        self.sync_dirty(Dirty::AVATAR);
                    }
                } else if self.bridge.draft.pop().is_some() {
                    self.sync_dirty(Dirty::AVATAR);
                }
                return true;
            } else if matches!(&event.logical_key, Key::Named(NamedKey::Space))
                && self.bridge.ime_preedit.is_empty()
            {
                self.bridge.draft.push(' ');
                self.sync_dirty(Dirty::AVATAR);
                return true;
            } else if let Key::Character(v) = &event.logical_key
                && self.modifiers_cmd_or_ctrl
                && v.eq_ignore_ascii_case("v")
            {
                let pasted = self
                    .avatar_window_id
                    .and_then(|id| self.inner.windows.get_mut(&id))
                    .and_then(|view| view.doc.shell_provider.get_clipboard_text().ok())
                    .unwrap_or_default();
                let single_line = pasted.replace(['\r', '\n'], " ");
                if !single_line.is_empty() {
                    self.bridge.draft.push_str(&single_line);
                    self.sync_dirty(Dirty::AVATAR);
                }
                return true;
            } else if let Key::Character(text) = &event.logical_key
                && !self.modifiers_cmd_or_ctrl
                && self.bridge.ime_preedit.is_empty()
            {
                self.bridge.draft.push_str(text.as_str());
                self.sync_dirty(Dirty::AVATAR);
                return true;
            }
        }
        false
    }
}

fn sync_window_envelope(
    window: &winit::window::Window,
    env: Rect2,
    last_envelope: &mut Option<Rect2>,
) {
    if *last_envelope == Some(env) {
        return;
    }
    let prev = *last_envelope;
    if prev.is_none_or(|p| (p.x - env.x).abs() > f64::EPSILON || (p.y - env.y).abs() > f64::EPSILON)
    {
        window.set_outer_position(LogicalPosition::new(env.x, env.y));
    }
    if prev.is_none_or(|p| {
        (p.width - env.width).abs() > f64::EPSILON || (p.height - env.height).abs() > f64::EPSILON
    }) {
        let _ = window.request_inner_size(LogicalSize::new(env.width, env.height));
    }
    *last_envelope = Some(env);
}

fn sync_window_level(
    view: &View<HaruWindowRenderer>,
    backend: &dyn PlatformBackend,
    desired_level: OverlayLevel,
    last_level: &mut Option<OverlayLevel>,
) {
    if *last_level == Some(desired_level) {
        return;
    }
    if let Ok(handle) = view.window.window_handle()
        && backend.set_overlay_level(handle, desired_level)
    {
        *last_level = Some(desired_level);
    }
}

#[cfg(not(target_os = "macos"))]
fn sync_avatar_ime_area(
    view: &View<HaruWindowRenderer>,
    caret_rect: Option<haru_platform::Rect>,
    stage_envelope: Rect2,
    last_area: &mut Option<(i32, i32)>,
) {
    if let Some(rect) = caret_rect {
        let caret_x = rect.x - stage_envelope.x;
        let hood_top_y = rect.y - stage_envelope.y;
        #[expect(
            clippy::cast_possible_truncation,
            reason = "stage-local caret coordinates fit cleanly in i32"
        )]
        let key = (caret_x.round() as i32, hood_top_y.round() as i32);
        if *last_area != Some(key) {
            view.window.set_ime_cursor_area(
                LogicalPosition::new(caret_x, hood_top_y),
                LogicalSize::new(rect.width, rect.height),
            );
            *last_area = Some(key);
        }
    } else {
        *last_area = None;
    }
}

fn poll_view_for_envelope(
    view: &mut View<HaruWindowRenderer>,
    last_envelope: Option<Rect2>,
    next_envelope: Rect2,
) {
    let size_changed = last_envelope.is_none_or(|prev| {
        (prev.width - next_envelope.width).abs() > f64::EPSILON
            || (prev.height - next_envelope.height).abs() > f64::EPSILON
    });
    if size_changed && view.renderer.is_active() {
        if let Some(waker) = &view.waker {
            let cx = task::Context::from_waker(waker);
            let _ = view.doc.poll(Some(cx));
        }
        return;
    }
    view.poll();
}

fn apply_stage_envelope(
    view: &mut View<HaruWindowRenderer>,
    backend: &dyn PlatformBackend,
    env: Rect2,
    last_envelope: &mut Option<Rect2>,
) {
    if *last_envelope == Some(env) {
        view.renderer.clear_sync_rendered();
        view.request_redraw();
        return;
    }
    let prev = *last_envelope;
    let size_changed = prev.is_none_or(|p| {
        (p.width - env.width).abs() > f64::EPSILON || (p.height - env.height).abs() > f64::EPSILON
    });
    let platform_rect = haru_platform::Rect::new(env.x, env.y, env.width, env.height);
    let window_arc = Arc::clone(&view.window);
    let renderer = view.renderer.clone();
    if size_changed {
        let animation_time = view.current_animation_time();
        let handled = window_arc.window_handle().is_ok_and(|handle| {
            let mut render_step = || {
                // Sample destination scale after `with_sync_resize_transaction` updates the frame.
                let scale = window_arc.scale_factor();
                #[expect(
                    clippy::cast_possible_truncation,
                    clippy::cast_sign_loss,
                    reason = "scaled logical dimensions are strictly positive and bounded by display size"
                )]
                let (phys_w, phys_h) = (
                    (env.width * scale).round().max(1.0) as u32,
                    (env.height * scale).round().max(1.0) as u32,
                );
                view.doc.viewport_mut().window_size = (phys_w, phys_h);
                #[expect(
                    clippy::cast_possible_truncation,
                    reason = "display scale factor fits accurately in f32"
                )]
                view.doc.viewport_mut().set_hidpi_scale(scale as f32);
                renderer.set_scale_factor(scale);
                renderer.resize_surface(phys_w, phys_h);
                view.doc.resolve(animation_time);
                renderer.render_overlay(|scene| {
                    blitz_paint::paint_scene(scene, &view.doc, scale, phys_w, phys_h);
                });
                if renderer.is_active() {
                    renderer.mark_sync_rendered();
                }
            };
            backend.with_sync_resize_transaction(handle, platform_rect, &mut render_step)
        });
        if !handled {
            renderer.clear_sync_rendered();
            sync_window_envelope(&window_arc, env, last_envelope);
            window_arc.request_redraw();
            return;
        }
        *last_envelope = Some(env);
        return;
    }
    renderer.clear_sync_rendered();
    let moved = window_arc
        .window_handle()
        .is_ok_and(|handle| backend.set_window_frame(handle, platform_rect));
    if moved {
        *last_envelope = Some(env);
    } else {
        sync_window_envelope(&window_arc, env, last_envelope);
    }
    window_arc.request_redraw();
}

impl ApplicationHandler<BlitzShellEvent> for HaruApplication {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if let Some(notch_cfg) = self.pending_notch_window.take() {
            self.notch_window_id =
                Some(self.init_overlay_window(notch_cfg, event_loop, OverlayLevel::NotchHost));
        }
        if let Some(avatar_cfg) = self.pending_avatar_window.take() {
            self.avatar_window_id = Some(self.init_overlay_window(
                avatar_cfg,
                event_loop,
                OverlayLevel::FloatingAvatar,
            ));
        }
        #[cfg(target_os = "macos")]
        if self.pointer_monitor.is_none() {
            let proxy = self.proxy.clone();
            let queue = Arc::clone(&self.pointer_queue);
            let wake = Arc::clone(&self.pointer_wake_pending);
            self.pointer_monitor =
                haru_platform::macos::PointerMonitor::install(move |pointer_event| {
                    let mut guard = queue.lock().unwrap_or_else(PoisonError::into_inner);
                    enqueue_pointer_event(&mut guard, pointer_event);
                    let should_wake = !wake.swap(true, Ordering::AcqRel);
                    drop(guard);
                    if should_wake {
                        drop(
                            proxy.send_event(BlitzShellEvent::embedder_event(
                                WakeEvent::PointerFlush,
                            )),
                        );
                    }
                });
        }
        #[cfg(target_os = "macos")]
        if self.composer_input.is_none() {
            let proxy = self.proxy.clone();
            self.composer_input =
                haru_platform::macos::ComposerInputPanel::new(move |input_event| {
                    drop(proxy.send_event(BlitzShellEvent::embedder_event(
                        WakeEvent::ComposerInput(input_event),
                    )));
                });
        }
        self.sync_dirty(Dirty::BOTH);
        self.inner.resumed(event_loop);
        // `View::resume` calls `WindowRenderer::render`, which lets `blitz_paint` reset the scene;
        // schedule an immediate redraw so frame 0 renders through `render_overlay`.
        for window_id in [self.notch_window_id, self.avatar_window_id]
            .into_iter()
            .flatten()
        {
            if let Some(view) = self.inner.windows.get(&window_id) {
                view.renderer.clear_sync_rendered();
                view.request_redraw();
            }
        }
    }

    fn suspended(&mut self, event_loop: &ActiveEventLoop) {
        self.inner.suspended(event_loop);
    }

    fn new_events(&mut self, event_loop: &ActiveEventLoop, cause: StartCause) {
        if matches!(
            cause,
            StartCause::ResumeTimeReached { .. } | StartCause::WaitCancelled { .. }
        ) {
            for view in self.inner.windows.values() {
                view.renderer.clear_sync_rendered();
            }
        }
        self.inner.new_events(event_loop, cause);
    }

    fn window_event(
        &mut self,
        event_loop: &ActiveEventLoop,
        window_id: WinitWindowId,
        event: WindowEvent,
    ) {
        match &event {
            WindowEvent::RedrawRequested => {
                // Render directly so Blitz's `has_canvas` flag cannot spin an idle redraw loop;
                // `about_to_wait` schedules animation and gaze frames at a single 16 ms cadence.
                if let Some(view) = self.inner.windows.get_mut(&window_id) {
                    if view.renderer.take_sync_rendered() {
                        return;
                    }
                    let animation_time = view.current_animation_time();
                    view.doc.resolve(animation_time);
                    let (width, height) = view.doc.viewport().window_size;
                    let scale = view.doc.viewport().scale_f64();
                    view.renderer.set_scale_factor(scale);
                    view.renderer.render_overlay(|scene| {
                        blitz_paint::paint_scene(scene, &view.doc, scale, width, height);
                    });
                }
                return;
            }
            WindowEvent::Resized(physical_size) => {
                if let Some(view) = self.inner.windows.get(&window_id)
                    && view
                        .renderer
                        .matches_size(physical_size.width, physical_size.height)
                    && view.doc.viewport().window_size
                        == (physical_size.width, physical_size.height)
                {
                    return;
                }
            }
            WindowEvent::ScaleFactorChanged { .. } => {
                let dirty = self.bridge.refresh_display_geometry();
                self.sync_dirty(dirty);
            }
            WindowEvent::ThemeChanged(_) => {
                self.sync_dirty(Dirty::BOTH);
            }
            WindowEvent::Focused(false) => {
                self.handle_window_blurred(window_id);
            }
            WindowEvent::ModifiersChanged(mods) => {
                let state = mods.state();
                self.modifiers_cmd_or_ctrl = state.super_key() || state.control_key();
            }
            #[cfg(not(target_os = "macos"))]
            WindowEvent::Ime(ime_event) => {
                if Some(window_id) == self.avatar_window_id {
                    if let winit::event::Ime::Preedit(text, _) = ime_event {
                        self.bridge.set_ime_preedit(text);
                        self.sync_dirty(Dirty::AVATAR);
                    } else if let winit::event::Ime::Commit(text) = ime_event {
                        self.append_ime_commit(text);
                    } else if matches!(ime_event, winit::event::Ime::Disabled)
                        && !self.bridge.ime_preedit.is_empty()
                    {
                        self.bridge.clear_ime_preedit();
                        self.sync_dirty(Dirty::AVATAR);
                    }
                }
            }
            WindowEvent::KeyboardInput { event: key, .. } => {
                if self.handle_key_event(window_id, key) {
                    return;
                }
            }
            #[cfg(not(target_os = "macos"))]
            WindowEvent::MouseInput {
                state: ElementState::Pressed,
                button: winit::event::MouseButton::Right,
                ..
            } => {
                if Some(window_id) == self.notch_window_id {
                    self.bridge.toggle_notch_settings_popover();
                    self.sync_dirty(Dirty::NOTCH);
                } else {
                    self.bridge.toggle_menu();
                    self.sync_dirty(Dirty::AVATAR);
                }
                return;
            }
            WindowEvent::CloseRequested => {
                event_loop.exit();
                return;
            }
            _ => {}
        }
        self.inner.window_event(event_loop, window_id, event);
    }

    fn user_event(&mut self, event_loop: &ActiveEventLoop, event: BlitzShellEvent) {
        match event {
            BlitzShellEvent::Embedder(payload) => {
                if let Some(wake) = payload.downcast_ref::<WakeEvent>() {
                    let initial_dirty = match wake {
                        WakeEvent::AcpAvailable => Dirty::NONE,
                        WakeEvent::WarmFrameReady(slot) => {
                            let taken = slot.lock().unwrap_or_else(PoisonError::into_inner).take();
                            if let Some(payload) = taken {
                                self.bridge.store_warm_frame(payload);
                            }
                            Dirty::NONE
                        }
                        WakeEvent::CaptureReady(slot) => {
                            let taken = slot.lock().unwrap_or_else(PoisonError::into_inner).take();
                            taken.map_or(Dirty::NONE, |result| {
                                self.bridge.handle_capture_ready(result)
                            })
                        }
                        #[cfg(target_os = "macos")]
                        WakeEvent::PointerFlush => self.drain_pointer_events(),
                        #[cfg(target_os = "macos")]
                        WakeEvent::ComposerInput(input_event) => {
                            if matches!(
                                input_event,
                                haru_platform::macos::ComposerInputEvent::Paste
                            ) {
                                let pasted = self
                                    .avatar_window_id
                                    .and_then(|id| self.inner.windows.get_mut(&id))
                                    .and_then(|view| {
                                        view.doc.shell_provider.get_clipboard_text().ok()
                                    })
                                    .unwrap_or_default();
                                self.bridge.paste_into_composer(&pasted)
                            } else {
                                self.bridge.handle_composer_input(input_event.clone())
                            }
                        }
                        WakeEvent::Action(action) => {
                            self.pending_actions.push_back(action.clone());
                            Dirty::NONE
                        }
                    };
                    self.drain_work(event_loop, initial_dirty);
                }
            }
            other => self.inner.user_event(event_loop, other),
        }
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        self.drain_work(event_loop, Dirty::NONE);
        let now = Instant::now();
        let poll_interval = self.bridge.anchor_poll_interval();
        if self.bridge.avatar.mode() == StageMode::WindowPerch
            && now.saturating_duration_since(self.bridge.last_anchor_poll) >= poll_interval
        {
            self.bridge.last_anchor_poll = now;
            let dirty = self.bridge.refresh_anchor();
            self.sync_dirty(dirty);
        }

        let mut next_deadline = self.bridge.pending_permission_hold.as_ref().map(|h| h.2);
        if let Some(anim_deadline) = self.bridge.next_anim_frame {
            next_deadline = Some(next_deadline.map_or(anim_deadline, |d| d.min(anim_deadline)));
        }
        if let Some(gaze_deadline) = self.bridge.pending_gaze_flush {
            next_deadline = Some(next_deadline.map_or(gaze_deadline, |d| d.min(gaze_deadline)));
        }
        if self.bridge.avatar.mode() == StageMode::WindowPerch {
            let poll_deadline = self.bridge.last_anchor_poll + self.bridge.anchor_poll_interval();
            next_deadline = Some(next_deadline.map_or(poll_deadline, |d| d.min(poll_deadline)));
        }

        if let Some(deadline) = next_deadline {
            event_loop.set_control_flow(ControlFlow::WaitUntil(deadline));
        } else {
            // Demand-driven 0 FPS sleep when resting in the notch.
            event_loop.set_control_flow(ControlFlow::Wait);
        }
    }
}

struct PanelMotionState {
    tab_slide: Spring1D,
    tab_pane_slide: Spring1D,
    status_tab_alpha: Spring1D,
    settings_tab_alpha: Spring1D,
    vision_slide: Spring1D,
    detach_slide: Spring1D,
    motion_slide: Spring1D,
    locale_slide: Spring1D,
    pressed_control: Option<ControlId>,
    last_pressed_control: Option<ControlId>,
    press_spring: Spring1D,
    agent_hover_y: Spring1D,
    agent_hover_alpha: Spring1D,
    action_hover_y: Spring1D,
    action_hover_alpha: Spring1D,
    agent_hovered: bool,
    action_hovered: bool,
    popover_opened_at: Option<Instant>,
    menu_opened_at: Option<Instant>,
}

impl PanelMotionState {
    const fn new(
        tab: NotchPopoverTab,
        vision: VisionMode,
        detach_distance_pt: f64,
        reduced_motion: Option<bool>,
        locale_pref: LocalePrefVm,
    ) -> Self {
        let tab_idx = popover_tab_index(tab);
        let (status_alpha, settings_alpha) = tab_target_alphas(tab);
        Self {
            tab_slide: Spring1D::new(tab_idx, SpringParams::SEGMENT_SLIDE),
            tab_pane_slide: Spring1D::new(tab_idx, SpringParams::TAB_PANE_SLIDE),
            status_tab_alpha: Spring1D::new(status_alpha, SpringParams::TAB_FADE_IN),
            settings_tab_alpha: Spring1D::new(settings_alpha, SpringParams::TAB_FADE_IN),
            vision_slide: Spring1D::new(vision_index(vision), SpringParams::SEGMENT_SLIDE),
            detach_slide: Spring1D::new(
                detach_index(detach_distance_pt),
                SpringParams::SEGMENT_SLIDE,
            ),
            motion_slide: Spring1D::new(motion_index(reduced_motion), SpringParams::SEGMENT_SLIDE),
            locale_slide: Spring1D::new(locale_index(locale_pref), SpringParams::SEGMENT_SLIDE),
            pressed_control: None,
            last_pressed_control: None,
            press_spring: Spring1D::new(0.0, SpringParams::BUTTON_RELEASE),
            agent_hover_y: Spring1D::new(0.0, SpringParams::FAST_HIGHLIGHT),
            agent_hover_alpha: Spring1D::new(0.0, SpringParams::FAST_HIGHLIGHT),
            action_hover_y: Spring1D::new(0.0, SpringParams::FAST_HIGHLIGHT),
            action_hover_alpha: Spring1D::new(0.0, SpringParams::FAST_HIGHLIGHT),
            agent_hovered: false,
            action_hovered: false,
            popover_opened_at: None,
            menu_opened_at: None,
        }
    }

    const fn snap_for_open(
        &mut self,
        tab: NotchPopoverTab,
        vision: VisionMode,
        detach_distance_pt: f64,
        reduced_motion: Option<bool>,
        locale_pref: LocalePrefVm,
    ) {
        let tab_idx = popover_tab_index(tab);
        let (status_alpha, settings_alpha) = tab_target_alphas(tab);
        self.tab_slide.snap_to(tab_idx);
        self.tab_pane_slide.snap_to(tab_idx);
        self.status_tab_alpha.snap_to(status_alpha);
        self.settings_tab_alpha.snap_to(settings_alpha);
        self.vision_slide.snap_to(vision_index(vision));
        self.detach_slide.snap_to(detach_index(detach_distance_pt));
        self.motion_slide.snap_to(motion_index(reduced_motion));
        self.locale_slide.snap_to(locale_index(locale_pref));
        self.pressed_control = None;
        self.last_pressed_control = None;
        self.press_spring.snap_to(0.0);
        self.agent_hover_alpha.snap_to(0.0);
        self.action_hover_alpha.snap_to(0.0);
        self.agent_hovered = false;
        self.action_hovered = false;
    }

    const fn set_tab(&mut self, tab: NotchPopoverTab, reduced_motion: bool) {
        let tab_idx = popover_tab_index(tab);
        self.tab_slide.set_params(SpringParams::SEGMENT_SLIDE);
        self.tab_slide.set_target(tab_idx);
        self.tab_pane_slide.set_params(SpringParams::TAB_PANE_SLIDE);
        self.tab_pane_slide.set_target(tab_idx);
        if reduced_motion {
            self.tab_slide.snap_to(tab_idx);
            self.tab_pane_slide.snap_to(tab_idx);
        }
        let (status_target, settings_target) = tab_target_alphas(tab);
        let (status_params, settings_params) = match tab {
            NotchPopoverTab::Status => (SpringParams::TAB_FADE_IN, SpringParams::TAB_FADE_OUT),
            NotchPopoverTab::Settings => (SpringParams::TAB_FADE_OUT, SpringParams::TAB_FADE_IN),
        };
        self.status_tab_alpha.set_params(status_params);
        self.status_tab_alpha.set_target(status_target);
        self.settings_tab_alpha.set_params(settings_params);
        self.settings_tab_alpha.set_target(settings_target);
        self.clear_hover();
    }

    const fn sync_targets(
        &mut self,
        vision: VisionMode,
        detach_distance_pt: f64,
        reduced_motion: Option<bool>,
        locale_pref: LocalePrefVm,
    ) {
        self.vision_slide.set_target(vision_index(vision));
        self.detach_slide
            .set_target(detach_index(detach_distance_pt));
        self.motion_slide.set_target(motion_index(reduced_motion));
        self.locale_slide.set_target(locale_index(locale_pref));
    }

    fn set_pressed(&mut self, control: Option<ControlId>) -> bool {
        if self.pressed_control == control {
            return false;
        }
        self.pressed_control = control;
        if let Some(id) = control {
            self.last_pressed_control = Some(id);
            self.press_spring.set_params(SpringParams::FAST_HIGHLIGHT);
            self.press_spring.set_target(1.0);
        } else {
            self.press_spring.set_params(SpringParams::BUTTON_RELEASE);
            self.press_spring.set_target(0.0);
        }
        true
    }

    fn set_hover(&mut self, group: ListGroup, index: Option<usize>) -> bool {
        let Some(idx) = index else {
            return self.clear_hover();
        };
        let target_y = list_row_offset_y(idx);
        let (y, alpha, hovered, other_alpha, other_hovered) = match group {
            ListGroup::Agents => (
                &mut self.agent_hover_y,
                &mut self.agent_hover_alpha,
                &mut self.agent_hovered,
                &mut self.action_hover_alpha,
                &mut self.action_hovered,
            ),
            ListGroup::Actions => (
                &mut self.action_hover_y,
                &mut self.action_hover_alpha,
                &mut self.action_hovered,
                &mut self.agent_hover_alpha,
                &mut self.agent_hovered,
            ),
        };
        let other_changed = if *other_hovered || other_alpha.target() > 0.0 {
            other_alpha.set_params(SpringParams::POPOVER_EXIT);
            other_alpha.set_target(0.0);
            *other_hovered = false;
            true
        } else {
            false
        };
        let self_changed = if !*hovered || (y.target() - target_y).abs() > f64::EPSILON {
            if alpha.value() < 0.05 {
                y.snap_to(target_y);
            } else {
                y.set_params(SpringParams::FAST_HIGHLIGHT);
                y.set_target(target_y);
            }
            alpha.set_params(SpringParams::FAST_HIGHLIGHT);
            alpha.set_target(1.0);
            *hovered = true;
            true
        } else {
            false
        };
        other_changed || self_changed
    }

    const fn clear_agent_hover(&mut self) -> bool {
        if self.agent_hovered || self.agent_hover_alpha.target() > 0.0 {
            self.agent_hover_alpha
                .set_params(SpringParams::POPOVER_EXIT);
            self.agent_hover_alpha.set_target(0.0);
            self.agent_hovered = false;
            true
        } else {
            false
        }
    }

    const fn clear_action_hover(&mut self) -> bool {
        if self.action_hovered || self.action_hover_alpha.target() > 0.0 {
            self.action_hover_alpha
                .set_params(SpringParams::POPOVER_EXIT);
            self.action_hover_alpha.set_target(0.0);
            self.action_hovered = false;
            true
        } else {
            false
        }
    }

    const fn clear_hover(&mut self) -> bool {
        let agent_changed = self.clear_agent_hover();
        let action_changed = self.clear_action_hover();
        agent_changed || action_changed
    }

    fn is_animating(&self) -> bool {
        !self.tab_slide.is_settled_within(0.001, 0.01)
            || !self.tab_pane_slide.is_settled_within(0.001, 0.01)
            || !self.status_tab_alpha.is_settled_within(0.001, 0.01)
            || !self.settings_tab_alpha.is_settled_within(0.001, 0.01)
            || !self.vision_slide.is_settled_within(0.004, 0.02)
            || !self.detach_slide.is_settled_within(0.004, 0.02)
            || !self.motion_slide.is_settled_within(0.004, 0.02)
            || !self.locale_slide.is_settled_within(0.004, 0.02)
            || !self.press_spring.is_settled_within(0.004, 0.02)
            || !self.agent_hover_y.is_settled_within(0.05, 0.25)
            || !self.agent_hover_alpha.is_settled_within(0.004, 0.02)
            || !self.action_hover_y.is_settled_within(0.05, 0.25)
            || !self.action_hover_alpha.is_settled_within(0.004, 0.02)
    }

    fn step(&mut self, dt_secs: f64, reduced_motion: bool) {
        self.tab_slide.advance(dt_secs, reduced_motion);
        self.tab_pane_slide.advance(dt_secs, reduced_motion);
        // Keep zero-movement opacity crossfades active under reduced motion.
        self.status_tab_alpha.advance(dt_secs, false);
        self.settings_tab_alpha.advance(dt_secs, false);
        self.vision_slide.advance(dt_secs, reduced_motion);
        self.detach_slide.advance(dt_secs, reduced_motion);
        self.motion_slide.advance(dt_secs, reduced_motion);
        self.locale_slide.advance(dt_secs, reduced_motion);
        self.press_spring.advance(dt_secs, reduced_motion);
        self.agent_hover_y.advance(dt_secs, reduced_motion);
        self.agent_hover_alpha.advance(dt_secs, reduced_motion);
        self.action_hover_y.advance(dt_secs, reduced_motion);
        self.action_hover_alpha.advance(dt_secs, reduced_motion);

        for slider in [
            &mut self.tab_slide,
            &mut self.tab_pane_slide,
            &mut self.status_tab_alpha,
            &mut self.settings_tab_alpha,
        ] {
            if slider.is_settled_within(0.001, 0.01) {
                slider.snap_to(slider.target());
            }
        }
        for slider in [
            &mut self.vision_slide,
            &mut self.detach_slide,
            &mut self.motion_slide,
            &mut self.locale_slide,
            &mut self.press_spring,
            &mut self.agent_hover_alpha,
            &mut self.action_hover_alpha,
        ] {
            if slider.is_settled_within(0.004, 0.02) {
                slider.snap_to(slider.target());
            }
        }
        if self.pressed_control.is_none() && self.press_spring.value() <= 0.004 {
            self.last_pressed_control = None;
        }
    }

    #[expect(
        clippy::cast_possible_truncation,
        reason = "normalized UI spring values fit accurately in f32"
    )]
    fn to_vm(&self, tab_body_height_px: f32) -> PanelAnimVm {
        let press_amount = self.press_spring.value().clamp(0.0, 1.0) as f32;
        let pressed_control = if press_amount > 0.004 {
            self.pressed_control.or(self.last_pressed_control)
        } else {
            self.pressed_control
        };
        PanelAnimVm {
            tab_slide: self.tab_slide.value().clamp(0.0, 1.0) as f32,
            tab_pane_slide: self.tab_pane_slide.value().clamp(0.0, 1.0) as f32,
            status_tab_alpha: self.status_tab_alpha.value().clamp(0.0, 1.0) as f32,
            settings_tab_alpha: self.settings_tab_alpha.value().clamp(0.0, 1.0) as f32,
            tab_body_height_px,
            vision_slide: self.vision_slide.value().clamp(0.0, 2.0) as f32,
            detach_slide: self.detach_slide.value().clamp(0.0, 2.0) as f32,
            motion_slide: self.motion_slide.value().clamp(0.0, 2.0) as f32,
            locale_slide: self.locale_slide.value().clamp(0.0, 3.0) as f32,
            pressed_control,
            press_amount,
            agent_hover_y: self.agent_hover_y.value() as f32,
            agent_hover_alpha: self.agent_hover_alpha.value().clamp(0.0, 1.0) as f32,
            action_hover_y: self.action_hover_y.value() as f32,
            action_hover_alpha: self.action_hover_alpha.value().clamp(0.0, 1.0) as f32,
        }
    }
}

const fn tab_target_alphas(tab: NotchPopoverTab) -> (f64, f64) {
    match tab {
        NotchPopoverTab::Status => (1.0, 0.0),
        NotchPopoverTab::Settings => (0.0, 1.0),
    }
}

const fn popover_tab_index(tab: NotchPopoverTab) -> f64 {
    match tab {
        NotchPopoverTab::Status => 0.0,
        NotchPopoverTab::Settings => 1.0,
    }
}

const fn vision_index(mode: VisionMode) -> f64 {
    match mode {
        VisionMode::Auto => 0.0,
        VisionMode::Hd => 1.0,
        VisionMode::Off => 2.0,
    }
}

const fn detach_index(distance_pt: f64) -> f64 {
    if distance_pt < 84.0 {
        0.0
    } else if distance_pt < 112.0 {
        1.0
    } else {
        2.0
    }
}

const fn motion_index(reduced: Option<bool>) -> f64 {
    match reduced {
        None => 0.0,
        Some(false) => 1.0,
        Some(true) => 2.0,
    }
}

const fn locale_index(pref: LocalePrefVm) -> f64 {
    match pref {
        LocalePrefVm::System => 0.0,
        LocalePrefVm::Zh => 1.0,
        LocalePrefVm::En => 2.0,
        LocalePrefVm::Ja => 3.0,
    }
}

/// Estimates wrapped visual line count for mixed ASCII/CJK text using word breaks for ASCII runs.
fn estimated_wrapped_lines(
    text: &str,
    max_width_pt: f64,
    ascii_adv_pt: f64,
    wide_adv_pt: f64,
    max_lines: u32,
) -> u32 {
    let mut lines = 0_u32;
    for para in text.split('\n') {
        lines = lines.saturating_add(1);
        if lines >= max_lines {
            return max_lines;
        }
        let mut row_adv = 0.0_f64;
        let mut chars = para.chars().peekable();
        while let Some(ch) = chars.next() {
            if ch.is_ascii() && !ch.is_ascii_whitespace() {
                let mut word_adv = ascii_adv_pt;
                while let Some(&next) = chars.peek() {
                    if next.is_ascii() && !next.is_ascii_whitespace() {
                        chars.next();
                        word_adv += ascii_adv_pt;
                    } else {
                        break;
                    }
                }
                if row_adv > 0.0 && row_adv + word_adv > max_width_pt {
                    lines = lines.saturating_add(1);
                    if lines >= max_lines {
                        return max_lines;
                    }
                    row_adv = 0.0;
                }
                let mut remaining = word_adv;
                while row_adv + remaining > max_width_pt && remaining > max_width_pt {
                    remaining -= max_width_pt - row_adv;
                    lines = lines.saturating_add(1);
                    if lines >= max_lines {
                        return max_lines;
                    }
                    row_adv = 0.0;
                }
                row_adv += remaining;
            } else {
                let ch_adv = if ch.is_ascii() {
                    ascii_adv_pt * 0.5
                } else {
                    wide_adv_pt
                };
                if row_adv > 0.0 && row_adv + ch_adv > max_width_pt {
                    lines = lines.saturating_add(1);
                    if lines >= max_lines {
                        return max_lines;
                    }
                    row_adv = ch_adv;
                } else {
                    row_adv += ch_adv;
                }
            }
        }
    }
    lines
}

fn empty_agents_height_pt(empty_text: &str, max_width_pt: f64) -> f64 {
    let lines = estimated_wrapped_lines(empty_text, max_width_pt, 6.8, 12.2, 6);
    f64::from(lines).mul_add(18.0, 8.0)
}

#[expect(
    clippy::cast_precision_loss,
    reason = "small UI row count fits exactly in f64"
)]
fn list_rows_height_pt(count: usize, cap: f64) -> f64 {
    if count == 0 {
        26.0
    } else {
        let n = count as f64;
        (n - 1.0).mul_add(2.0, n * 28.0).min(cap)
    }
}

fn estimate_menu_height_pt(
    agent_count: usize,
    empty_text: &str,
    is_perched: bool,
    below_target: bool,
    has_reaction: bool,
) -> f64 {
    let agents_h = if agent_count == 0 {
        empty_agents_height_pt(empty_text, 182.0)
    } else {
        list_rows_height_pt(agent_count, 112.0)
    };
    let reaction_h = if has_reaction { 19.0 } else { 0.0 };
    let cache_hint = if below_target { 18.0 } else { 0.0 };
    let actions_h = list_rows_height_pt(5 + usize::from(is_perched), f64::INFINITY);
    89.0 + reaction_h + cache_hint + agents_h + actions_h + 4.0
}

/// Keeps the mutable composer draft paired with its shared `Arc<str>` snapshot and blankness flag.
struct DraftBuffer {
    text: String,
    shared: Arc<str>,
    has_non_whitespace: bool,
}

impl DraftBuffer {
    fn new() -> Self {
        Self {
            text: String::new(),
            shared: empty_shared_str(),
            has_non_whitespace: false,
        }
    }

    fn raw_str(&self) -> &str {
        &self.text
    }

    #[cfg(test)]
    fn as_str(&self) -> &str {
        &self.text
    }

    const fn is_empty(&self) -> bool {
        self.text.is_empty()
    }

    const fn is_blank(&self) -> bool {
        !self.has_non_whitespace
    }

    fn trim(&self) -> &str {
        self.text.trim()
    }

    fn push(&mut self, ch: char) {
        self.text.push(ch);
        if !ch.is_whitespace() {
            self.has_non_whitespace = true;
        }
        self.sync_shared();
    }

    fn push_str(&mut self, s: &str) {
        if !s.is_empty() {
            self.text.push_str(s);
            if !self.has_non_whitespace && s.chars().any(|ch| !ch.is_whitespace()) {
                self.has_non_whitespace = true;
            }
            self.sync_shared();
        }
    }

    fn pop(&mut self) -> Option<char> {
        let ch = self.text.pop()?;
        if !ch.is_whitespace() {
            self.has_non_whitespace = self.text.chars().any(|c| !c.is_whitespace());
        } else if self.text.is_empty() {
            self.has_non_whitespace = false;
        }
        self.sync_shared();
        Some(ch)
    }

    fn clear(&mut self) {
        if !self.text.is_empty() {
            self.text.clear();
            self.shared = empty_shared_str();
            self.has_non_whitespace = false;
        }
    }

    #[cfg(test)]
    fn set(&mut self, text: impl Into<String>) {
        self.text = text.into();
        self.has_non_whitespace = self.text.chars().any(|ch| !ch.is_whitespace());
        self.sync_shared();
    }

    fn shared(&self) -> Arc<str> {
        Arc::clone(&self.shared)
    }

    fn sync_shared(&mut self) {
        self.shared = if self.text.is_empty() {
            empty_shared_str()
        } else {
            Arc::from(self.text.as_str())
        };
    }
}

#[cfg(target_os = "macos")]
fn enqueue_pointer_event(
    queue: &mut VecDeque<haru_platform::macos::PointerEvent>,
    event: haru_platform::macos::PointerEvent,
) {
    use haru_platform::macos::PointerEventKind;

    if event.kind == PointerEventKind::Moved
        && let Some(last) = queue.back_mut()
        && last.kind == PointerEventKind::Moved
    {
        *last = event;
        return;
    }
    queue.push_back(event);
}

#[expect(
    clippy::struct_excessive_bools,
    reason = "independent orthogonal UI focus, turn, and pointer flags"
)]
struct BridgeState {
    config_path: Option<PathBuf>,
    configured_agents: Vec<AgentProfile>,
    backend: Arc<dyn PlatformBackend>,
    acp: AcpHandle,
    acp_rx: tokio_mpsc::UnboundedReceiver<AcpEvent>,
    capture_queue: CaptureQueue,
    capture_worker_available: bool,
    acp_available: bool,
    state_path: Option<PathBuf>,
    companion_state: State,
    catalog: Catalog,
    copy: LocaleCopy,
    locale_pref: LocalePrefVm,
    theme: ThemeMode,
    agents: Vec<AgentProfile>,
    active_agent_id: Option<String>,
    cached_agent_options: Arc<[AgentOptionVm]>,
    cached_active_agent_command: Option<Arc<str>>,
    cached_target_label: Arc<str>,
    cached_mood_label: Arc<str>,
    agent_supports_images: bool,
    mcp_servers: Vec<McpServerConfig>,
    interaction: InteractionConfig,
    system_reduced_motion: bool,
    notch_host: NotchHostMachine,
    avatar: CompanionMachine,
    popover_tab: NotchPopoverTab,
    panel_motion: PanelMotionState,
    anchor: Option<WindowAnchor>,
    anchored_target: Option<AnchorTarget>,
    anchored_pid: Option<u32>,
    warm_cache: WarmFrameCache,
    warm_cache_quality: Option<CaptureQuality>,
    submission_epoch: u64,
    draft: DraftBuffer,
    ime_preedit: Arc<str>,
    vision_mode: VisionMode,
    reply_text_buf: String,
    reply_text_dirty: bool,
    reply: Option<ReplyCardVm>,
    permission_queue: VecDeque<PermissionPromptVm>,
    pending_permission_hold: Option<(u64, String, Instant)>,
    active_turn_generation: u64,
    suppress_events_up_to: Option<u64>,
    turn_in_flight: bool,
    latest_cache: Option<SessionCacheSnapshot>,
    last_reaction: Option<Arc<str>>,
    inline_notice: Option<Arc<str>>,
    settings_notice: Option<Arc<str>>,
    composer_focus_requested: bool,
    avatar_high_level: Arc<AtomicBool>,
    #[cfg(target_os = "macos")]
    last_pointer: Point,
    #[cfg(target_os = "macos")]
    pointer_down_on_notch: bool,
    #[cfg(target_os = "macos")]
    notch_press_origin: Option<Point2>,
    #[cfg(target_os = "macos")]
    pointer_down_on_avatar: bool,
    #[cfg(target_os = "macos")]
    perch_press_origin: Option<Point2>,
    #[cfg(target_os = "macos")]
    last_notch_hit_test: Option<bool>,
    #[cfg(target_os = "macos")]
    last_avatar_hit_test: Option<bool>,
    last_notch_envelope: Option<Rect2>,
    last_avatar_envelope: Option<Rect2>,
    last_avatar_visible: Option<bool>,
    last_avatar_level: Option<OverlayLevel>,
    #[cfg(not(target_os = "macos"))]
    last_ime_cursor_area: Option<(i32, i32)>,
    last_notch_gaze: Point2,
    last_avatar_gaze: Point2,
    last_gaze_redraw: Instant,
    pending_gaze_flush: Option<Instant>,
    started_at: Instant,
    last_tick: Instant,
    next_anim_frame: Option<Instant>,
    orbit_throttled_frame: bool,
    last_anchor_poll: Instant,
    stable_anchor_polls: u32,
    notch_paint_params: Arc<Mutex<CatPaintParams>>,
    avatar_paint_params: Arc<Mutex<CatPaintParams>>,
}

impl BridgeState {
    #[expect(
        clippy::too_many_lines,
        reason = "single flat struct initializer for all BridgeState fields"
    )]
    fn new(
        config_path: Option<&Path>,
        backend: Arc<dyn PlatformBackend>,
        acp: AcpHandle,
        acp_rx: tokio_mpsc::UnboundedReceiver<AcpEvent>,
        capture_queue: CaptureQueue,
        state_path: Option<PathBuf>,
    ) -> Self {
        let startup = load_startup_state(config_path);
        let today = current_date_string();
        let companion_state = state_path
            .as_deref()
            .and_then(|path| State::load(path).ok())
            .unwrap_or_default()
            .for_day(&today);
        let system_reduced_motion = backend.prefers_reduced_motion();
        let (notch_host, avatar) =
            build_initial_machines(backend.as_ref(), &startup.config.interaction);
        let vision_mode = if startup.config.interaction.attach_window_screenshot {
            VisionMode::Auto
        } else {
            VisionMode::Off
        };
        let now = Instant::now();
        let warm_cache = WarmFrameCache::new(Duration::from_millis(
            startup.config.interaction.speculative_capture_ttl_ms,
        ));
        let panel_motion = PanelMotionState::new(
            NotchPopoverTab::Settings,
            vision_mode,
            startup.config.interaction.detach_distance_pt,
            startup.config.interaction.reduced_motion,
            startup.locale_pref,
        );
        let (cached_agent_options, cached_active_agent_command) =
            build_agent_caches(&startup.agents, startup.active_agent_id.as_deref());
        let cached_mood_label =
            Arc::from(startup.catalog.messages.mood_label(companion_state.mood()));
        #[cfg(target_os = "macos")]
        let initial_pointer = backend.cursor_position();
        Self {
            config_path: config_path.map(Path::to_path_buf),
            configured_agents: startup.configured_agents,
            backend,
            acp,
            acp_rx,
            capture_queue,
            capture_worker_available: true,
            acp_available: true,
            state_path,
            companion_state,
            catalog: startup.catalog,
            copy: startup.copy,
            locale_pref: startup.locale_pref,
            theme: ThemeMode::Light,
            agents: startup.agents,
            active_agent_id: startup.active_agent_id,
            cached_agent_options,
            cached_active_agent_command,
            cached_target_label: empty_shared_str(),
            cached_mood_label,
            agent_supports_images: false,
            mcp_servers: startup.config.mcp_servers,
            interaction: startup.config.interaction,
            system_reduced_motion,
            notch_host,
            avatar,
            popover_tab: NotchPopoverTab::Settings,
            panel_motion,
            anchor: None,
            anchored_target: None,
            anchored_pid: None,
            warm_cache,
            warm_cache_quality: None,
            submission_epoch: 1,
            draft: DraftBuffer::new(),
            ime_preedit: empty_shared_str(),
            vision_mode,
            reply_text_buf: String::new(),
            reply_text_dirty: false,
            reply: None,
            permission_queue: VecDeque::new(),
            pending_permission_hold: None,
            active_turn_generation: 0,
            suppress_events_up_to: None,
            turn_in_flight: false,
            latest_cache: None,
            last_reaction: None,
            inline_notice: startup.inline_notice,
            settings_notice: startup.settings_notice,
            composer_focus_requested: false,
            avatar_high_level: Arc::new(AtomicBool::new(false)),
            #[cfg(target_os = "macos")]
            last_pointer: initial_pointer,
            #[cfg(target_os = "macos")]
            pointer_down_on_notch: false,
            #[cfg(target_os = "macos")]
            notch_press_origin: None,
            #[cfg(target_os = "macos")]
            pointer_down_on_avatar: false,
            #[cfg(target_os = "macos")]
            perch_press_origin: None,
            #[cfg(target_os = "macos")]
            last_notch_hit_test: None,
            #[cfg(target_os = "macos")]
            last_avatar_hit_test: None,
            last_notch_envelope: None,
            last_avatar_envelope: None,
            last_avatar_visible: None,
            last_avatar_level: Some(OverlayLevel::FloatingAvatar),
            #[cfg(not(target_os = "macos"))]
            last_ime_cursor_area: None,
            last_notch_gaze: Point2::default(),
            last_avatar_gaze: Point2::default(),
            last_gaze_redraw: now,
            pending_gaze_flush: None,
            started_at: now,
            last_tick: now,
            next_anim_frame: None,
            orbit_throttled_frame: false,
            last_anchor_poll: now,
            stable_anchor_polls: 0,
            notch_paint_params: Arc::new(Mutex::new(CatPaintParams::default())),
            avatar_paint_params: Arc::new(Mutex::new(CatPaintParams {
                bridge_anchor: None,
                ..CatPaintParams::default()
            })),
        }
    }

    fn configure_initial_agent(&self) {
        if let Some(id) = self.active_agent_id.as_deref()
            && let Some(profile) = self.agents.iter().find(|agent| agent.id == id)
        {
            self.send_configure_agent(profile);
        }
    }

    fn send_configure_agent(&self, profile: &AgentProfile) {
        let agent = AgentSpec {
            id: profile.id.clone(),
            name: profile.name.clone(),
            command: profile.command.clone(),
            args: profile.args.clone(),
            env: profile.env.clone(),
        };
        let mcp_servers = self
            .mcp_servers
            .iter()
            .map(|server| McpServerSpec {
                name: server.name.clone(),
                command: server.command.clone(),
                args: server.args.clone(),
                env: server.env.clone(),
            })
            .collect();
        drop(
            self.acp
                .send(AcpCommand::ConfigureAgent { agent, mcp_servers }),
        );
    }

    fn persist_config(&mut self) -> Result<PathBuf, String> {
        let cfg = HaruConfig {
            active_agent: self.active_agent_id.clone(),
            locale: self.locale_pref.to_config_value().map(str::to_owned),
            agents: self.configured_agents.clone(),
            mcp_servers: self.mcp_servers.clone(),
            interaction: self.interaction,
        };
        match cfg.save(self.config_path.as_deref()) {
            Ok(path) => {
                self.settings_notice = None;
                self.sync_popover_hit_height();
                Ok(path)
            }
            Err(err) => {
                let message = err.to_string();
                self.settings_notice = Some(Arc::from(message.as_str()));
                self.sync_popover_hit_height();
                Err(message)
            }
        }
    }

    fn status_tab_body_height_pt(&self) -> f64 {
        let agent_count = self.agents.len();
        let reaction_h = if self.last_reaction.is_some() {
            19.0
        } else {
            0.0
        };
        let cache_hint_h = if self.latest_cache.as_ref().is_some_and(|c| c.below_target) {
            18.0
        } else {
            0.0
        };
        let actions_h = if self.avatar.mode() == StageMode::Hidden {
            88.0
        } else {
            118.0
        };
        let agents_h = if agent_count == 0 {
            empty_agents_height_pt(&self.copy.no_agent_configured, 268.0)
        } else {
            list_rows_height_pt(agent_count, 112.0)
        };
        65.0 + reaction_h + cache_hint_h + agents_h + actions_h
    }

    fn settings_tab_body_height_pt(&self) -> f64 {
        let agent_count = self.agents.len();
        let has_command = self
            .active_agent_id
            .as_deref()
            .is_some_and(|id| self.agents.iter().any(|agent| agent.id == id));
        let cmd_h = if has_command { 31.0 } else { 0.0 };
        let notice_h = if self.settings_notice.is_some() {
            21.0
        } else {
            0.0
        };
        let agents_h = if agent_count == 0 {
            empty_agents_height_pt(&self.copy.no_agent_configured, 268.0)
        } else {
            list_rows_height_pt(agent_count, 96.0)
        };
        218.0 + agents_h + cmd_h + notice_h
    }

    fn interpolated_tab_body_height_pt(&self) -> f64 {
        let status_h = self.status_tab_body_height_pt();
        let settings_h = self.settings_tab_body_height_pt();
        // Hold the taller height under reduced motion until the outgoing pane finishes fading out.
        if self.effective_reduced_motion()
            && self.panel_motion.status_tab_alpha.value() > 0.004
            && self.panel_motion.settings_tab_alpha.value() > 0.004
        {
            return status_h.max(settings_h);
        }
        let slide = self.panel_motion.tab_pane_slide.value().clamp(0.0, 1.0);
        (settings_h - status_h).mul_add(slide, status_h)
    }

    const fn effective_reduced_motion(&self) -> bool {
        match self.interaction.reduced_motion {
            Some(reduced) => reduced,
            None => self.system_reduced_motion,
        }
    }

    fn sync_effective_reduced_motion(&mut self) {
        self.system_reduced_motion = self.backend.prefers_reduced_motion();
        let reduced = self.effective_reduced_motion();
        self.notch_host.set_reduced_motion(reduced);
        self.avatar.set_reduced_motion(reduced);
    }

    fn has_interactive_animation(&self) -> bool {
        self.notch_host.is_animating()
            || self.panel_motion.is_animating()
            || self.avatar.has_non_orbit_animation()
    }

    fn sync_popover_hit_height(&mut self) {
        // Container padding + header + hairline + vertical gaps measured from Taffy.
        let chrome = 73.0;
        let body = self.interpolated_tab_body_height_pt();
        self.notch_host.set_popover_hit_height(chrome + body + 4.0);
    }

    fn sync_menu_hit_height(&mut self) {
        let below_target = self.latest_cache.as_ref().is_some_and(|c| c.below_target);
        let height = estimate_menu_height_pt(
            self.agents.len(),
            &self.copy.no_agent_configured,
            self.avatar.mode() == StageMode::WindowPerch,
            below_target,
            self.last_reaction.is_some(),
        );
        self.avatar.set_menu_hit_height(height);
    }

    fn sync_reply_hit_height(&mut self) {
        let Some(reply) = self.reply.as_ref() else {
            self.avatar.set_reply_hit_height(64.0);
            return;
        };
        let lines = if self.reply_text_buf.is_empty() {
            0
        } else {
            estimated_wrapped_lines(&self.reply_text_buf, 260.0, 8.4, 13.5, 9)
        };
        let text_h = f64::from(lines) * 18.0;
        let tool_h = if reply.tool_line.as_deref().is_some_and(|s| !s.is_empty()) {
            19.0
        } else {
            0.0
        };
        let status_h = if reply.was_cancelled { 24.0 } else { 0.0 };
        // ReplyCard caps visual height at 180px (`max-h-[180px]`), leaving a 4pt rounding margin.
        self.avatar
            .set_reply_hit_height((20.0 + text_h + tool_h + status_h).clamp(44.0, 184.0));
    }

    fn sync_permission_hit_height(&mut self) {
        #[expect(
            clippy::cast_precision_loss,
            reason = "permission choice count fits exactly in f64"
        )]
        let height = self.permission_queue.front().map_or(108.0, |prompt| {
            (prompt.choices.len() as f64).mul_add(34.0, 88.0)
        });
        self.avatar.set_permission_hit_height(height);
    }

    fn update_avatar_display_bounds(&mut self, pt: Point2) {
        let usable = self.backend.usable_screen_bounds_at(Point::new(pt.x, pt.y));
        self.avatar.set_active_display_bounds(Rect2::new(
            usable.x,
            usable.y,
            usable.width,
            usable.height,
        ));
    }

    fn open_notch_popover(&mut self, tab: NotchPopoverTab) {
        self.sync_effective_reduced_motion();
        let was_visible = self.notch_host.popover_visible();
        let tab_changed = self.popover_tab != tab;
        self.popover_tab = tab;
        if !was_visible {
            self.panel_motion.snap_for_open(
                tab,
                self.vision_mode,
                self.interaction.detach_distance_pt,
                self.interaction.reduced_motion,
                self.locale_pref,
            );
        } else if tab_changed {
            self.panel_motion
                .set_tab(tab, self.effective_reduced_motion());
        }
        self.panel_motion.popover_opened_at = Some(Instant::now());
        self.sync_popover_hit_height();
        self.notch_host.set_popover_open(true);
    }

    fn close_notch_popover(&mut self) {
        self.notch_host.set_popover_open(false);
        self.panel_motion.popover_opened_at = None;
        let _ = self.panel_motion.clear_hover();
        let _ = self.panel_motion.set_pressed(None);
    }

    fn open_avatar_menu(&mut self) {
        self.sync_effective_reduced_motion();
        if self.avatar.perch_ui() == PerchUiState::ComposerOpen {
            self.set_avatar_perch_ui(PerchUiState::Idle);
        }
        self.sync_menu_hit_height();
        self.avatar.set_menu_open(true);
        self.panel_motion.menu_opened_at = Some(Instant::now());
    }

    fn rebuild_agent_caches(&mut self) {
        let (options, command) = build_agent_caches(&self.agents, self.active_agent_id.as_deref());
        self.cached_agent_options = options;
        self.cached_active_agent_command = command;
    }

    fn rebuild_target_label(&mut self) {
        self.cached_target_label = self
            .anchored_target
            .as_ref()
            .map_or_else(empty_shared_str, |target| {
                Arc::from(format_target_label(target))
            });
    }

    fn rebuild_mood_label(&mut self) {
        self.cached_mood_label = Arc::from(
            self.catalog
                .messages
                .mood_label(self.companion_state.mood()),
        );
    }

    fn set_ime_preedit(&mut self, text: &str) {
        self.ime_preedit = if text.is_empty() {
            empty_shared_str()
        } else {
            Arc::from(text)
        };
    }

    fn clear_ime_preedit(&mut self) {
        self.ime_preedit = empty_shared_str();
    }

    fn clear_reply(&mut self) {
        self.reply = None;
        self.reply_text_buf.clear();
        self.reply_text_dirty = false;
    }

    fn flush_reply_text_snapshot(&mut self) {
        if !self.reply_text_dirty {
            return;
        }
        self.reply_text_dirty = false;
        if let Some(reply) = self.reply.as_mut() {
            reply.text = if self.reply_text_buf.is_empty() {
                empty_shared_str()
            } else {
                Arc::from(self.reply_text_buf.as_str())
            };
        }
    }

    fn has_visible_reply(&self) -> bool {
        !self.reply_text_buf.is_empty()
            || self
                .reply
                .as_ref()
                .and_then(|reply| reply.tool_line.as_deref())
                .is_some_and(|line| !line.is_empty())
    }

    fn set_avatar_perch_ui(&mut self, next: PerchUiState) {
        let was_composer = self.avatar.perch_ui() == PerchUiState::ComposerOpen;
        self.avatar.set_perch_ui(next);
        if was_composer && next != PerchUiState::ComposerOpen {
            self.composer_focus_requested = false;
            self.clear_ime_preedit();
        }
    }

    fn open_composer(&mut self) {
        self.sync_effective_reduced_motion();
        self.schedule_speculative_capture();
        self.avatar.set_perch_ui(PerchUiState::ComposerOpen);
        self.composer_focus_requested = true;
    }

    fn composer_caret_rect(&self) -> Option<haru_platform::Rect> {
        let snap = self.avatar.snapshot();
        if snap.mode != StageMode::WindowPerch
            || snap.occluded
            || snap.perch_ui != PerchUiState::ComposerOpen
        {
            return None;
        }
        let (_, _, adv_pt) = visible_composer_window(self.draft.raw_str(), &self.ime_preedit);
        let caret_x = (snap.bar_center.x - 140.0 + adv_pt)
            .clamp(snap.bar_center.x - 140.0, snap.bar_center.x + 112.0);
        let hood_top_y = if snap.above_rim {
            snap.rim_y - 34.0
        } else {
            snap.rim_y
        };
        Some(haru_platform::Rect::new(caret_x, hood_top_y, 2.0, 40.0))
    }

    fn append_composer_commit(&mut self, text: &str) -> Dirty {
        let cleared_preedit = !self.ime_preedit.is_empty();
        self.clear_ime_preedit();
        if self.avatar.perch_ui() == PerchUiState::ComposerOpen && !text.is_empty() {
            let single_line = text.replace(['\r', '\n'], " ");
            self.draft.push_str(&single_line);
            return Dirty::AVATAR;
        }
        Dirty {
            notch: false,
            avatar: cleared_preedit,
        }
    }

    fn paste_into_composer(&mut self, text: &str) -> Dirty {
        if self.avatar.perch_ui() != PerchUiState::ComposerOpen {
            return Dirty::NONE;
        }
        let single_line = text.replace(['\r', '\n'], " ");
        if single_line.is_empty() {
            return Dirty::NONE;
        }
        self.draft.push_str(&single_line);
        Dirty::AVATAR
    }

    #[cfg(target_os = "macos")]
    fn handle_composer_input(&mut self, event: haru_platform::macos::ComposerInputEvent) -> Dirty {
        use haru_platform::macos::ComposerInputEvent;

        match event {
            ComposerInputEvent::Commit(text) => self.append_composer_commit(&text),
            ComposerInputEvent::Preedit(text) => {
                if self.avatar.perch_ui() == PerchUiState::ComposerOpen
                    || !self.ime_preedit.is_empty()
                {
                    self.set_ime_preedit(&text);
                    Dirty::AVATAR
                } else {
                    Dirty::NONE
                }
            }
            ComposerInputEvent::Submit => {
                if self.avatar.perch_ui() == PerchUiState::ComposerOpen
                    && self.ime_preedit.is_empty()
                    && self.submit_prompt()
                {
                    Dirty::AVATAR
                } else {
                    Dirty::NONE
                }
            }
            ComposerInputEvent::Cancel => self.handle_escape(),
            ComposerInputEvent::Backspace => {
                if self.avatar.perch_ui() == PerchUiState::ComposerOpen
                    && self.ime_preedit.is_empty()
                    && self.draft.pop().is_some()
                {
                    Dirty::AVATAR
                } else {
                    Dirty::NONE
                }
            }
            ComposerInputEvent::ClearDraft => {
                if self.avatar.perch_ui() == PerchUiState::ComposerOpen
                    && self.ime_preedit.is_empty()
                    && !self.draft.is_empty()
                {
                    self.draft.clear();
                    Dirty::AVATAR
                } else {
                    Dirty::NONE
                }
            }
            ComposerInputEvent::OpenSettings => {
                self.open_settings_tab();
                Dirty::NOTCH
            }
            ComposerInputEvent::Blurred => {
                if self.avatar.perch_ui() == PerchUiState::ComposerOpen {
                    self.restore_perch_ui();
                    Dirty::AVATAR
                } else {
                    Dirty::NONE
                }
            }
            ComposerInputEvent::Paste => Dirty::NONE,
        }
    }

    fn close_avatar_menu(&mut self) {
        self.avatar.set_menu_open(false);
        self.panel_motion.menu_opened_at = None;
        if self.avatar.mode() == StageMode::WindowPerch {
            self.restore_perch_ui();
        }
    }

    fn open_settings_tab(&mut self) {
        self.open_notch_popover(NotchPopoverTab::Settings);
    }

    #[cfg(not(target_os = "macos"))]
    fn toggle_notch_settings_popover(&mut self) {
        if self.notch_host.popover_open() {
            self.close_notch_popover();
        } else {
            self.open_settings_tab();
        }
    }

    fn open_config_in_editor(&mut self) {
        let Some(raw_path) = self.config_path.clone().or_else(config_file_path) else {
            self.settings_notice = Some(Arc::from("unable to determine config file path"));
            return;
        };
        let path = match path::absolute(&raw_path) {
            Ok(abs) => abs,
            Err(err) => {
                self.settings_notice = Some(Arc::from(err.to_string()));
                return;
            }
        };
        match fs::symlink_metadata(&path) {
            Err(err) if err.kind() == io::ErrorKind::NotFound => {
                if self.persist_config().is_err() {
                    return;
                }
            }
            Err(err) => {
                self.settings_notice = Some(Arc::from(err.to_string()));
                return;
            }
            Ok(meta) if !meta.is_file() => {
                self.settings_notice = Some(Arc::from(
                    haru_core::ConfigError::NotRegularFile.to_string(),
                ));
                return;
            }
            Ok(_) => {}
        }
        #[cfg(target_os = "macos")]
        let spawn_result = process::Command::new("/usr/bin/open")
            .arg("-t")
            .arg(&path)
            .spawn();
        #[cfg(not(target_os = "macos"))]
        let spawn_result = process::Command::new("xdg-open").arg(&path).spawn();
        match spawn_result {
            Ok(mut child) => {
                self.settings_notice = None;
                drop(
                    thread::Builder::new()
                        .name("haru-open-reap".to_owned())
                        .spawn(move || drop(child.wait())),
                );
            }
            Err(err) => self.settings_notice = Some(Arc::from(err.to_string())),
        }
    }

    fn reload_config(&mut self) {
        let config = match HaruConfig::load_or_default(self.config_path.as_deref()) {
            Ok(cfg) => cfg,
            Err(err) => {
                self.settings_notice = Some(Arc::from(err.to_string()));
                self.sync_popover_hit_height();
                return;
            }
        };
        let prev_profile = self
            .active_agent_id
            .as_deref()
            .and_then(|id| self.agents.iter().find(|agent| agent.id == id).cloned());
        let prev_mcp = self.mcp_servers.clone();

        self.configured_agents.clone_from(&config.agents);
        self.agents = if config.agents.is_empty() {
            discover_installed_agents()
        } else {
            config.agents
        };
        self.active_agent_id = config
            .active_agent
            .filter(|id| self.agents.iter().any(|agent| &agent.id == id))
            .or_else(|| self.agents.first().map(|agent| agent.id.clone()));
        self.mcp_servers = config.mcp_servers;
        self.interaction = config.interaction;
        self.notch_host
            .set_detach_distance_pt(self.interaction.detach_distance_pt);
        self.sync_effective_reduced_motion();
        self.vision_mode = if self.interaction.attach_window_screenshot {
            VisionMode::Auto
        } else {
            VisionMode::Off
        };
        self.warm_cache = WarmFrameCache::new(Duration::from_millis(
            self.interaction.speculative_capture_ttl_ms,
        ));
        self.warm_cache_quality = None;
        self.locale_pref = LocalePrefVm::from_config(config.locale.as_deref());
        let (catalog, copy) = resolve_catalog_and_copy(self.locale_pref);
        self.catalog = catalog;
        self.copy = copy;
        self.rebuild_agent_caches();
        self.rebuild_mood_label();

        let next_profile = self
            .active_agent_id
            .as_deref()
            .and_then(|id| self.agents.iter().find(|agent| agent.id == id).cloned());
        if next_profile != prev_profile || self.mcp_servers != prev_mcp {
            if let Some(target) = self.anchored_target.as_ref() {
                drop(self.acp.send(AcpCommand::CancelActiveTurn {
                    window_id: target.window_id,
                }));
            }
            self.reset_agent_turn_state();
            if let Some(profile) = next_profile.as_ref() {
                self.send_configure_agent(profile);
                if let Some(target) = self.anchored_target.clone() {
                    drop(self.acp.send(AcpCommand::PrewarmAnchor { target }));
                }
            }
        }
        self.settings_notice = None;
        self.inline_notice = self
            .active_agent_id
            .is_none()
            .then(|| Arc::from(self.copy.no_agent_configured.as_str()));
        self.panel_motion.sync_targets(
            self.vision_mode,
            self.interaction.detach_distance_pt,
            self.interaction.reduced_motion,
            self.locale_pref,
        );
        let _ = self.panel_motion.clear_hover();
        self.sync_popover_hit_height();
        self.sync_menu_hit_height();
    }

    fn store_warm_frame(&mut self, payload: WarmFramePayload) {
        if payload.epoch == self.submission_epoch
            && self
                .anchored_target
                .as_ref()
                .is_some_and(|target| target.window_id == payload.frame.window_id.0)
        {
            self.warm_cache_quality = Some(payload.quality);
            self.warm_cache.store(payload.frame);
        }
    }

    fn fail_submission(&mut self, message: impl Into<Arc<str>>) {
        self.inline_notice = Some(message.into());
        self.exit_working_ui();
    }

    fn send_submit_or_steer(&mut self, cmd: AcpCommand) -> bool {
        if !self.acp_available {
            self.fail_submission("ACP event forwarder unavailable");
            return false;
        }
        if let Err(err) = self.acp.send(cmd) {
            self.fail_submission(err.to_string());
            return false;
        }
        true
    }

    fn handle_capture_ready(&mut self, result: CaptureResult) -> Dirty {
        if result.epoch != self.submission_epoch {
            return Dirty::NONE;
        }
        let changed = if let Some(message) = result.error
            && self
                .anchored_target
                .as_ref()
                .is_some_and(|target| target.window_id == result.target.window_id)
        {
            self.inline_notice = Some(Arc::from(message));
            Dirty::AVATAR
        } else {
            Dirty::NONE
        };
        if !self.send_submit_or_steer(AcpCommand::SubmitOrSteer {
            target: result.target,
            prompt: result.prompt,
            frame: result.frame,
            visual_tile_threshold: result.visual_tile_threshold,
        }) {
            return Dirty::AVATAR;
        }
        changed
    }

    fn record_visit(&mut self, visit: VisitKind, target: ReactionTarget) {
        let today = current_date_string();
        if let Some(path) = self.state_path.as_deref() {
            match State::record_visit_at(path, &today, visit) {
                Ok(next) => self.companion_state = next,
                Err(_) => self.companion_state = self.companion_state.record_visit(&today, visit),
            }
        } else {
            self.companion_state = self.companion_state.record_visit(&today, visit);
        }
        self.rebuild_mood_label();
        match target {
            ReactionTarget::NotchHost => {
                self.notch_host
                    .trigger_happy_bounce(HAPPY_EYES_DURATION_SECS);
            }
            ReactionTarget::Avatar => {
                if self.avatar.mode() == StageMode::Hidden {
                    self.notch_host
                        .trigger_happy_bounce(HAPPY_EYES_DURATION_SECS);
                } else {
                    self.avatar.trigger_happy_bounce(HAPPY_EYES_DURATION_SECS);
                }
            }
        }
        let next_reaction = match visit {
            VisitKind::Pat => Some(self.pick_distinct_reaction(&self.catalog.pat_flavors)),
            VisitKind::Feed => Some(self.pick_distinct_reaction(&self.catalog.feed_flavors)),
            VisitKind::Summon => None,
        };
        if let Some(line) = next_reaction {
            self.last_reaction = Some(Arc::from(line));
            self.sync_popover_hit_height();
            self.sync_menu_hit_height();
        }
    }

    fn pick_distinct_reaction(&self, pool: &[&'static str]) -> &'static str {
        let first = pool.first().copied().unwrap_or("meow.");
        if pool.len() <= 1 {
            return first;
        }
        let mut pick = match pool {
            _ if std::ptr::eq(pool, self.catalog.feed_flavors.as_slice()) => {
                self.catalog.random_feed_reaction()
            }
            _ => self.catalog.random_pat_reaction(),
        };
        if self.last_reaction.as_deref() == Some(pick)
            && let Some(pos) = pool.iter().position(|entry| *entry == pick)
        {
            pick = pool[(pos + 1) % pool.len()];
        }
        pick
    }

    #[cfg(not(target_os = "macos"))]
    fn toggle_menu(&mut self) {
        if self.avatar.snapshot().menu_open {
            self.close_avatar_menu();
        } else {
            self.open_avatar_menu();
        }
    }

    fn drain_acp_events(&mut self) -> Dirty {
        let mut dirty = Dirty::NONE;
        while let Ok(event) = self.acp_rx.try_recv() {
            dirty = dirty.or(self.apply_acp_event_deferred(event));
        }
        self.flush_reply_text_snapshot();
        dirty
    }

    fn should_accept_turn_event(&self, window_id: u32, turn_generation: u64) -> bool {
        let anchored_window = self.anchored_target.as_ref().map(|target| target.window_id);
        anchored_window == Some(window_id)
            && turn_generation >= self.active_turn_generation
            && self
                .suppress_events_up_to
                .is_none_or(|suppressed| turn_generation > suppressed)
    }

    fn sync_reply_visible(&mut self) {
        let visible = self.has_visible_reply();
        self.avatar.set_reply_visible(visible);
    }

    fn restore_perch_ui(&mut self) {
        let next = if !self.permission_queue.is_empty() {
            PerchUiState::PermissionPrompt
        } else if self.turn_in_flight {
            PerchUiState::Working
        } else if self.has_visible_reply() {
            PerchUiState::ReplyVisible
        } else {
            PerchUiState::Idle
        };
        self.set_avatar_perch_ui(next);
    }

    fn exit_working_ui(&mut self) {
        self.turn_in_flight = false;
        self.avatar.set_turn_in_flight(false);
        if self.avatar.perch_ui() == PerchUiState::Working
            || (self.avatar.perch_ui() == PerchUiState::ReplyVisible && !self.has_visible_reply())
        {
            self.restore_perch_ui();
        }
    }

    #[cfg(test)]
    fn apply_acp_event(&mut self, event: AcpEvent) -> Dirty {
        let dirty = self.apply_acp_event_deferred(event);
        self.flush_reply_text_snapshot();
        dirty
    }

    fn apply_acp_event_deferred(&mut self, event: AcpEvent) -> Dirty {
        let anchored_window = self.anchored_target.as_ref().map(|target| target.window_id);
        let dirty = match event {
            AcpEvent::AgentReady {
                agent_id,
                supports_images,
            } => {
                if self.active_agent_id.as_deref() != Some(agent_id.as_str()) {
                    return Dirty::NONE;
                }
                self.agent_supports_images = supports_images;
                self.inline_notice = None;
                Dirty::BOTH
            }
            AcpEvent::OperationUpdate {
                window_id,
                turn_generation,
                phase,
                status_line,
                text_delta,
            } => {
                if self.apply_operation_update(
                    window_id,
                    turn_generation,
                    phase,
                    status_line,
                    text_delta,
                ) {
                    Dirty::AVATAR
                } else {
                    Dirty::NONE
                }
            }
            AcpEvent::PermissionRequested {
                request_id,
                window_id,
                turn_generation,
                title,
                choices,
            } => {
                if !self.should_accept_turn_event(window_id, turn_generation) {
                    return Dirty::NONE;
                }
                self.permission_queue.push_back(PermissionPromptVm {
                    request_id,
                    title: Arc::from(title),
                    choices: choices
                        .into_iter()
                        .map(|choice| PermissionChoiceVm {
                            option_id: Arc::from(choice.option_id),
                            label: Arc::from(choice.label),
                            is_allow: choice.is_allow,
                        })
                        .collect(),
                    selected_option_id: None,
                });
                // Defer prompting while typing so an async permission request cannot steal focus.
                if self.avatar.perch_ui() == PerchUiState::ComposerOpen {
                    return Dirty::NONE;
                }
                self.sync_permission_hit_height();
                self.set_avatar_perch_ui(PerchUiState::PermissionPrompt);
                Dirty::AVATAR
            }
            AcpEvent::CacheTelemetry {
                window_id,
                snapshot,
            } => {
                if anchored_window != Some(window_id) {
                    return Dirty::NONE;
                }
                self.latest_cache = Some(snapshot);
                self.sync_popover_hit_height();
                self.sync_menu_hit_height();
                Dirty::BOTH
            }
            AcpEvent::Error { window_id, message } => self.apply_acp_error(window_id, message),
        };
        if dirty.avatar {
            self.sync_reply_visible();
        }
        dirty
    }

    fn apply_acp_error(&mut self, window_id: Option<u32>, message: String) -> Dirty {
        let anchored_window = self.anchored_target.as_ref().map(|target| target.window_id);
        if window_id.is_some() && window_id != anchored_window {
            return Dirty::NONE;
        }
        self.flush_reply_text_snapshot();
        let message_shared: Arc<str> = Arc::from(message);
        self.inline_notice = Some(Arc::clone(&message_shared));
        if window_id.is_none() {
            self.agent_supports_images = false;
            self.permission_queue.clear();
            self.pending_permission_hold = None;
            self.sync_permission_hit_height();
            self.suppress_events_up_to = Some(self.active_turn_generation);
        }
        if self.anchored_target.is_some() {
            let reply = self.reply.get_or_insert_with(|| ReplyCardVm {
                text: empty_shared_str(),
                tool_line: None,
                is_streaming: false,
                was_cancelled: false,
            });
            if reply.text.is_empty() {
                self.reply_text_buf.clear();
                self.reply_text_buf.push_str(&message_shared);
                self.reply_text_dirty = false;
                reply.text = message_shared;
            }
            reply.is_streaming = false;
            reply.tool_line = None;
        }
        self.exit_working_ui();
        if window_id.is_none() && self.avatar.mode() == StageMode::WindowPerch {
            self.restore_perch_ui();
        }
        Dirty::BOTH
    }

    fn apply_operation_update(
        &mut self,
        window_id: u32,
        turn_generation: u64,
        phase: OperationPhase,
        status_line: Option<String>,
        text_delta: Option<String>,
    ) -> bool {
        if !self.should_accept_turn_event(window_id, turn_generation) {
            return false;
        }
        self.active_turn_generation = turn_generation;
        match phase {
            OperationPhase::Begin => {
                self.suppress_events_up_to = None;
                self.permission_queue.clear();
                self.pending_permission_hold = None;
                self.turn_in_flight = true;
                self.avatar.set_turn_in_flight(true);
                self.clear_reply();
                if self.avatar.perch_ui() != PerchUiState::ComposerOpen {
                    self.set_avatar_perch_ui(PerchUiState::Working);
                }
            }
            OperationPhase::Delta => {
                if let Some(delta) = text_delta
                    && !delta.is_empty()
                {
                    let reply = self.reply.get_or_insert_with(|| ReplyCardVm {
                        text: empty_shared_str(),
                        tool_line: None,
                        is_streaming: true,
                        was_cancelled: false,
                    });
                    self.reply_text_buf.push_str(&delta);
                    self.reply_text_dirty = true;
                    if let Some(line) = status_line {
                        reply.tool_line = (!line.is_empty()).then(|| Arc::from(line));
                    }
                    reply.is_streaming = true;
                    reply.was_cancelled = false;
                    if matches!(
                        self.avatar.perch_ui(),
                        PerchUiState::Idle | PerchUiState::Working
                    ) {
                        self.set_avatar_perch_ui(PerchUiState::ReplyVisible);
                    }
                } else if let Some(line) = status_line {
                    if !line.is_empty() {
                        let reply = self.reply.get_or_insert_with(|| ReplyCardVm {
                            text: empty_shared_str(),
                            tool_line: None,
                            is_streaming: true,
                            was_cancelled: false,
                        });
                        reply.tool_line = Some(Arc::from(line));
                        reply.is_streaming = true;
                        reply.was_cancelled = false;
                        if matches!(
                            self.avatar.perch_ui(),
                            PerchUiState::Idle | PerchUiState::Working
                        ) {
                            self.set_avatar_perch_ui(PerchUiState::ReplyVisible);
                        }
                    } else if let Some(reply) = self.reply.as_mut() {
                        reply.tool_line = None;
                        self.sync_reply_visible();
                        if !self.has_visible_reply()
                            && self.avatar.perch_ui() == PerchUiState::ReplyVisible
                        {
                            self.restore_perch_ui();
                        }
                    }
                }
            }
            OperationPhase::Ready => {
                if let Some(reply) = self.reply.as_mut() {
                    reply.is_streaming = false;
                    reply.tool_line = None;
                }
                self.avatar
                    .trigger_happy_eyes(COMPLETION_HAPPY_DURATION_SECS);
                self.exit_working_ui();
            }
            OperationPhase::Cancelled => {
                self.permission_queue.clear();
                self.pending_permission_hold = None;
                if let Some(reply) = self.reply.as_mut() {
                    reply.is_streaming = false;
                    reply.was_cancelled = true;
                    reply.tool_line = status_line.map(Arc::from);
                }
                self.exit_working_ui();
                self.sync_permission_or_reply_ui();
            }
        }
        true
    }

    fn apply_vision_mode(&mut self, mode: VisionMode, persist: bool) {
        self.vision_mode = mode;
        self.interaction.attach_window_screenshot = mode != VisionMode::Off;
        if matches!(mode, VisionMode::Auto | VisionMode::Hd) {
            self.schedule_speculative_capture();
        } else {
            self.capture_queue.clear_warm();
            self.warm_cache.invalidate();
            self.warm_cache_quality = None;
        }
        if persist {
            drop(self.persist_config());
        }
        self.panel_motion.sync_targets(
            self.vision_mode,
            self.interaction.detach_distance_pt,
            self.interaction.reduced_motion,
            self.locale_pref,
        );
    }

    fn handle_action(&mut self, action: UiAction) -> Dirty {
        match action {
            UiAction::CycleVision => {
                self.apply_vision_mode(self.vision_mode.next(), false);
                Dirty::BOTH
            }
            UiAction::DismissReply => {
                self.clear_reply();
                self.sync_reply_visible();
                if self.avatar.perch_ui() == PerchUiState::ReplyVisible {
                    self.restore_perch_ui();
                }
                Dirty::AVATAR
            }
            UiAction::SelectPermission {
                request_id,
                option_id,
            } => {
                if self.start_permission_hold(request_id, &option_id) {
                    Dirty::AVATAR
                } else {
                    Dirty::NONE
                }
            }
            UiAction::SelectAgent(agent_id) => self.select_agent(&agent_id),
            UiAction::Feed(target) => {
                self.record_visit(VisitKind::Feed, target);
                if target == ReactionTarget::Avatar && self.avatar.snapshot().menu_open {
                    self.close_avatar_menu();
                }
                Dirty::BOTH
            }
            UiAction::ReturnNotch | UiAction::RecallAvatar => {
                self.close_notch_popover();
                self.close_avatar_menu();
                self.clear_anchor_and_return_home();
                Dirty::BOTH
            }
            UiAction::ResetSession => {
                self.reset_active_session();
                Dirty::BOTH
            }
            UiAction::OpenSettings => {
                self.close_avatar_menu();
                self.open_settings_tab();
                Dirty::BOTH
            }
            UiAction::Quit => Dirty::NONE,
            other => self.handle_popover_action(&other),
        }
    }

    fn handle_popover_action(&mut self, action: &UiAction) -> Dirty {
        match *action {
            UiAction::SelectPopoverTab(tab) => {
                if self.popover_tab != tab {
                    self.popover_tab = tab;
                    self.panel_motion
                        .set_tab(tab, self.effective_reduced_motion());
                }
                self.sync_popover_hit_height();
                self.notch_host.set_popover_open(true);
                Dirty::NOTCH
            }
            UiAction::ClosePopover => {
                self.close_notch_popover();
                Dirty::NOTCH
            }
            UiAction::SetVision(mode) => {
                self.apply_vision_mode(mode, true);
                Dirty::BOTH
            }
            UiAction::SetDetachDistance(distance_pt) => {
                self.interaction.detach_distance_pt = distance_pt;
                self.notch_host.set_detach_distance_pt(distance_pt);
                self.sync_panel_motion_targets();
                drop(self.persist_config());
                Dirty::NOTCH
            }
            UiAction::SetMotionPref(pref) => {
                let reduced_opt = match pref {
                    MotionPrefVm::System => None,
                    MotionPrefVm::Standard => Some(false),
                    MotionPrefVm::Reduced => Some(true),
                };
                self.interaction.reduced_motion = reduced_opt;
                self.sync_effective_reduced_motion();
                self.sync_panel_motion_targets();
                drop(self.persist_config());
                Dirty::BOTH
            }
            UiAction::SetLocalePref(pref) => {
                self.locale_pref = pref;
                let (catalog, copy) = resolve_catalog_and_copy(pref);
                self.catalog = catalog;
                self.copy = copy;
                self.rebuild_mood_label();
                self.sync_panel_motion_targets();
                drop(self.persist_config());
                Dirty::BOTH
            }
            UiAction::OpenConfigFile => {
                self.open_config_in_editor();
                self.sync_popover_hit_height();
                Dirty::NOTCH
            }
            UiAction::ReloadConfig => {
                self.reload_config();
                Dirty::BOTH
            }
            UiAction::PressControl(control) => {
                if self.panel_motion.set_pressed(control) {
                    Dirty::NOTCH
                } else {
                    Dirty::NONE
                }
            }
            UiAction::HoverRow { group, index } => {
                if self.panel_motion.set_hover(group, index) {
                    Dirty::NOTCH
                } else {
                    Dirty::NONE
                }
            }
            _ => Dirty::NONE,
        }
    }

    const fn sync_panel_motion_targets(&mut self) {
        self.panel_motion.sync_targets(
            self.vision_mode,
            self.interaction.detach_distance_pt,
            self.interaction.reduced_motion,
            self.locale_pref,
        );
    }

    fn reset_active_session(&mut self) {
        self.submission_epoch = self.submission_epoch.saturating_add(1);
        if let Some(target) = self.anchored_target.clone() {
            drop(self.acp.send(AcpCommand::ResetWorkspaceSession { target }));
        }
        self.clear_reply();
        self.sync_reply_visible();
        self.permission_queue.clear();
        self.pending_permission_hold = None;
        self.sync_permission_hit_height();
        self.suppress_events_up_to = Some(self.active_turn_generation);
        self.turn_in_flight = false;
        self.avatar.set_turn_in_flight(false);
        if matches!(
            self.avatar.perch_ui(),
            PerchUiState::PermissionPrompt | PerchUiState::Working | PerchUiState::ReplyVisible
        ) {
            self.restore_perch_ui();
        }
        self.latest_cache = None;
        self.capture_queue.clear_warm();
        self.warm_cache.invalidate();
        self.warm_cache_quality = None;
        self.close_avatar_menu();
    }

    fn submit_prompt(&mut self) -> bool {
        let prompt = self.draft.trim().to_owned();
        if prompt.is_empty() || self.active_agent_id.is_none() {
            return false;
        }
        let Some(target) = self.anchored_target.clone() else {
            return false;
        };
        if !self.acp_available {
            self.fail_submission("ACP event forwarder unavailable");
            return true;
        }

        self.submission_epoch = self.submission_epoch.saturating_add(1);
        self.draft.clear();
        self.clear_ime_preedit();
        self.inline_notice = None;
        self.suppress_events_up_to = Some(self.active_turn_generation);
        self.permission_queue.clear();
        self.pending_permission_hold = None;
        self.clear_reply();
        self.sync_reply_visible();
        self.turn_in_flight = true;
        self.avatar.set_turn_in_flight(true);
        self.set_avatar_perch_ui(PerchUiState::Working);

        if self.vision_mode == VisionMode::Off || !self.agent_supports_images {
            let _ = self.send_submit_or_steer(AcpCommand::SubmitOrSteer {
                target,
                prompt,
                frame: None,
                visual_tile_threshold: self.interaction.visual_change_tile_threshold,
            });
            return true;
        }

        let required_quality = match self.vision_mode {
            VisionMode::Auto => CaptureQuality::Fast(self.interaction.fast_screenshot_edge_px),
            VisionMode::Hd => CaptureQuality::Hd(self.interaction.hd_screenshot_edge_px),
            VisionMode::Off => return true,
        };
        let force_hd = matches!(self.vision_mode, VisionMode::Hd);
        let warm_matches = self
            .warm_cache_quality
            .is_some_and(|cached| match required_quality {
                CaptureQuality::Fast(edge) => match cached {
                    CaptureQuality::Fast(cached_edge) | CaptureQuality::Hd(cached_edge) => {
                        cached_edge >= edge
                    }
                },
                CaptureQuality::Hd(edge) => {
                    matches!(cached, CaptureQuality::Hd(cached_edge) if cached_edge >= edge)
                }
            });
        if warm_matches
            && let Some(warm) = self
                .warm_cache
                .get_fresh(WindowId(target.window_id), Instant::now())
        {
            let frame = PromptFrame {
                dhash64: warm.fingerprint.dhash64,
                tiles_16x16: warm.fingerprint.tiles_16x16,
                png_bytes: warm.png_bytes.clone(),
                force_hd,
            };
            let _ = self.send_submit_or_steer(AcpCommand::SubmitOrSteer {
                target,
                prompt,
                frame: Some(frame),
                visual_tile_threshold: self.interaction.visual_change_tile_threshold,
            });
        } else if self.capture_worker_available && self.backend.can_capture_without_prompt() {
            self.capture_queue.push_submit(CaptureSubmitJob {
                epoch: self.submission_epoch,
                window_id: WindowId(target.window_id),
                quality: required_quality,
                target,
                prompt,
                force_hd,
                visual_tile_threshold: self.interaction.visual_change_tile_threshold,
            });
        } else {
            let _ = self.send_submit_or_steer(AcpCommand::SubmitOrSteer {
                target,
                prompt,
                frame: None,
                visual_tile_threshold: self.interaction.visual_change_tile_threshold,
            });
        }
        true
    }

    fn schedule_speculative_capture(&self) {
        if self.vision_mode == VisionMode::Off
            || !self.agent_supports_images
            || !self.capture_worker_available
            || !self.backend.can_capture_without_prompt()
        {
            return;
        }
        let Some(target) = self.anchored_target.as_ref() else {
            return;
        };
        let quality = match self.vision_mode {
            VisionMode::Auto => CaptureQuality::Fast(self.interaction.fast_screenshot_edge_px),
            VisionMode::Hd => CaptureQuality::Hd(self.interaction.hd_screenshot_edge_px),
            VisionMode::Off => return,
        };
        self.capture_queue
            .set_warm(self.submission_epoch, WindowId(target.window_id), quality);
    }

    fn select_permission_index(&mut self, index: usize) -> bool {
        let Some(prompt) = self.permission_queue.front() else {
            return false;
        };
        let request_id = prompt.request_id;
        let Some(choice) = prompt.choices.get(index) else {
            return false;
        };
        let option_id = Arc::clone(&choice.option_id);
        self.start_permission_hold(request_id, option_id.as_ref())
    }

    fn start_permission_hold(&mut self, request_id: u64, option_id: &str) -> bool {
        let Some(prompt) = self.permission_queue.front_mut() else {
            return false;
        };
        if prompt.request_id != request_id {
            return false;
        }
        let Some(choice) = prompt
            .choices
            .iter()
            .find(|choice| choice.option_id.as_ref() == option_id)
        else {
            return false;
        };
        prompt.selected_option_id = Some(Arc::clone(&choice.option_id));
        self.pending_permission_hold = Some((
            request_id,
            option_id.to_owned(),
            Instant::now() + PERMISSION_HOLD_DURATION,
        ));
        true
    }

    fn flush_permission_hold(&mut self) -> Dirty {
        let Some((_, _, deadline)) = &self.pending_permission_hold else {
            return Dirty::NONE;
        };
        if Instant::now() < *deadline {
            return Dirty::NONE;
        }
        let Some((request_id, option_id, _)) = self.pending_permission_hold.take() else {
            return Dirty::NONE;
        };
        drop(self.acp.send(AcpCommand::ResolvePermission {
            request_id,
            option_id: Some(option_id),
        }));
        self.permission_queue
            .retain(|prompt| prompt.request_id != request_id);
        self.sync_permission_or_reply_ui();
        Dirty::AVATAR
    }

    fn sync_permission_or_reply_ui(&mut self) {
        self.sync_permission_hit_height();
        if !self.permission_queue.is_empty() {
            self.set_avatar_perch_ui(PerchUiState::PermissionPrompt);
        } else if self.avatar.perch_ui() == PerchUiState::PermissionPrompt {
            let has_reply = self.has_visible_reply();
            let next = if self.turn_in_flight {
                PerchUiState::Working
            } else if has_reply {
                PerchUiState::ReplyVisible
            } else {
                PerchUiState::Idle
            };
            self.set_avatar_perch_ui(next);
        }
    }

    fn handle_notch_escape(&mut self) -> Dirty {
        if self.notch_host.popover_open() {
            self.close_notch_popover();
            Dirty::NOTCH
        } else {
            Dirty::NONE
        }
    }

    fn handle_escape(&mut self) -> Dirty {
        if self.notch_host.popover_open() {
            self.close_notch_popover();
            return Dirty::NOTCH;
        }
        if self.avatar.perch_ui() == PerchUiState::PermissionPrompt {
            if let Some(prompt) = self.permission_queue.pop_front() {
                drop(self.acp.send(AcpCommand::ResolvePermission {
                    request_id: prompt.request_id,
                    option_id: None,
                }));
                if self
                    .pending_permission_hold
                    .as_ref()
                    .is_some_and(|(id, ..)| *id == prompt.request_id)
                {
                    self.pending_permission_hold = None;
                }
            }
            self.sync_permission_or_reply_ui();
            return Dirty::AVATAR;
        }
        if matches!(
            self.avatar.perch_ui(),
            PerchUiState::MenuOpen | PerchUiState::ComposerOpen | PerchUiState::ReplyVisible
        ) || self.avatar.snapshot().menu_open
        {
            self.close_avatar_menu();
            return Dirty::AVATAR;
        }
        Dirty::NONE
    }

    fn reset_agent_turn_state(&mut self) {
        self.submission_epoch = self.submission_epoch.saturating_add(1);
        self.agent_supports_images = false;
        self.inline_notice = None;
        self.clear_reply();
        self.sync_reply_visible();
        self.permission_queue.clear();
        self.pending_permission_hold = None;
        self.sync_permission_hit_height();
        self.suppress_events_up_to = Some(self.active_turn_generation);
        self.turn_in_flight = false;
        self.avatar.set_turn_in_flight(false);
        if matches!(
            self.avatar.perch_ui(),
            PerchUiState::PermissionPrompt | PerchUiState::Working | PerchUiState::ReplyVisible
        ) {
            self.restore_perch_ui();
        }
        self.latest_cache = None;
        self.capture_queue.clear_warm();
        self.warm_cache.invalidate();
        self.warm_cache_quality = None;
    }

    fn select_agent(&mut self, agent_id: &str) -> Dirty {
        if self.active_agent_id.as_deref() == Some(agent_id) {
            self.close_avatar_menu();
            return Dirty::BOTH;
        }
        let Some(profile) = self
            .agents
            .iter()
            .find(|agent| agent.id == agent_id)
            .cloned()
        else {
            return Dirty::NONE;
        };
        self.active_agent_id = Some(profile.id.clone());
        self.rebuild_agent_caches();
        self.reset_agent_turn_state();
        self.send_configure_agent(&profile);
        if let Some(target) = self.anchored_target.clone() {
            drop(self.acp.send(AcpCommand::PrewarmAnchor { target }));
        }
        self.close_avatar_menu();
        if !self.configured_agents.is_empty() {
            drop(self.persist_config());
        }
        self.sync_popover_hit_height();
        Dirty::BOTH
    }

    #[cfg(target_os = "macos")]
    fn handle_pinch_off_spawn(&mut self, spawn: PinchOffSpawn, cursor: Point2) {
        if let Some(target) = self.anchored_target.as_ref() {
            drop(self.acp.send(AcpCommand::CancelActiveTurn {
                window_id: target.window_id,
            }));
        }
        self.clear_anchor_state();
        self.update_avatar_display_bounds(cursor);
        self.notch_host.cancel_return_anticipation();
        self.avatar.spawn_from_pinch_off(spawn, cursor);
        self.pointer_down_on_notch = false;
        self.notch_press_origin = None;
        self.pointer_down_on_avatar = true;
        self.perch_press_origin = None;
        self.last_tick = Instant::now();
    }

    #[cfg(target_os = "macos")]
    fn handle_pointer_event(&mut self, event: haru_platform::macos::PointerEvent) -> (Dirty, bool) {
        use haru_platform::macos::PointerEventKind;

        self.last_pointer = event.location;
        let pt = Point2::new(event.location.x, event.location.y);

        match event.kind {
            PointerEventKind::Moved => self.handle_pointer_moved(pt),
            PointerEventKind::LeftMouseDown => {
                (self.handle_left_mouse_down(pt, event.is_local), false)
            }
            PointerEventKind::LeftMouseDragged => (self.handle_left_mouse_dragged(pt), false),
            PointerEventKind::LeftMouseUp => (self.handle_left_mouse_up(event.location), false),
            PointerEventKind::RightMouseDown => {
                (self.handle_right_mouse_down(pt, event.is_local), false)
            }
            PointerEventKind::OtherMouseDown => (self.dismiss_outside_popovers(pt), false),
        }
    }

    #[cfg(target_os = "macos")]
    fn dismiss_outside_popovers(&mut self, pt: Point2) -> Dirty {
        let mut dirty = Dirty::NONE;
        if self.notch_host.popover_open() && !self.notch_host.contains_interactive_point(pt) {
            self.close_notch_popover();
            dirty.notch = true;
        }
        let avatar_snap = self.avatar.snapshot();
        if avatar_snap.mode == StageMode::WindowPerch
            && !avatar_snap.occluded
            && !self.avatar.contains_interactive_point(pt)
        {
            let menu_closed = avatar_snap.menu_open;
            if menu_closed {
                self.close_avatar_menu();
            }
            let prev_ui = self.avatar.perch_ui();
            let panel_closed = matches!(
                prev_ui,
                PerchUiState::ComposerOpen | PerchUiState::ReplyVisible
            );
            if panel_closed {
                self.restore_perch_ui();
            }
            dirty.avatar = menu_closed || self.avatar.perch_ui() != prev_ui;
        }
        dirty
    }

    #[cfg(target_os = "macos")]
    fn reconcile_hover_hit_tests(&mut self, pt: Point2) -> Dirty {
        let notch_hit =
            self.pointer_down_on_notch || self.notch_host.contains_interactive_point(pt);
        let notch_hover_cleared =
            self.notch_host.popover_open() && !notch_hit && self.panel_motion.clear_hover();
        let notch_changed =
            notch_hit != self.last_notch_hit_test.unwrap_or(false) || notch_hover_cleared;
        let avatar_snap = self.avatar.snapshot();
        let avatar_visible = avatar_snap.mode != StageMode::Hidden && !avatar_snap.occluded;
        let avatar_hit = avatar_visible
            && (self.pointer_down_on_avatar || self.avatar.contains_interactive_point(pt));
        let avatar_changed = avatar_hit != self.last_avatar_hit_test.unwrap_or(false);
        Dirty {
            notch: notch_changed,
            avatar: avatar_changed,
        }
    }

    #[cfg(target_os = "macos")]
    fn handle_pointer_moved(&mut self, pt: Point2) -> (Dirty, bool) {
        if self.notch_host.mode() == NotchHostMode::Pulling {
            if let Some(spawn) = self.notch_host.update_cursor(pt) {
                self.handle_pinch_off_spawn(spawn, pt);
                return (Dirty::BOTH, false);
            }
            return (Dirty::NONE, false);
        }
        if self.avatar.mode() == StageMode::FreeDrag {
            let _ = self.notch_host.update_cursor(pt);
            self.avatar.update_pointer(pt);
            self.sync_free_drag_merge_anticipation();
            return (Dirty::NONE, false);
        }

        let _ = self.notch_host.update_cursor(pt);
        self.avatar.update_pointer(pt);

        let hit_dirty = self.reconcile_hover_hit_tests(pt);
        if hit_dirty.notch || hit_dirty.avatar {
            return (hit_dirty, false);
        }

        let avatar_snap = self.avatar.snapshot();
        let avatar_visible = avatar_snap.mode != StageMode::Hidden && !avatar_snap.occluded;

        let notch_gaze_changed = self
            .notch_host
            .snapshot()
            .gaze_offset
            .distance_to(self.last_notch_gaze)
            >= GAZE_REDRAW_DELTA;
        let avatar_gaze_changed = avatar_visible
            && avatar_snap.bar_morph < 0.25
            && avatar_snap.gaze_offset.distance_to(self.last_avatar_gaze) >= GAZE_REDRAW_DELTA;
        if notch_gaze_changed || avatar_gaze_changed {
            let now = Instant::now();
            if now.saturating_duration_since(self.last_gaze_redraw) >= ANIMATION_FRAME_INTERVAL {
                return (Dirty::NONE, true);
            }
            self.pending_gaze_flush = Some(self.last_gaze_redraw + ANIMATION_FRAME_INTERVAL);
        }
        (Dirty::NONE, false)
    }

    #[cfg(target_os = "macos")]
    fn handle_left_mouse_down(&mut self, pt: Point2, is_local: bool) -> Dirty {
        if !is_local {
            return self.dismiss_outside_popovers(pt);
        }
        let mut dirty = Dirty::NONE;
        // Let clicks on an open ComposerBar spanning a narrow centered window reach the input.
        if !self.notch_host.popover_open()
            && self.avatar.mode() == StageMode::WindowPerch
            && !self.avatar.snapshot().occluded
            && self.avatar.perch_ui() == PerchUiState::ComposerOpen
            && self.avatar.bar_morph() >= 0.25
            && self.avatar.cat_hit_rect().contains(pt)
        {
            self.composer_focus_requested = true;
            return Dirty::AVATAR;
        }

        if self.notch_host.cat_hit_rect().contains(pt) {
            if self.avatar.snapshot().menu_open {
                self.close_avatar_menu();
                dirty.avatar = true;
            }
            self.pointer_down_on_notch = true;
            self.notch_press_origin = Some(pt);
            return dirty;
        }
        // Notch popover sits above the Avatar window; keep clicks inside it from hitting Avatar.
        if self
            .notch_host
            .popover_panel_rect()
            .is_some_and(|panel| panel.contains(pt))
        {
            return dirty;
        }

        let avatar_snap = self.avatar.snapshot();
        if avatar_snap.mode == StageMode::WindowPerch
            && !avatar_snap.occluded
            && self.avatar.bar_morph() < 0.25
            && avatar_snap.stage_envelope.contains(pt)
            && self.avatar.cat_hit_rect().contains(pt)
        {
            if self.notch_host.popover_open() {
                self.close_notch_popover();
                dirty.notch = true;
            }
            self.pointer_down_on_avatar = true;
            self.perch_press_origin = Some(pt);
            return dirty;
        }
        if avatar_snap.mode == StageMode::ReturningHome
            && avatar_snap.stage_envelope.contains(pt)
            && self.avatar.cat_hit_rect().contains(pt)
        {
            if self.notch_host.popover_open() {
                self.close_notch_popover();
            }
            self.update_avatar_display_bounds(pt);
            self.avatar.undock_to_free_drag(pt);
            self.notch_host.cancel_return_anticipation();
            self.pointer_down_on_avatar = true;
            self.perch_press_origin = None;
            self.last_tick = Instant::now();
            return Dirty::BOTH;
        }

        self.dismiss_outside_popovers(pt)
    }

    #[cfg(target_os = "macos")]
    fn handle_left_mouse_dragged(&mut self, pt: Point2) -> Dirty {
        if let Some(origin) = self.notch_press_origin {
            if NotchHostMachine::should_begin_pull(origin, pt) {
                self.notch_press_origin = None;
                self.notch_host.begin_pull(origin);
                self.last_tick = Instant::now();
                if let Some(spawn) = self.notch_host.update_cursor(pt) {
                    self.handle_pinch_off_spawn(spawn, pt);
                    return Dirty::BOTH;
                }
                return Dirty::NOTCH;
            }
            return Dirty::NONE;
        }
        if self.pointer_down_on_notch && self.notch_host.mode() == NotchHostMode::Pulling {
            if let Some(spawn) = self.notch_host.update_cursor(pt) {
                self.handle_pinch_off_spawn(spawn, pt);
                return Dirty::BOTH;
            }
            return Dirty::NONE;
        }
        if let Some(origin) = self.perch_press_origin {
            if pt.distance_to(origin) >= PERCH_DRAG_HYSTERESIS_PT {
                self.perch_press_origin = None;
                if let Some(target) = self.anchored_target.as_ref() {
                    drop(self.acp.send(AcpCommand::CancelActiveTurn {
                        window_id: target.window_id,
                    }));
                }
                self.clear_anchor_state();
                self.update_avatar_display_bounds(pt);
                self.avatar.undock_to_free_drag(pt);
                self.last_tick = Instant::now();
                return Dirty::AVATAR;
            }
            return Dirty::NONE;
        }
        if self.pointer_down_on_avatar && self.avatar.mode() == StageMode::FreeDrag {
            self.update_avatar_display_bounds(pt);
            self.avatar.update_pointer(pt);
            self.sync_free_drag_merge_anticipation();
            return Dirty::NONE;
        }
        self.reconcile_hover_hit_tests(pt)
    }

    #[cfg(target_os = "macos")]
    fn handle_right_mouse_down(&mut self, pt: Point2, is_local: bool) -> Dirty {
        if !is_local {
            return self.dismiss_outside_popovers(pt);
        }
        if self.notch_host.cat_hit_rect().contains(pt) {
            let mut dirty = Dirty::NOTCH;
            if self.avatar.snapshot().menu_open {
                self.close_avatar_menu();
                dirty.avatar = true;
            }
            if self.notch_host.popover_open() {
                self.close_notch_popover();
            } else {
                self.open_settings_tab();
            }
            return dirty;
        }
        if self
            .notch_host
            .popover_panel_rect()
            .is_some_and(|panel| panel.contains(pt))
        {
            return Dirty::NONE;
        }
        let snap = self.avatar.snapshot();
        if snap.mode == StageMode::WindowPerch
            && !snap.occluded
            && self.avatar.bar_morph() < 0.25
            && snap.stage_envelope.contains(pt)
            && self.avatar.cat_hit_rect().contains(pt)
        {
            let mut dirty = Dirty::AVATAR;
            if self.notch_host.popover_open() {
                self.close_notch_popover();
                dirty.notch = true;
            }
            if snap.menu_open {
                self.close_avatar_menu();
            } else {
                self.open_avatar_menu();
            }
            return dirty;
        }
        self.dismiss_outside_popovers(pt)
    }

    #[cfg(target_os = "macos")]
    fn handle_notch_mouse_up(&mut self, location: Point) -> Option<Dirty> {
        if let Some(origin) = self.notch_press_origin.take() {
            self.pointer_down_on_notch = false;
            if self.notch_host.popover_open() {
                self.close_notch_popover();
            }
            if NotchHostMachine::should_record_pat_on_release(
                origin,
                Point2::new(location.x, location.y),
            ) {
                self.record_visit(VisitKind::Pat, ReactionTarget::NotchHost);
                return Some(Dirty {
                    notch: true,
                    avatar: self.avatar.snapshot().menu_open,
                });
            }
            return Some(Dirty::NOTCH);
        }
        if self.pointer_down_on_notch {
            self.pointer_down_on_notch = false;
            if self.notch_host.mode() == NotchHostMode::Pulling {
                self.notch_host
                    .release_pull(Point2::new(location.x, location.y));
            }
            return Some(Dirty::NOTCH);
        }
        None
    }

    #[cfg(target_os = "macos")]
    fn handle_left_mouse_up(&mut self, location: Point) -> Dirty {
        let dirty = self.handle_left_mouse_up_inner(location);
        dirty.or(self.reconcile_hover_hit_tests(Point2::new(location.x, location.y)))
    }

    #[cfg(target_os = "macos")]
    fn handle_left_mouse_up_inner(&mut self, location: Point) -> Dirty {
        let press_released = self.panel_motion.set_pressed(None);
        let release_dirty = Dirty {
            notch: press_released,
            avatar: false,
        };
        if let Some(dirty) = self.handle_notch_mouse_up(location) {
            return dirty;
        }
        if self.perch_press_origin.take().is_some() {
            self.pointer_down_on_avatar = false;
            if self.avatar.mode() == StageMode::WindowPerch {
                if self.avatar.perch_ui() == PerchUiState::ComposerOpen {
                    self.restore_perch_ui();
                } else {
                    self.open_composer();
                }
                return Dirty::AVATAR.or(release_dirty);
            }
            return release_dirty;
        }
        if !self.pointer_down_on_avatar {
            return release_dirty;
        }
        self.pointer_down_on_avatar = false;
        if self.avatar.mode() != StageMode::FreeDrag {
            return Dirty::NONE;
        }
        if self
            .avatar
            .is_in_notch_return_zone(Point2::new(location.x, location.y))
        {
            self.clear_anchor_and_return_home();
            return Dirty::BOTH.or(release_dirty);
        }
        let windows = self.backend.list_visible_windows(process::id());
        let mut drop_candidate = find_dock_candidate(location, &windows);
        if let Some(cand) = drop_candidate.as_mut() {
            let raw_perch = Point2::new(cand.perch_point.x, cand.perch_point.y);
            self.update_avatar_display_bounds(raw_perch);
            let bounds = cand.window.bounds;
            let resolved_perch = self.avatar.avoid_notch_tab_overlap(
                raw_perch,
                Rect2::new(bounds.x, bounds.y, bounds.width, bounds.height),
            );
            cand.perch_point = Point::new(resolved_perch.x, resolved_perch.y);
            if bounds.width > 0.0 {
                cand.anchor_ratio = ((resolved_perch.x - bounds.x) / bounds.width).clamp(0.0, 1.0);
            }
        }
        let drop_target = drop_candidate.as_ref().map(|cand| {
            (
                cand.window.id.0,
                Point2::new(cand.perch_point.x, cand.perch_point.y),
            )
        });
        self.avatar.release_pointer(drop_target);
        if let Some(cand) = drop_candidate {
            self.notch_host.cancel_return_anticipation();
            let bounds = cand.window.bounds;
            self.avatar.set_perched_window_bounds(Some(Rect2::new(
                bounds.x,
                bounds.y,
                bounds.width,
                bounds.height,
            )));
            let cwd = self.backend.resolve_process_cwd(cand.window.pid);
            let target = AnchorTarget {
                window_id: cand.window.id.0,
                app_name: cand.window.app_name.clone(),
                bundle_id: cand.window.bundle_id.clone(),
                window_title: cand.window.title.clone(),
                cwd,
            };
            self.submission_epoch = self.submission_epoch.saturating_add(1);
            self.anchor = Some(WindowAnchor {
                window_id: cand.window.id,
                pid: cand.window.pid,
                anchor_ratio: cand.anchor_ratio,
                last_bounds: cand.window.bounds,
            });
            self.anchored_pid = Some(cand.window.pid);
            self.anchored_target = Some(target.clone());
            self.rebuild_target_label();
            self.stable_anchor_polls = 0;
            self.warm_cache.invalidate();
            self.warm_cache_quality = None;
            drop(self.acp.send(AcpCommand::PrewarmAnchor { target }));
            self.schedule_speculative_capture();
        } else {
            self.clear_anchor_state();
        }
        Dirty::BOTH
    }

    fn anchor_poll_interval(&self) -> Duration {
        if self.avatar.snapshot().occluded
            || self.stable_anchor_polls >= STABLE_ANCHOR_POLLS_BEFORE_BACKOFF
        {
            PERCH_IDLE_POLL_INTERVAL
        } else {
            PERCH_POLL_INTERVAL
        }
    }

    fn refresh_display_geometry(&mut self) -> Dirty {
        self.sync_effective_reduced_motion();
        let geometry = notch_geometry_from_spec(self.backend.primary_notch_spec());
        if geometry == self.notch_host.geometry() {
            return Dirty::NONE;
        }
        self.notch_host.set_geometry(geometry);
        self.avatar.set_geometry(geometry);
        if self.avatar.mode() != StageMode::Hidden {
            let center = self.avatar.snapshot().cat_center;
            self.update_avatar_display_bounds(center);
        }
        self.last_notch_envelope = None;
        self.last_avatar_envelope = None;
        Dirty::BOTH
    }

    fn refresh_anchor(&mut self) -> Dirty {
        let geo_dirty = self.refresh_display_geometry();
        let Some(anchor) = self.anchor.as_mut() else {
            return geo_dirty;
        };
        let window_id = anchor.window_id;
        let prev_snap = self.avatar.snapshot();
        let prev_title = self
            .anchored_target
            .as_ref()
            .and_then(|target| target.window_title.clone());
        let windows = self.backend.list_visible_windows(process::id());
        let AnchorTrackUpdate {
            state,
            perch_point,
            window,
        } = evaluate_anchored_window(anchor, &windows);
        let mut title_changed = false;
        match state {
            OcclusionState::Visible | OcclusionState::Occluded => {
                if let Some(snapshot) = window {
                    let raw_perch = Point2::new(perch_point.x, perch_point.y);
                    self.update_avatar_display_bounds(raw_perch);
                    let b = snapshot.bounds;
                    let perch_pt = self.avatar.avoid_notch_tab_overlap(
                        raw_perch,
                        Rect2::new(b.x, b.y, b.width, b.height),
                    );
                    let occluded_at_perch = haru_platform::anchor::is_perch_occluded(
                        snapshot.id,
                        snapshot.z_order,
                        Point::new(perch_pt.x, perch_pt.y),
                        &windows,
                    );
                    if occluded_at_perch {
                        self.hide_occluded_avatar(perch_pt);
                    } else {
                        self.avatar.set_perched_window_bounds(Some(Rect2::new(
                            b.x, b.y, b.width, b.height,
                        )));
                        if let Some(target) = self.anchored_target.as_mut() {
                            title_changed = target.window_title != snapshot.title;
                            target.window_title = snapshot.title;
                        }
                        if title_changed {
                            self.rebuild_target_label();
                        }
                        self.avatar.sync_perched_anchor(perch_pt, false);
                    }
                } else {
                    self.hide_occluded_avatar(Point2::new(perch_point.x, perch_point.y));
                }
            }
            OcclusionState::OffscreenOrMinimized => {
                self.hide_occluded_avatar(Point2::new(perch_point.x, perch_point.y));
            }
            OcclusionState::Closed => {
                if self.backend.window_exists(window_id) {
                    // Window is minimized or on another Space; hide Avatar without cancelling turns.
                    self.hide_occluded_avatar(Point2::new(perch_point.x, perch_point.y));
                } else {
                    self.clear_anchor_and_return_home();
                    return Dirty::AVATAR;
                }
            }
        }
        let next_snap = self.avatar.snapshot();
        let next_title = self
            .anchored_target
            .as_ref()
            .and_then(|target| target.window_title.as_deref());
        let changed = title_changed
            || next_title != prev_title.as_deref()
            || next_snap.occluded != prev_snap.occluded
            || next_snap.above_rim != prev_snap.above_rim
            || next_snap.stage_envelope != prev_snap.stage_envelope
            || (next_snap.popover_top_y - prev_snap.popover_top_y).abs() > f64::EPSILON
            || (next_snap.cat_center.x - prev_snap.cat_center.x).abs() > f64::EPSILON
            || (next_snap.cat_center.y - prev_snap.cat_center.y).abs() > f64::EPSILON
            || (next_snap.bar_center.x - prev_snap.bar_center.x).abs() > f64::EPSILON
            || (next_snap.bar_center.y - prev_snap.bar_center.y).abs() > f64::EPSILON;
        if changed {
            self.stable_anchor_polls = 0;
            geo_dirty.or(Dirty::AVATAR)
        } else {
            self.stable_anchor_polls = self.stable_anchor_polls.saturating_add(1);
            geo_dirty
        }
    }

    fn hide_occluded_avatar(&mut self, perch_pt: Point2) {
        #[cfg(target_os = "macos")]
        {
            self.pointer_down_on_avatar = false;
            self.perch_press_origin = None;
        };
        if self.avatar.perch_ui() == PerchUiState::ComposerOpen {
            self.restore_perch_ui();
        }
        self.avatar.sync_perched_anchor(perch_pt, true);
    }

    fn clear_anchor_state(&mut self) {
        if self.avatar.perch_ui() == PerchUiState::ComposerOpen {
            self.set_avatar_perch_ui(PerchUiState::Idle);
        } else {
            self.composer_focus_requested = false;
            self.clear_ime_preedit();
        }
        self.submission_epoch = self.submission_epoch.saturating_add(1);
        self.anchor = None;
        self.anchored_target = None;
        self.anchored_pid = None;
        self.rebuild_target_label();
        self.clear_reply();
        self.sync_reply_visible();
        self.permission_queue.clear();
        self.pending_permission_hold = None;
        self.sync_permission_hit_height();
        self.suppress_events_up_to = Some(self.active_turn_generation);
        self.turn_in_flight = false;
        self.avatar.set_turn_in_flight(false);
        if matches!(
            self.avatar.perch_ui(),
            PerchUiState::PermissionPrompt | PerchUiState::Working | PerchUiState::ReplyVisible
        ) {
            self.restore_perch_ui();
        }
        self.latest_cache = None;
        self.capture_queue.clear_warm();
        self.warm_cache.invalidate();
        self.warm_cache_quality = None;
    }

    fn clear_anchor_and_return_home(&mut self) {
        if let Some(target) = self.anchored_target.as_ref() {
            drop(self.acp.send(AcpCommand::CancelActiveTurn {
                window_id: target.window_id,
            }));
        }
        self.clear_anchor_state();
        self.avatar.return_home();
    }

    fn sync_free_drag_merge_anticipation(&mut self) {
        if self.avatar.mode() == StageMode::FreeDrag
            && self.avatar.is_in_notch_return_zone(self.avatar.cursor())
        {
            self.notch_host
                .anticipate_merge(self.avatar.snapshot().cat_center);
        } else {
            self.notch_host.cancel_return_anticipation();
        }
    }

    fn prepare_animation_wake(&mut self, now: Instant) {
        if self.next_anim_frame.is_none()
            || (self.orbit_throttled_frame && self.has_interactive_animation())
        {
            self.last_tick = now.checked_sub(ANIMATION_FRAME_INTERVAL).unwrap_or(now);
            self.orbit_throttled_frame = false;
        }
    }

    fn step_animations(&mut self, now: Instant) -> (Dirty, Dirty) {
        let dt = now
            .saturating_duration_since(self.last_tick)
            .as_secs_f64()
            .min(MIN_DOCK_PULL_DRAG_DT_SECS);
        self.last_tick = now;
        let reduced = self.effective_reduced_motion();
        let mut dirty = Dirty::NONE;
        let mut shader_only = Dirty::NONE;
        if self.panel_motion.is_animating() {
            self.panel_motion.step(dt, reduced);
            self.sync_popover_hit_height();
            dirty.notch = true;
        }
        if self.avatar.is_animating() {
            let needs_dom = self.avatar.has_non_orbit_animation();
            self.avatar.step(dt);
            if needs_dom {
                dirty.avatar = true;
            } else {
                shader_only.avatar = true;
            }
            if let Some(handoff) = self.avatar.take_absorb_handoff() {
                self.notch_host.begin_absorb(handoff);
                if self.panel_motion.action_hovered
                    && self.panel_motion.action_hover_y.target() > list_row_offset_y(2)
                {
                    let _ = self.panel_motion.clear_action_hover();
                }
                if self.panel_motion.pressed_control == Some(ControlId::RecallAvatar) {
                    self.panel_motion.set_pressed(None);
                }
                self.sync_popover_hit_height();
                dirty.notch = true;
                dirty.avatar = true;
                shader_only = Dirty::NONE;
            }
        }
        if self.avatar.mode() == StageMode::ReturningHome {
            self.notch_host
                .anticipate_return(self.avatar.snapshot().cat_center);
        } else if self.avatar.mode() == StageMode::FreeDrag {
            self.sync_free_drag_merge_anticipation();
        }
        if self.notch_host.is_animating() {
            let needs_dom = self.notch_host.has_dom_animation();
            self.notch_host.step(dt);
            if needs_dom {
                dirty.notch = true;
            } else {
                shader_only.notch = true;
            }
        }
        (dirty, shader_only)
    }

    fn sync_notch_paint_params(&self) {
        let snap = self.notch_host.snapshot();
        let env = snap.stage_envelope;
        #[expect(
            clippy::cast_possible_truncation,
            reason = "stage-local logical coordinates and gaze fit cleanly in f32"
        )]
        let params = CatPaintParams {
            cat_center: [
                (snap.droplet_center.x - env.x) as f32,
                (snap.droplet_center.y - env.y) as f32,
            ],
            bridge_anchor: Some([
                (snap.bridge_anchor.x - env.x) as f32,
                (snap.bridge_anchor.y - env.y) as f32,
            ]),
            gaze: [snap.gaze_offset.x as f32, snap.gaze_offset.y as f32],
            ear_tilt_rad: 0.0,
            stretch_ratio: snap.stretch_ratio as f32,
            bar_morph: 0.0,
            perch_morph: 0.0,
            ear_emergence: 0.0,
            rim_y: (snap.bridge_anchor.y - env.y) as f32,
            above_rim: true,
            perched: false,
            happy_morph: snap.happy_morph as f32,
            heart_progress: snap.heart_progress as f32,
            working: false,
            pending_approval: false,
            dark_theme: self.theme == ThemeMode::Dark,
            arc_phase: 0.0,
            time_secs: self.started_at.elapsed().as_secs_f32(),
        };
        if let Ok(mut guard) = self.notch_paint_params.lock() {
            *guard = params;
        }
    }

    fn sync_avatar_paint_params(&self) {
        let snap = self.avatar.snapshot();
        let env = snap.stage_envelope;
        #[expect(
            clippy::cast_possible_truncation,
            reason = "stage-local logical coordinates and gaze fit cleanly in f32"
        )]
        let params = CatPaintParams {
            cat_center: [
                (snap.cat_center.x - env.x) as f32,
                (snap.cat_center.y - env.y) as f32,
            ],
            bridge_anchor: None,
            gaze: [snap.gaze_offset.x as f32, snap.gaze_offset.y as f32],
            ear_tilt_rad: snap.ear_tilt_rad as f32,
            stretch_ratio: snap.stretch_ratio as f32,
            bar_morph: snap.bar_morph as f32,
            perch_morph: snap.perch_morph as f32,
            ear_emergence: snap.ear_emergence as f32,
            rim_y: (snap.rim_y - env.y) as f32,
            above_rim: snap.above_rim,
            perched: snap.mode == StageMode::WindowPerch,
            happy_morph: snap.happy_morph as f32,
            heart_progress: snap.heart_progress as f32,
            working: snap.turn_in_flight,
            pending_approval: snap.perch_ui == PerchUiState::PermissionPrompt,
            dark_theme: self.theme == ThemeMode::Dark,
            arc_phase: (self.started_at.elapsed().as_secs_f32() * 0.72).fract(),
            time_secs: self.started_at.elapsed().as_secs_f32(),
        };
        if let Ok(mut guard) = self.avatar_paint_params.lock() {
            *guard = params;
        }
    }

    fn build_shared_status_menu(&self) -> StatusMenuVm {
        let cache = self.latest_cache.as_ref().map_or(
            CacheTelemetryVm {
                hit_rate: None,
                below_target: false,
            },
            |snapshot| CacheTelemetryVm {
                hit_rate: snapshot.hit_rate,
                below_target: snapshot.below_target,
            },
        );
        let pats_today = u32::try_from(self.companion_state.pats_today).unwrap_or(u32::MAX);
        let feeds_today = u32::try_from(self.companion_state.feeds_today).unwrap_or(u32::MAX);
        StatusMenuVm {
            mood_label: Arc::clone(&self.cached_mood_label),
            pats_today,
            feeds_today,
            reaction_line: self.last_reaction.clone(),
            agents: Arc::clone(&self.cached_agent_options),
            cache,
            is_perched: self.avatar.mode() == StageMode::WindowPerch,
        }
    }

    fn build_notch_view_model(&self) -> HaruViewModel {
        let snap = self.notch_host.snapshot();
        let motion_pref = match self.interaction.reduced_motion {
            None => MotionPrefVm::System,
            Some(false) => MotionPrefVm::Standard,
            Some(true) => MotionPrefVm::Reduced,
        };
        let avatar_mode = self.avatar.mode();
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "normalized gaze and positive stage dimensions fit cleanly in f32/u32"
        )]
        HaruViewModel {
            role: WindowRole::NotchHost,
            theme: self.theme,
            copy: self.copy.clone(),
            reduced_motion: self.effective_reduced_motion(),
            stage_mode: avatar_mode,
            perch_ui: PerchUiState::Idle,
            happy_eyes: snap.happy_eyes,
            gaze_x: snap.gaze_offset.x as f32,
            gaze_y: snap.gaze_offset.y as f32,
            ear_tilt_rad: 0.0,
            stretch_ratio: snap.stretch_ratio as f32,
            bar_morph: 0.0,
            cat_center_x: 220.0,
            bar_center_x: 220.0,
            bar_center_y: 31.0,
            rim_y: 48.0,
            popover_top_px: Some((self.notch_host.popover_top_y() - snap.stage_envelope.y) as f32),
            above_rim: true,
            turn_in_flight: false,
            stage_width: snap.stage_envelope.width.round().max(1.0) as u32,
            stage_height: snap.stage_envelope.height.round().max(1.0) as u32,
            composer: ComposerVm {
                draft: empty_shared_str(),
                ime_preedit: empty_shared_str(),
                target_label: empty_shared_str(),
                vision_mode: self.vision_mode,
                is_working: false,
                submit_disabled: true,
                inline_notice: None,
            },
            reply: None,
            permission: None,
            status_menu: self.build_shared_status_menu(),
            menu_open: false,
            menu_reveal: 0.0,
            composer_open: false,
            notch_popover_open: snap.popover_open,
            notch_popover_reveal: snap.popover_reveal as f32,
            settings: SettingsVm {
                tab: self.popover_tab,
                vision_mode: self.vision_mode,
                detach_distance_pt: self.interaction.detach_distance_pt,
                motion_pref,
                locale_pref: self.locale_pref,
                active_agent_command: self.cached_active_agent_command.clone(),
                notice: self.settings_notice.clone(),
                avatar_visible: avatar_mode != StageMode::Hidden,
                avatar_perched: avatar_mode == StageMode::WindowPerch,
                anim: self
                    .panel_motion
                    .to_vm(self.interpolated_tab_body_height_pt() as f32),
            },
        }
    }

    fn build_avatar_view_model(&self) -> HaruViewModel {
        let snap = self.avatar.snapshot();
        let submit_disabled = self.draft.is_blank() || self.active_agent_id.is_none();
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "normalized gaze, tilt, morph, and positive stage dimensions fit cleanly in f32/u32"
        )]
        HaruViewModel {
            role: WindowRole::Avatar,
            theme: self.theme,
            copy: self.copy.clone(),
            reduced_motion: self.effective_reduced_motion(),
            stage_mode: snap.mode,
            perch_ui: snap.perch_ui,
            happy_eyes: snap.happy_eyes,
            gaze_x: snap.gaze_offset.x as f32,
            gaze_y: snap.gaze_offset.y as f32,
            ear_tilt_rad: snap.ear_tilt_rad as f32,
            stretch_ratio: snap.stretch_ratio as f32,
            bar_morph: snap.bar_morph as f32,
            cat_center_x: (snap.cat_center.x - snap.stage_envelope.x) as f32,
            bar_center_x: (snap.bar_center.x - snap.stage_envelope.x) as f32,
            bar_center_y: (snap.bar_center.y - snap.stage_envelope.y) as f32,
            rim_y: (snap.rim_y - snap.stage_envelope.y) as f32,
            popover_top_px: Some((snap.popover_top_y - snap.stage_envelope.y) as f32),
            above_rim: snap.above_rim,
            turn_in_flight: snap.turn_in_flight,
            stage_width: snap.stage_envelope.width.round().max(1.0) as u32,
            stage_height: snap.stage_envelope.height.round().max(1.0) as u32,
            composer: ComposerVm {
                draft: self.draft.shared(),
                ime_preedit: Arc::clone(&self.ime_preedit),
                target_label: Arc::clone(&self.cached_target_label),
                vision_mode: self.vision_mode,
                is_working: snap.turn_in_flight,
                submit_disabled,
                inline_notice: self.inline_notice.clone(),
            },
            reply: self.reply.clone(),
            permission: self.permission_queue.front().cloned(),
            status_menu: self.build_shared_status_menu(),
            menu_open: snap.menu_open,
            menu_reveal: snap.menu_reveal as f32,
            composer_open: snap.perch_ui == PerchUiState::ComposerOpen,
            notch_popover_open: false,
            notch_popover_reveal: 0.0,
            settings: SettingsVm::default(),
        }
    }
}

struct StartupState {
    config: HaruConfig,
    settings_notice: Option<Arc<str>>,
    locale_pref: LocalePrefVm,
    catalog: Catalog,
    copy: LocaleCopy,
    configured_agents: Vec<AgentProfile>,
    agents: Vec<AgentProfile>,
    active_agent_id: Option<String>,
    inline_notice: Option<Arc<str>>,
}

fn load_startup_state(config_path: Option<&Path>) -> StartupState {
    let mut settings_notice = None;
    let config = match HaruConfig::load_or_default(config_path) {
        Ok(cfg) => cfg,
        Err(err) => {
            settings_notice = Some(Arc::from(err.to_string()));
            HaruConfig::default()
        }
    };
    let inline_notice = settings_notice.clone();

    let locale_pref = LocalePrefVm::from_config(config.locale.as_deref());
    let (catalog, copy) = resolve_catalog_and_copy(locale_pref);

    let configured_agents = config.agents.clone();
    let agents = if config.agents.is_empty() {
        discover_installed_agents()
    } else {
        config.agents.clone()
    };
    let active_agent_id = config
        .active_agent
        .clone()
        .filter(|id| agents.iter().any(|agent| &agent.id == id))
        .or_else(|| agents.first().map(|agent| agent.id.clone()));

    let inline_notice = if active_agent_id.is_none() && inline_notice.is_none() {
        Some(Arc::from(copy.no_agent_configured.as_str()))
    } else {
        inline_notice
    };

    StartupState {
        config,
        settings_notice,
        locale_pref,
        catalog,
        copy,
        configured_agents,
        agents,
        active_agent_id,
        inline_notice,
    }
}

const fn notch_geometry_from_spec(notch: haru_platform::NotchSpec) -> NotchGeometry {
    NotchGeometry {
        screen_bounds: Rect2::new(
            notch.screen_bounds.x,
            notch.screen_bounds.y,
            notch.screen_bounds.width,
            notch.screen_bounds.height,
        ),
        home_rect: Rect2::new(
            notch.home_rect.x,
            notch.home_rect.y,
            notch.home_rect.width,
            notch.home_rect.height,
        ),
        usable_top_y: notch.usable_top_y,
        has_hardware_notch: notch.has_hardware_notch,
    }
}

fn build_initial_machines(
    backend: &dyn PlatformBackend,
    interaction: &InteractionConfig,
) -> (NotchHostMachine, CompanionMachine) {
    let geometry = notch_geometry_from_spec(backend.primary_notch_spec());
    let mut notch_host = NotchHostMachine::new(geometry, interaction.detach_distance_pt);
    let mut avatar = CompanionMachine::new(geometry);
    let reduced = interaction
        .reduced_motion
        .unwrap_or_else(|| backend.prefers_reduced_motion());
    notch_host.set_reduced_motion(reduced);
    avatar.set_reduced_motion(reduced);
    (notch_host, avatar)
}

fn build_agent_caches(
    agents: &[AgentProfile],
    active_agent_id: Option<&str>,
) -> (Arc<[AgentOptionVm]>, Option<Arc<str>>) {
    let options = agents
        .iter()
        .map(|agent| AgentOptionVm {
            id: Arc::from(agent.id.as_str()),
            name: Arc::from(agent.name.as_str()),
            active: active_agent_id == Some(agent.id.as_str()),
        })
        .collect();
    let command = active_agent_id.and_then(|id| {
        agents
            .iter()
            .find(|agent| agent.id == id)
            .map(|agent| Arc::from(format_agent_command(agent)))
    });
    (options, command)
}

fn format_target_label(target: &AnchorTarget) -> String {
    match target.window_title.as_deref() {
        Some(title) if !title.trim().is_empty() => {
            format!("{} · {}", target.app_name, title.trim())
        }
        _ => target.app_name.clone(),
    }
}

fn format_agent_command(profile: &AgentProfile) -> String {
    if profile.args.is_empty() {
        profile.command.clone()
    } else {
        format!("{} {}", profile.command, profile.args.join(" "))
    }
}

fn current_date_string() -> String {
    ZonedDateTime::now().date().to_string()
}

fn resolve_catalog_and_copy(locale_pref: LocalePrefVm) -> (Catalog, LocaleCopy) {
    let mut locales = Vec::new();
    if let Some(explicit) = locale_pref.to_config_value() {
        locales.push(explicit.to_owned());
    }
    locales.extend(sys_locale::get_locales());
    let catalog = Catalog::resolve(locales.iter().map(String::as_str));
    let locale = detect_ui_locale(&locales);
    let copy = build_locale_copy(locale, &catalog);
    (catalog, copy)
}

fn detect_ui_locale(locales: &[String]) -> UiLocale {
    let Some(first) = locales
        .iter()
        .map(String::as_str)
        .find(|s| !s.trim().is_empty())
    else {
        return UiLocale::En;
    };
    let tag = first.split(['-', '_', '.']).next().unwrap_or_default();
    if tag.eq_ignore_ascii_case("zh") {
        UiLocale::Zh
    } else if tag.eq_ignore_ascii_case("ja") {
        UiLocale::Ja
    } else {
        UiLocale::En
    }
}

fn build_locale_copy(locale: UiLocale, catalog: &Catalog) -> LocaleCopy {
    let mut copy = LocaleCopy::for_locale(locale);
    let fields = copy.fields_mut();
    let msgs = &catalog.messages;
    fields
        .composer_placeholder
        .clone_from(&msgs.composer_placeholder);
    fields
        .composer_steer_placeholder
        .clone_from(&msgs.composer_steer_placeholder);
    fields.vision_auto_label.clone_from(&msgs.vision_auto_label);
    fields.vision_hd_label.clone_from(&msgs.vision_hd_label);
    fields.vision_off_label.clone_from(&msgs.vision_off_label);
    fields.status_thinking.clone_from(&msgs.status_thinking);
    fields
        .status_waiting_approval
        .clone_from(&msgs.status_waiting_approval);
    fields.status_cancelled.clone_from(&msgs.status_cancelled);
    fields.menu_feed.clone_from(&msgs.menu_feed);
    fields.menu_return_notch.clone_from(&msgs.menu_return_notch);
    fields
        .menu_reset_session
        .clone_from(&msgs.menu_reset_session);
    fields.menu_quit.clone_from(&msgs.menu_quit);
    fields.cache_low_hint.clone_from(&msgs.cache_low_hint);
    fields
        .no_agent_configured
        .clone_from(&msgs.no_agent_configured);
    if let Some((prefix, _)) = msgs.cache_label.split_once("{rate}") {
        let trimmed = prefix.trim();
        if !trimmed.is_empty() {
            trimmed.clone_into(&mut fields.cache_label);
        }
    }
    copy
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use haru_acp::PermissionChoice;
    use haru_platform::FallbackBackend;
    #[cfg(not(target_os = "macos"))]
    use haru_platform::Point;

    use super::*;

    fn test_bridge() -> BridgeState {
        test_bridge_with_tx().1
    }

    fn test_bridge_with_tx() -> (tokio_mpsc::UnboundedSender<AcpEvent>, BridgeState) {
        let (acp_event_tx, acp_event_rx) = tokio_mpsc::unbounded_channel();
        let (live_tx, _live_rx) = tokio_mpsc::unbounded_channel();
        let acp = spawn_acp_runtime(None, live_tx);
        let mut bridge = BridgeState::new(
            None,
            Arc::new(FallbackBackend::new()),
            acp,
            acp_event_rx,
            CaptureQueue::new(),
            None,
        );
        bridge.active_agent_id = Some("test-agent".to_owned());
        bridge.anchored_target = Some(AnchorTarget {
            window_id: 42,
            app_name: "Editor".to_owned(),
            bundle_id: Some("com.example.editor".to_owned()),
            window_title: Some("main.rs".to_owned()),
            cwd: None,
        });
        bridge.rebuild_agent_caches();
        bridge.rebuild_target_label();
        bridge.avatar.spawn_from_pinch_off(
            PinchOffSpawn {
                center: Point2::new(756.0, 120.0),
                velocity: (0.0, 200.0),
            },
            Point2::new(756.0, 140.0),
        );
        bridge
            .avatar
            .release_pointer(Some((42, Point2::new(500.0, 200.0))));
        bridge.avatar.step(0.5);
        (acp_event_tx, bridge)
    }

    #[test]
    fn submit_suppresses_stale_turn_events_until_new_begin() {
        let mut bridge = test_bridge();
        assert!(
            bridge
                .apply_acp_event(AcpEvent::OperationUpdate {
                    window_id: 42,
                    turn_generation: 3,
                    phase: OperationPhase::Begin,
                    status_line: None,
                    text_delta: None,
                })
                .avatar
        );
        bridge.draft.set("steer now");
        assert!(bridge.submit_prompt());

        assert!(
            !bridge
                .apply_acp_event(AcpEvent::OperationUpdate {
                    window_id: 42,
                    turn_generation: 3,
                    phase: OperationPhase::Delta,
                    status_line: None,
                    text_delta: Some("stale".to_owned()),
                })
                .avatar
        );
        assert!(
            !bridge
                .apply_acp_event(AcpEvent::PermissionRequested {
                    request_id: 7,
                    window_id: 42,
                    turn_generation: 3,
                    title: "stale permission".to_owned(),
                    choices: vec![PermissionChoice {
                        option_id: "allow".to_owned(),
                        label: "Allow".to_owned(),
                        is_allow: true,
                    }],
                })
                .avatar
        );
        assert_eq!(bridge.permission_queue, VecDeque::new());

        assert!(
            bridge
                .apply_acp_event(AcpEvent::OperationUpdate {
                    window_id: 42,
                    turn_generation: 4,
                    phase: OperationPhase::Begin,
                    status_line: Some("Thinking".to_owned()),
                    text_delta: None,
                })
                .avatar
        );
        assert!(
            bridge
                .apply_acp_event(AcpEvent::OperationUpdate {
                    window_id: 42,
                    turn_generation: 4,
                    phase: OperationPhase::Delta,
                    status_line: None,
                    text_delta: Some("fresh".to_owned()),
                })
                .avatar
        );
        assert_eq!(
            bridge.reply.as_ref().map(|r| r.text.as_ref()),
            Some("fresh")
        );
        bridge.acp.shutdown_and_join();
    }

    #[test]
    fn permission_queue_preserves_concurrent_prompts_and_binds_hold() {
        let mut bridge = test_bridge();
        for (id, title) in [(1, "First"), (2, "Second")] {
            assert!(
                bridge
                    .apply_acp_event(AcpEvent::PermissionRequested {
                        request_id: id,
                        window_id: 42,
                        turn_generation: 1,
                        title: title.to_owned(),
                        choices: vec![PermissionChoice {
                            option_id: "allow".to_owned(),
                            label: "Allow".to_owned(),
                            is_allow: true,
                        }],
                    })
                    .avatar
            );
        }
        assert_eq!(bridge.permission_queue.len(), 2);
        assert_eq!(
            bridge.permission_queue.front().map(|p| p.request_id),
            Some(1)
        );
        assert!(bridge.handle_escape().avatar);
        assert_eq!(
            bridge.permission_queue.front().map(|p| p.request_id),
            Some(2)
        );
        // Verify permission height sync fires immediately when resolving exposes the next prompt.
        let mut choices_four = Vec::new();
        for idx in 0..4 {
            choices_four.push(PermissionChoice {
                option_id: format!("opt-{idx}"),
                label: format!("Choice {idx}"),
                is_allow: idx == 0,
            });
        }
        bridge.apply_acp_event(AcpEvent::PermissionRequested {
            request_id: 3,
            window_id: 42,
            turn_generation: bridge.active_turn_generation,
            title: "Long prompt".to_owned(),
            choices: choices_four,
        });
        bridge
            .avatar
            .set_active_display_bounds(Rect2::new(0.0, 33.0, 1512.0, 867.0));
        bridge
            .avatar
            .release_pointer(Some((42, Point2::new(620.0, 720.0))));
        bridge
            .avatar
            .sync_perched_anchor(Point2::new(620.0, 720.0), false);
        for _ in 0..60 {
            bridge.avatar.step(1.0 / 60.0);
        }
        let one_choice_top = bridge.avatar.snapshot().popover_top_y;
        assert!(bridge.handle_escape().avatar);
        let four_choice_top = bridge.avatar.snapshot().popover_top_y;
        assert!(
            four_choice_top < one_choice_top,
            "exposing a 4-choice prompt must immediately update height and flip above"
        );
        assert_eq!(bridge.avatar.perch_ui(), PerchUiState::PermissionPrompt);
        bridge.acp.shutdown_and_join();
    }

    #[test]
    fn cancelled_and_error_exit_working_spinner() {
        let mut bridge = test_bridge();
        assert!(
            bridge
                .apply_acp_event(AcpEvent::OperationUpdate {
                    window_id: 42,
                    turn_generation: 1,
                    phase: OperationPhase::Begin,
                    status_line: None,
                    text_delta: None,
                })
                .avatar
        );
        assert_eq!(bridge.avatar.perch_ui(), PerchUiState::Working);
        assert!(bridge.turn_in_flight);
        assert!(
            bridge
                .apply_acp_event(AcpEvent::OperationUpdate {
                    window_id: 42,
                    turn_generation: 1,
                    phase: OperationPhase::Cancelled,
                    status_line: Some("Cancelled".to_owned()),
                    text_delta: None,
                })
                .avatar
        );
        assert_eq!(bridge.avatar.perch_ui(), PerchUiState::Idle);
        assert!(!bridge.turn_in_flight);

        assert!(
            bridge
                .apply_acp_event(AcpEvent::OperationUpdate {
                    window_id: 42,
                    turn_generation: 2,
                    phase: OperationPhase::Begin,
                    status_line: None,
                    text_delta: None,
                })
                .avatar
        );
        assert_eq!(bridge.avatar.perch_ui(), PerchUiState::Working);
        assert!(
            bridge
                .apply_acp_event(AcpEvent::Error {
                    window_id: Some(42),
                    message: "spawn failed".to_owned(),
                })
                .avatar
        );
        assert_eq!(bridge.avatar.perch_ui(), PerchUiState::ReplyVisible);
        assert!(!bridge.turn_in_flight);
        bridge.acp.shutdown_and_join();
    }

    #[test]
    fn stale_capture_epoch_is_discarded() {
        let mut bridge = test_bridge();
        let stale_epoch = bridge.submission_epoch;
        let target = bridge.anchored_target.clone().expect("anchored target");
        bridge.clear_anchor_state();
        assert!(
            !bridge
                .handle_capture_ready(CaptureResult {
                    epoch: stale_epoch,
                    target,
                    prompt: "obsolete".to_owned(),
                    frame: None,
                    visual_tile_threshold: 0.02,
                    error: Some("stale error".to_owned()),
                })
                .avatar
        );
        assert!(bridge.inline_notice.is_none());
        bridge.acp.shutdown_and_join();
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn notch_left_click_pets_and_right_click_toggles_settings() {
        use haru_platform::macos::{PointerEvent, PointerEventKind};

        let mut bridge = test_bridge();
        let notch_cat = bridge.notch_host.cat_hit_rect();
        let notch_pt = Point::new(
            notch_cat.center_x(),
            notch_cat.height.mul_add(0.5, notch_cat.y),
        );

        assert!(
            !bridge
                .handle_pointer_event(PointerEvent {
                    kind: PointerEventKind::LeftMouseDown,
                    location: notch_pt,
                    is_local: true,
                })
                .0
                .notch
        );
        assert!(
            bridge
                .handle_pointer_event(PointerEvent {
                    kind: PointerEventKind::LeftMouseUp,
                    location: notch_pt,
                    is_local: true,
                })
                .0
                .notch
        );
        assert!(!bridge.notch_host.popover_open());
        assert_eq!(bridge.companion_state.pats_today, 1);
        assert!(bridge.last_reaction.is_some());
        assert_eq!(bridge.notch_host.mode(), NotchHostMode::Rest);
        assert_eq!(bridge.notch_host.snapshot().stretch_ratio, 0.0);
        assert!(bridge.notch_host.is_animating());

        assert!(
            bridge
                .handle_pointer_event(PointerEvent {
                    kind: PointerEventKind::RightMouseDown,
                    location: notch_pt,
                    is_local: true,
                })
                .0
                .notch
        );
        assert!(bridge.notch_host.popover_open());
        assert_eq!(bridge.popover_tab, NotchPopoverTab::Settings);

        let _ = bridge.handle_action(UiAction::SelectPopoverTab(NotchPopoverTab::Status));
        assert_eq!(bridge.popover_tab, NotchPopoverTab::Status);
        assert!(
            bridge
                .handle_action(UiAction::Feed(ReactionTarget::NotchHost))
                .notch
        );
        assert_eq!(bridge.companion_state.feeds_today, 1);
        assert!(bridge.last_reaction.is_some());

        // Right-clicking while on Status closes the popover instead of switching tabs.
        assert!(
            bridge
                .handle_pointer_event(PointerEvent {
                    kind: PointerEventKind::RightMouseDown,
                    location: notch_pt,
                    is_local: true,
                })
                .0
                .notch
        );
        assert!(!bridge.notch_host.popover_open());
        bridge.acp.shutdown_and_join();
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn perched_cat_click_toggles_bar_and_drag_undocks() {
        use haru_platform::macos::{PointerEvent, PointerEventKind};

        let mut bridge = test_bridge();
        let cat = bridge.avatar.cat_hit_rect();
        let cat_pt = Point::new(cat.center_x(), cat.height.mul_add(0.5, cat.y));

        // Global mouse events targeting another app must never open or focus ComposerBar.
        let _ = bridge.handle_pointer_event(PointerEvent {
            kind: PointerEventKind::LeftMouseDown,
            location: cat_pt,
            is_local: false,
        });
        let _ = bridge.handle_pointer_event(PointerEvent {
            kind: PointerEventKind::LeftMouseUp,
            location: cat_pt,
            is_local: false,
        });
        assert_ne!(bridge.avatar.perch_ui(), PerchUiState::ComposerOpen);
        assert!(!bridge.composer_focus_requested);

        // Short local click (< 5pt) morphs Avatar into the rim bar and requests non-activating panel key.
        assert!(
            !bridge
                .handle_pointer_event(PointerEvent {
                    kind: PointerEventKind::LeftMouseDown,
                    location: cat_pt,
                    is_local: true,
                })
                .0
                .avatar
        );
        assert!(
            bridge
                .handle_pointer_event(PointerEvent {
                    kind: PointerEventKind::LeftMouseUp,
                    location: Point::new(cat_pt.x + 2.0, cat_pt.y),
                    is_local: true,
                })
                .0
                .avatar
        );
        assert_eq!(bridge.avatar.perch_ui(), PerchUiState::ComposerOpen);
        assert!(bridge.composer_focus_requested);
        assert!(bridge.composer_caret_rect().is_some());

        // Clicking outside collapses the bar back to Idle.
        assert!(
            bridge
                .handle_pointer_event(PointerEvent {
                    kind: PointerEventKind::LeftMouseDown,
                    location: Point::new(cat_pt.x, cat_pt.y + 240.0),
                    is_local: false,
                })
                .0
                .avatar
        );
        assert_eq!(bridge.avatar.perch_ui(), PerchUiState::Idle);
        for _ in 0..60 {
            bridge.avatar.step(1.0 / 60.0);
        }

        // Dragging >= 5pt undocks cleanly off the window into FreeDrag.
        let cat = bridge.avatar.cat_hit_rect();
        let cat_pt = Point::new(cat.center_x(), cat.height.mul_add(0.5, cat.y));
        assert!(
            !bridge
                .handle_pointer_event(PointerEvent {
                    kind: PointerEventKind::LeftMouseDown,
                    location: cat_pt,
                    is_local: true,
                })
                .0
                .avatar
        );
        assert!(
            bridge
                .handle_pointer_event(PointerEvent {
                    kind: PointerEventKind::LeftMouseDragged,
                    location: Point::new(cat_pt.x + 12.0, cat_pt.y + 10.0),
                    is_local: true,
                })
                .0
                .avatar
        );
        assert_eq!(bridge.avatar.mode(), StageMode::FreeDrag);
        assert!(bridge.anchored_target.is_none());

        // Releasing in the Notch return zone sends the Avatar back to be absorbed.
        assert!(
            bridge
                .handle_pointer_event(PointerEvent {
                    kind: PointerEventKind::LeftMouseUp,
                    location: Point::new(756.0, 38.0),
                    is_local: true,
                })
                .0
                .avatar
        );
        assert_eq!(bridge.avatar.mode(), StageMode::ReturningHome);
        bridge.acp.shutdown_and_join();
    }
    #[test]
    fn tab_slide_interpolates_body_and_hit_heights() {
        let mut bridge = test_bridge();
        bridge.interaction.reduced_motion = Some(false);
        bridge.agents = vec![
            AgentProfile {
                id: "omp".to_owned(),
                name: "OMP".to_owned(),
                command: "omp".to_owned(),
                args: vec!["--mode=acp".to_owned()],
                env: BTreeMap::new(),
            },
            AgentProfile {
                id: "codex".to_owned(),
                name: "Codex".to_owned(),
                command: "codex".to_owned(),
                args: Vec::new(),
                env: BTreeMap::new(),
            },
        ];
        bridge.active_agent_id = Some("omp".to_owned());
        bridge.rebuild_agent_caches();
        bridge.last_reaction = Some(Arc::from("purr."));
        assert_eq!(bridge.avatar.mode(), StageMode::WindowPerch);

        let status_h = bridge.status_tab_body_height_pt();
        let settings_h = bridge.settings_tab_body_height_pt();
        assert!((status_h - 260.0).abs() < f64::EPSILON);
        assert!((settings_h - 307.0).abs() < f64::EPSILON);
        assert!((estimate_menu_height_pt(0, "", false, false, false) - 267.0).abs() < f64::EPSILON);
        assert!((estimate_menu_height_pt(2, "", false, false, false) - 299.0).abs() < f64::EPSILON);
        assert!((estimate_menu_height_pt(2, "", true, true, true) - 366.0).abs() < f64::EPSILON);
        assert!((estimate_menu_height_pt(5, "", true, false, false) - 383.0).abs() < f64::EPSILON);

        bridge.popover_tab = NotchPopoverTab::Status;
        bridge.panel_motion.tab_slide.snap_to(0.0);
        bridge.panel_motion.tab_pane_slide.snap_to(0.0);
        bridge.panel_motion.status_tab_alpha.snap_to(1.0);
        bridge.panel_motion.settings_tab_alpha.snap_to(0.0);
        assert!((bridge.interpolated_tab_body_height_pt() - 260.0).abs() < f64::EPSILON);

        let dirty = bridge.handle_action(UiAction::SelectPopoverTab(NotchPopoverTab::Settings));
        assert!(dirty.notch);
        assert!(bridge.panel_motion.is_animating());

        // Step 8ms (120 Hz pacing) and verify outgoing text dissolves faster than incoming arrives.
        let tick1 = bridge.last_tick + Duration::from_millis(8);
        let (anim_dirty, _) = bridge.step_animations(tick1);
        assert!(anim_dirty.notch);
        let status_a1 = bridge.panel_motion.status_tab_alpha.value();
        let settings_a1 = bridge.panel_motion.settings_tab_alpha.value();
        assert!(
            status_a1 < 1.0 - settings_a1,
            "outgoing Status alpha ({status_a1:.3}) should dissolve ahead of incoming Settings ({settings_a1:.3})"
        );

        let tick2 = tick1 + Duration::from_millis(16);
        let _ = bridge.step_animations(tick2);
        let mid_slide = bridge.panel_motion.tab_pane_slide.value();
        assert!(mid_slide > 0.01 && mid_slide < 0.99);
        let mid_h = bridge.interpolated_tab_body_height_pt();
        assert!(mid_h > status_h && mid_h < settings_h);
        bridge.sync_popover_hit_height();
        let vm = bridge.build_notch_view_model();
        assert!((f64::from(vm.settings.anim.tab_body_height_px) - mid_h).abs() < 0.01);

        // Reversing mid-flight must preserve both alpha values without an instantaneous jump.
        let status_before = bridge.panel_motion.status_tab_alpha.value();
        let settings_before = bridge.panel_motion.settings_tab_alpha.value();
        let _ = bridge.handle_action(UiAction::SelectPopoverTab(NotchPopoverTab::Status));
        assert!(
            (bridge.panel_motion.status_tab_alpha.value() - status_before).abs() < f64::EPSILON
        );
        assert!(
            (bridge.panel_motion.settings_tab_alpha.value() - settings_before).abs() < f64::EPSILON
        );
        bridge.acp.shutdown_and_join();
    }

    #[test]
    fn system_and_reduced_motion_hold_taller_height_until_outgoing_fades() {
        let mut bridge = test_bridge();
        bridge.agents = vec![
            AgentProfile {
                id: "omp".to_owned(),
                name: "OMP".to_owned(),
                command: "omp".to_owned(),
                args: vec!["--mode=acp".to_owned()],
                env: BTreeMap::new(),
            },
            AgentProfile {
                id: "codex".to_owned(),
                name: "Codex".to_owned(),
                command: "codex".to_owned(),
                args: Vec::new(),
                env: BTreeMap::new(),
            },
        ];
        bridge.active_agent_id = Some("omp".to_owned());
        bridge.rebuild_agent_caches();
        bridge.last_reaction = Some(Arc::from("purr."));
        bridge.interaction.reduced_motion = None;
        bridge.system_reduced_motion = true;
        assert!(bridge.effective_reduced_motion());

        bridge.popover_tab = NotchPopoverTab::Settings;
        bridge.panel_motion.snap_for_open(
            NotchPopoverTab::Settings,
            bridge.vision_mode,
            bridge.interaction.detach_distance_pt,
            None,
            bridge.locale_pref,
        );
        let _ = bridge.handle_action(UiAction::SelectPopoverTab(NotchPopoverTab::Status));
        assert!((bridge.panel_motion.tab_pane_slide.value() - 0.0).abs() < f64::EPSILON);

        let mut tick = bridge.last_tick + Duration::from_millis(8);
        let _ = bridge.step_animations(tick);
        assert!(bridge.panel_motion.settings_tab_alpha.value() > 0.004);
        assert!(
            (bridge.interpolated_tab_body_height_pt() - 307.0).abs() < f64::EPSILON,
            "reduced-motion fade must hold the taller outgoing height until faded out"
        );
        for _ in 0..60 {
            tick += Duration::from_millis(8);
            let _ = bridge.step_animations(tick);
            if bridge.panel_motion.settings_tab_alpha.value() <= 0.004 {
                break;
            }
        }
        assert!(bridge.panel_motion.settings_tab_alpha.value() <= 0.004);
        assert!((bridge.interpolated_tab_body_height_pt() - 260.0).abs() < f64::EPSILON);
        bridge.acp.shutdown_and_join();
    }

    #[test]
    fn tab_switch_during_working_orbit_promotes_deadline_with_8ms_step() {
        let mut bridge = test_bridge();
        bridge.interaction.reduced_motion = Some(false);
        bridge.popover_tab = NotchPopoverTab::Status;
        bridge.panel_motion.snap_for_open(
            NotchPopoverTab::Status,
            bridge.vision_mode,
            bridge.interaction.detach_distance_pt,
            Some(false),
            bridge.locale_pref,
        );
        let now = bridge.last_tick + Duration::from_millis(25);
        bridge.orbit_throttled_frame = true;
        bridge.next_anim_frame = Some(now + Duration::from_millis(30));

        let _ = bridge.handle_action(UiAction::SelectPopoverTab(NotchPopoverTab::Settings));
        assert!(bridge.has_interactive_animation());
        bridge.prepare_animation_wake(now);
        assert!(!bridge.orbit_throttled_frame);
        let _ = bridge.step_animations(now);
        assert!(
            bridge.panel_motion.status_tab_alpha.value() > 0.70,
            "orbit promotion should advance by one 8ms frame, got {}",
            bridge.panel_motion.status_tab_alpha.value()
        );
        bridge.acp.shutdown_and_join();
    }

    #[test]
    fn tool_only_completion_without_prose_restores_idle_perch_state() {
        let (acp_event_tx, mut bridge) = test_bridge_with_tx();
        acp_event_tx
            .send(AcpEvent::OperationUpdate {
                window_id: 42,
                turn_generation: 2,
                phase: OperationPhase::Begin,
                status_line: None,
                text_delta: None,
            })
            .expect("send begin");
        acp_event_tx
            .send(AcpEvent::OperationUpdate {
                window_id: 42,
                turn_generation: 2,
                phase: OperationPhase::Delta,
                status_line: Some("Checking files".to_owned()),
                text_delta: None,
            })
            .expect("send tool delta");
        assert!(bridge.drain_acp_events().avatar);
        assert_eq!(bridge.avatar.perch_ui(), PerchUiState::ReplyVisible);
        assert!(bridge.has_visible_reply());
        let snap = bridge.avatar.snapshot();
        let reply_pt = Point2::new(snap.bar_center.x, snap.popover_top_y + 20.0);
        assert!(bridge.avatar.contains_interactive_point(reply_pt));

        acp_event_tx
            .send(AcpEvent::OperationUpdate {
                window_id: 42,
                turn_generation: 2,
                phase: OperationPhase::Ready,
                status_line: None,
                text_delta: None,
            })
            .expect("send ready");
        assert!(bridge.drain_acp_events().avatar);
        assert_eq!(bridge.avatar.perch_ui(), PerchUiState::Idle);
        assert!(!bridge.has_visible_reply());
        assert!(!bridge.avatar.contains_interactive_point(reply_pt));
        bridge.acp.shutdown_and_join();
    }

    #[test]
    fn absorb_and_reload_clear_stale_hover_and_shrink_status_height() {
        let mut bridge = test_bridge();
        bridge.interaction.reduced_motion = Some(false);
        bridge.agents = vec![
            AgentProfile {
                id: "omp".to_owned(),
                name: "OMP".to_owned(),
                command: "omp".to_owned(),
                args: vec!["--mode=acp".to_owned()],
                env: BTreeMap::new(),
            },
            AgentProfile {
                id: "codex".to_owned(),
                name: "Codex".to_owned(),
                command: "codex".to_owned(),
                args: Vec::new(),
                env: BTreeMap::new(),
            },
        ];
        bridge.active_agent_id = Some("omp".to_owned());
        bridge.rebuild_agent_caches();
        bridge.last_reaction = Some(Arc::from("purr."));

        bridge.open_notch_popover(NotchPopoverTab::Status);
        assert!(
            (bridge
                .notch_host
                .popover_panel_rect()
                .expect("popover open")
                .height
                - 337.0)
                .abs()
                < f64::EPSILON
        );

        assert!(bridge.panel_motion.set_hover(ListGroup::Actions, Some(3)));
        assert!(
            bridge
                .panel_motion
                .set_pressed(Some(ControlId::RecallAvatar))
        );
        bridge.avatar.return_home();
        let mut tick = bridge.last_tick;
        for _ in 0..120 {
            tick += Duration::from_millis(16);
            let _ = bridge.step_animations(tick);
            if bridge.avatar.mode() == StageMode::Hidden {
                break;
            }
        }
        assert_eq!(bridge.avatar.mode(), StageMode::Hidden);
        assert!(!bridge.panel_motion.action_hovered);
        assert!((bridge.panel_motion.action_hover_alpha.target() - 0.0).abs() < f64::EPSILON);
        assert!(bridge.panel_motion.pressed_control.is_none());
        assert!((bridge.status_tab_body_height_pt() - 230.0).abs() < f64::EPSILON);
        assert!(
            (bridge
                .notch_host
                .popover_panel_rect()
                .expect("popover open")
                .height
                - 307.0)
                .abs()
                < f64::EPSILON
        );

        bridge.config_path = Some(
            std::env::temp_dir().join(format!("haru-test-nonexistent-{}.toml", process::id())),
        );
        assert!(bridge.panel_motion.set_hover(ListGroup::Agents, Some(0)));
        assert!(bridge.panel_motion.set_hover(ListGroup::Actions, Some(1)));
        assert!(bridge.panel_motion.set_hover(ListGroup::Actions, None));
        assert!(!bridge.panel_motion.agent_hovered);
        assert!(!bridge.panel_motion.action_hovered);
        assert!(bridge.panel_motion.set_hover(ListGroup::Agents, Some(0)));
        bridge.reload_config();
        assert!(!bridge.panel_motion.agent_hovered);
        assert!((bridge.panel_motion.agent_hover_alpha.target() - 0.0).abs() < f64::EPSILON);
        bridge.acp.shutdown_and_join();
    }

    #[test]
    fn reload_during_permission_restores_idle_and_clears_permission_hit_region() {
        let mut bridge = test_bridge();
        let cfg_path =
            std::env::temp_dir().join(format!("haru-test-reload-perm-{}.toml", process::id()));
        fs::write(
            &cfg_path,
            "active_agent = \"other\"\n[[agents]]\nid = \"other\"\nname = \"Other\"\ncommand = \"other\"\n",
        )
        .expect("write temp config");
        bridge.config_path = Some(cfg_path.clone());

        let dirty = bridge.apply_acp_event(AcpEvent::PermissionRequested {
            window_id: 42,
            request_id: 9,
            turn_generation: bridge.active_turn_generation,
            title: "Run test?".to_owned(),
            choices: vec![PermissionChoice {
                option_id: "allow".to_owned(),
                label: "Allow".to_owned(),
                is_allow: true,
            }],
        });
        assert!(dirty.avatar);
        assert_eq!(bridge.avatar.perch_ui(), PerchUiState::PermissionPrompt);
        let snap = bridge.avatar.snapshot();
        let perm_pt = Point2::new(snap.bar_center.x, snap.popover_top_y + 24.0);
        assert!(bridge.avatar.contains_interactive_point(perm_pt));

        bridge.reload_config();
        drop(fs::remove_file(&cfg_path));

        assert_eq!(bridge.permission_queue, VecDeque::new());
        assert_eq!(bridge.avatar.perch_ui(), PerchUiState::Idle);
        assert!(bridge.build_avatar_view_model().permission.is_none());
        assert!(!bridge.avatar.contains_interactive_point(perm_pt));
        bridge.acp.shutdown_and_join();
    }

    #[test]
    fn wrapped_text_and_empty_catalog_estimators_cover_multilingual_strings() {
        for locale in ["en", "zh", "ja"] {
            let catalog = Catalog::resolve([locale]);
            let msg = &catalog.messages.no_agent_configured;
            let menu_h = empty_agents_height_pt(msg, 182.0);
            let panel_h = empty_agents_height_pt(msg, 268.0);
            assert!(
                menu_h >= 44.0,
                "expected wrapped empty-agent height for {locale} menu (got={menu_h})"
            );
            assert!(
                panel_h >= 26.0,
                "expected positive empty-agent height for {locale} panel (got={panel_h})"
            );
        }
        let wide_ascii = "WWWWWWWWWWWWWWWWWWWWWWWWWWWWWW WWWWWWWWWWWWWWWWWWWWWWWWWWWWWW";
        let wide_lines = estimated_wrapped_lines(wide_ascii, 260.0, 8.4, 13.5, 9);
        assert!(
            wide_lines >= 2,
            "wide ASCII words should wrap conservatively (lines={wide_lines})"
        );
    }

    fn test_bridge_with_fallback() -> BridgeState {
        let (_acp_event_tx, acp_event_rx) = tokio_mpsc::unbounded_channel();
        let (live_tx, _live_rx) = tokio_mpsc::unbounded_channel();
        let acp = spawn_acp_runtime(None, live_tx);
        let mut bridge = BridgeState::new(
            None,
            Arc::new(FallbackBackend::new()),
            acp,
            acp_event_rx,
            CaptureQueue::new(),
            None,
        );
        bridge.active_agent_id = Some("test-agent".to_owned());
        bridge.anchored_pid = Some(1001);
        bridge.anchored_target = Some(AnchorTarget {
            window_id: 42,
            app_name: "Editor".to_owned(),
            bundle_id: Some("com.example.editor".to_owned()),
            window_title: Some("main.rs".to_owned()),
            cwd: None,
        });
        bridge.rebuild_agent_caches();
        bridge.rebuild_target_label();
        bridge.avatar.spawn_from_pinch_off(
            PinchOffSpawn {
                center: Point2::new(756.0, 120.0),
                velocity: (0.0, 200.0),
            },
            Point2::new(756.0, 140.0),
        );
        bridge
            .avatar
            .release_pointer(Some((42, Point2::new(500.0, 200.0))));
        bridge.avatar.step(0.5);
        bridge
    }

    #[test]
    fn non_composer_interactions_never_request_panel_focus() {
        let mut bridge = test_bridge_with_fallback();

        bridge.open_settings_tab();
        assert!(bridge.notch_host.popover_open());
        assert!(!bridge.composer_focus_requested);
        assert!(bridge.composer_caret_rect().is_none());

        let _ = bridge.handle_action(UiAction::SelectPopoverTab(NotchPopoverTab::Status));
        assert!(!bridge.composer_focus_requested);
        assert!(bridge.composer_caret_rect().is_none());

        let _ = bridge.handle_action(UiAction::Feed(ReactionTarget::NotchHost));
        assert_eq!(bridge.companion_state.feeds_today, 1);
        assert!(!bridge.composer_focus_requested);
        assert!(bridge.composer_caret_rect().is_none());

        bridge.open_avatar_menu();
        assert!(bridge.avatar.snapshot().menu_open);
        assert!(!bridge.composer_focus_requested);
        assert!(bridge.composer_caret_rect().is_none());

        assert!(bridge.handle_escape().notch);
        assert!(!bridge.notch_host.popover_open());
        assert!(!bridge.composer_focus_requested);

        assert!(bridge.handle_escape().avatar);
        assert!(!bridge.avatar.snapshot().menu_open);
        assert!(!bridge.composer_focus_requested);
        bridge.acp.shutdown_and_join();
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn composer_input_panel_events_drive_ime_draft_and_non_activating_lifecycle() {
        use haru_platform::macos::ComposerInputEvent;

        let mut bridge = test_bridge_with_fallback();

        // Opening ComposerBar requests non-activating input panel key focus and exposes caret rect.
        bridge.open_composer();
        assert_eq!(bridge.avatar.perch_ui(), PerchUiState::ComposerOpen);
        assert!(bridge.composer_focus_requested);
        let rect0 = bridge.composer_caret_rect().expect("caret rect while open");

        // Preedit updates IME span and shifts caret without changing draft; Commit appends and clears.
        assert!(
            bridge
                .handle_composer_input(ComposerInputEvent::Preedit("nihao".to_owned()))
                .avatar
        );
        assert_eq!(bridge.ime_preedit.as_ref(), "nihao");
        assert_eq!(bridge.draft.as_str(), "");
        let rect_preedit = bridge
            .composer_caret_rect()
            .expect("caret rect during preedit");
        assert!(rect_preedit.x > rect0.x);

        assert!(
            bridge
                .handle_composer_input(ComposerInputEvent::Commit("你好\nworld".to_owned()))
                .avatar
        );
        assert_eq!(bridge.ime_preedit.as_ref(), "");
        assert_eq!(bridge.draft.as_str(), "你好 world");

        // Backspace trims one char; ClearDraft empties draft; Submit submits and exits ComposerOpen.
        assert!(
            bridge
                .handle_composer_input(ComposerInputEvent::Backspace)
                .avatar
        );
        assert_eq!(bridge.draft.as_str(), "你好 worl");
        assert!(
            bridge
                .handle_composer_input(ComposerInputEvent::ClearDraft)
                .avatar
        );
        assert_eq!(bridge.draft.as_str(), "");

        assert!(bridge.paste_into_composer("ship\nit").avatar);
        assert_eq!(bridge.draft.as_str(), "ship it");
        assert!(
            bridge
                .handle_composer_input(ComposerInputEvent::Submit)
                .avatar
        );
        assert!(!bridge.composer_focus_requested);
        assert!(bridge.composer_caret_rect().is_none());

        // Async ACP permission request during ComposerOpen defers until exiting composer.
        bridge.suppress_events_up_to = None;
        bridge.open_composer();
        let req_dirty = bridge.apply_acp_event(AcpEvent::PermissionRequested {
            request_id: 99,
            window_id: 42,
            turn_generation: bridge.active_turn_generation,
            title: "Run command?".to_owned(),
            choices: vec![PermissionChoice {
                option_id: "allow".to_owned(),
                label: "Allow".to_owned(),
                is_allow: true,
            }],
        });
        assert!(!req_dirty.avatar);
        assert_eq!(bridge.avatar.perch_ui(), PerchUiState::ComposerOpen);
        assert_eq!(bridge.permission_queue.len(), 1);
        assert!(
            bridge
                .handle_composer_input(ComposerInputEvent::Cancel)
                .avatar
        );
        assert_eq!(bridge.avatar.perch_ui(), PerchUiState::PermissionPrompt);
        assert!(!bridge.composer_focus_requested);
        assert!(bridge.composer_caret_rect().is_none());

        // Blurred dismisses ComposerOpen and clears pending preedit.
        bridge.open_composer();
        bridge.set_ime_preedit("zhong");
        assert!(
            bridge
                .handle_composer_input(ComposerInputEvent::Blurred)
                .avatar
        );
        assert_ne!(bridge.avatar.perch_ui(), PerchUiState::ComposerOpen);
        assert!(!bridge.composer_focus_requested);
        assert_eq!(bridge.ime_preedit.as_ref(), "");
        assert!(bridge.composer_caret_rect().is_none());

        bridge.acp.shutdown_and_join();
    }

    #[test]
    fn view_model_animation_frames_share_arc_allocations_without_cloning_strings() {
        let mut bridge = test_bridge();
        bridge.agents = vec![AgentProfile {
            id: "omp".to_owned(),
            name: "OMP".to_owned(),
            command: "omp".to_owned(),
            args: vec!["--mode=acp".to_owned()],
            env: BTreeMap::new(),
        }];
        bridge.active_agent_id = Some("omp".to_owned());
        bridge.rebuild_agent_caches();
        bridge.draft.set("keep draft shared");
        bridge.set_ime_preedit("nihao");
        bridge.last_reaction = Some(Arc::from("purr."));
        bridge.settings_notice = Some(Arc::from("notice"));
        let _ = bridge.apply_acp_event(AcpEvent::OperationUpdate {
            window_id: 42,
            turn_generation: 1,
            phase: OperationPhase::Begin,
            status_line: None,
            text_delta: None,
        });
        let _ = bridge.apply_acp_event(AcpEvent::OperationUpdate {
            window_id: 42,
            turn_generation: 1,
            phase: OperationPhase::Delta,
            status_line: Some("Reading".to_owned()),
            text_delta: Some("hello ".to_owned()),
        });
        let _ = bridge.apply_acp_event(AcpEvent::OperationUpdate {
            window_id: 42,
            turn_generation: 1,
            phase: OperationPhase::Delta,
            status_line: None,
            text_delta: Some("world".to_owned()),
        });

        let avatar1 = bridge.build_avatar_view_model();
        let notch1 = bridge.build_notch_view_model();
        let _ = bridge.step_animations(bridge.last_tick + Duration::from_millis(16));
        let avatar2 = bridge.build_avatar_view_model();
        let notch2 = bridge.build_notch_view_model();

        assert!(avatar1.copy.ptr_eq(&avatar2.copy));
        assert!(notch1.copy.ptr_eq(&notch2.copy));
        assert!(Arc::ptr_eq(
            &avatar1.composer.draft,
            &avatar2.composer.draft
        ));
        assert!(Arc::ptr_eq(
            &avatar1.composer.ime_preedit,
            &avatar2.composer.ime_preedit
        ));
        assert!(Arc::ptr_eq(
            &avatar1.composer.target_label,
            &avatar2.composer.target_label
        ));
        assert!(Arc::ptr_eq(
            &avatar1.status_menu.agents,
            &avatar2.status_menu.agents
        ));
        assert!(Arc::ptr_eq(
            &avatar1.status_menu.mood_label,
            &avatar2.status_menu.mood_label
        ));
        let r1 = avatar1.reply.as_ref().expect("first reply");
        let r2 = avatar2.reply.as_ref().expect("second reply");
        assert_eq!(r1.text.as_ref(), "hello world");
        assert!(Arc::ptr_eq(&r1.text, &r2.text));
        assert!(Arc::ptr_eq(
            r1.tool_line.as_ref().expect("tool line"),
            r2.tool_line.as_ref().expect("tool line")
        ));
        assert!(Arc::ptr_eq(
            notch1.settings.active_agent_command.as_ref().expect("cmd"),
            notch2.settings.active_agent_command.as_ref().expect("cmd")
        ));
        assert!(Arc::ptr_eq(
            notch1.settings.notice.as_ref().expect("notice"),
            notch2.settings.notice.as_ref().expect("notice")
        ));
        assert!(Arc::ptr_eq(
            avatar1
                .status_menu
                .reaction_line
                .as_ref()
                .expect("reaction"),
            avatar2
                .status_menu
                .reaction_line
                .as_ref()
                .expect("reaction")
        ));
        bridge.acp.shutdown_and_join();
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn composer_outside_click_clears_focus_request_and_caret() {
        let mut bridge = test_bridge_with_fallback();

        bridge.open_composer();
        assert!(bridge.composer_focus_requested);
        assert!(bridge.composer_caret_rect().is_some());
        assert!(
            bridge
                .dismiss_outside_popovers(Point2::new(50.0, 700.0))
                .avatar
        );
        assert_eq!(bridge.avatar.perch_ui(), PerchUiState::Idle);
        assert!(!bridge.composer_focus_requested);
        assert!(bridge.composer_caret_rect().is_none());
        bridge.acp.shutdown_and_join();
    }

    #[cfg(target_os = "macos")]
    fn maximized_test_bridge() -> BridgeState {
        let max_win = haru_platform::WindowSnapshot {
            id: WindowId(77),
            pid: 4242,
            app_name: "Antigravity".to_owned(),
            bundle_id: Some("com.example.antigravity".to_owned()),
            title: Some("haru".to_owned()),
            bounds: haru_platform::Rect::new(0.0, 33.0, 1512.0, 873.0),
            z_order: 0,
        };
        let (_acp_event_tx, acp_event_rx) = tokio_mpsc::unbounded_channel();
        let (live_tx, _live_rx) = tokio_mpsc::unbounded_channel();
        let acp = spawn_acp_runtime(None, live_tx);
        BridgeState::new(
            None,
            Arc::new(DynamicWindowsBackend {
                inner: FallbackBackend::new(),
                windows: Mutex::new(vec![max_win]),
            }),
            acp,
            acp_event_rx,
            CaptureQueue::new(),
            None,
        )
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn redocking_onto_same_maximized_window_keeps_notch_host_at_rest() {
        use haru_platform::macos::{PointerEvent, PointerEventKind};

        let mut bridge = maximized_test_bridge();
        let ptr = |kind, x, y| PointerEvent {
            kind,
            location: Point::new(x, y),
            is_local: true,
        };

        // 1. Pull Haru out of the notch, settle NotchHost to Rest, and dock onto the top-flush app.
        let _ = bridge.handle_pointer_event(ptr(PointerEventKind::LeftMouseDown, 756.0, 41.0));
        let _ = bridge.handle_pointer_event(ptr(PointerEventKind::LeftMouseDragged, 756.0, 160.0));
        assert_eq!(bridge.avatar.mode(), StageMode::FreeDrag);
        for _ in 0..80 {
            bridge.notch_host.step(1.0 / 60.0);
        }
        assert_eq!(bridge.notch_host.mode(), NotchHostMode::Rest);
        let _ = bridge.handle_pointer_event(ptr(PointerEventKind::LeftMouseUp, 660.0, 46.0));
        assert_eq!(bridge.avatar.mode(), StageMode::WindowPerch);
        assert_eq!(
            bridge.anchored_target.as_ref().map(|t| t.window_id),
            Some(77)
        );
        for _ in 0..60 {
            bridge.avatar.step(1.0 / 60.0);
        }

        // 2. Pull the docked cat down and re-dock onto central spots on the same window top.
        for drop_pt in [(680.0, 46.0), (750.0, 62.0)] {
            let cat = bridge.avatar.cat_hit_rect();
            let cat_pt = (cat.center_x(), cat.height.mul_add(0.5, cat.y));
            let _ = bridge.handle_pointer_event(ptr(
                PointerEventKind::LeftMouseDown,
                cat_pt.0,
                cat_pt.1,
            ));
            let _ = bridge.handle_pointer_event(ptr(
                PointerEventKind::LeftMouseDragged,
                cat_pt.0,
                cat_pt.1 + 95.0,
            ));
            assert_eq!(bridge.avatar.mode(), StageMode::FreeDrag);
            let _ = bridge.handle_pointer_event(ptr(
                PointerEventKind::LeftMouseUp,
                drop_pt.0,
                drop_pt.1,
            ));
            assert_eq!(bridge.avatar.mode(), StageMode::WindowPerch);
            assert_eq!(
                bridge.anchored_target.as_ref().map(|t| t.window_id),
                Some(77)
            );
            assert_eq!(bridge.notch_host.mode(), NotchHostMode::Rest);
            assert_eq!(bridge.notch_host.snapshot().stretch_ratio, 0.0);
            for _ in 0..60 {
                bridge.avatar.step(1.0 / 60.0);
                bridge.notch_host.step(1.0 / 60.0);
                assert_eq!(bridge.notch_host.mode(), NotchHostMode::Rest);
            }
            let av_rect = bridge.avatar.cat_hit_rect();
            let nh_rect = bridge.notch_host.cat_hit_rect();
            let overlaps = av_rect.x < nh_rect.right()
                && av_rect.right() > nh_rect.x
                && av_rect.y < nh_rect.bottom()
                && av_rect.bottom() > nh_rect.y;
            assert!(
                !overlaps,
                "perched avatar {av_rect:?} must not overlap notch host {nh_rect:?}"
            );
        }
        bridge.acp.shutdown_and_join();
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn catching_avatar_mid_return_resumes_free_drag_and_clears_anticipation() {
        use haru_platform::macos::{PointerEvent, PointerEventKind};

        let mut bridge = maximized_test_bridge();
        bridge.avatar.spawn_from_pinch_off(
            PinchOffSpawn {
                center: Point2::new(756.0, 120.0),
                velocity: (0.0, 0.0),
            },
            Point2::new(756.0, 120.0),
        );
        bridge.clear_anchor_and_return_home();
        bridge
            .notch_host
            .anticipate_return(Point2::new(756.0, 80.0));
        bridge.notch_host.step(1.0 / 60.0);
        assert!(bridge.notch_host.snapshot().stretch_ratio > 0.0);
        assert_eq!(bridge.avatar.mode(), StageMode::ReturningHome);
        let mid = bridge.avatar.cat_hit_rect();
        let dirty = bridge.handle_pointer_event(PointerEvent {
            kind: PointerEventKind::LeftMouseDown,
            location: Point::new(mid.center_x(), mid.height.mul_add(0.5, mid.y)),
            is_local: true,
        });
        assert!(dirty.0.avatar && dirty.0.notch);
        assert_eq!(bridge.avatar.mode(), StageMode::FreeDrag);
        assert_eq!(bridge.notch_host.mode(), NotchHostMode::Rest);
        for _ in 0..60 {
            bridge.notch_host.step(1.0 / 60.0);
        }
        assert_eq!(
            bridge.notch_host.snapshot().stretch_ratio,
            0.0,
            "catching mid-return must settle notch host anticipation back to zero"
        );
        bridge.acp.shutdown_and_join();
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn composer_drag_out_and_release_reconciles_hit_test() {
        use haru_platform::macos::{PointerEvent, PointerEventKind};

        let mut bridge = maximized_test_bridge();
        bridge.avatar.spawn_from_pinch_off(
            PinchOffSpawn {
                center: Point2::new(660.0, 45.0),
                velocity: (0.0, 0.0),
            },
            Point2::new(660.0, 45.0),
        );
        bridge
            .avatar
            .release_pointer(Some((77, Point2::new(660.0, 33.0))));
        bridge.open_composer();
        for _ in 0..60 {
            bridge.avatar.step(1.0 / 60.0);
        }
        bridge.last_avatar_hit_test = Some(true);
        let bar = bridge.avatar.cat_hit_rect();
        let inside = Point::new(bar.center_x(), bar.height.mul_add(0.5, bar.y));
        let outside = Point::new(120.0, 620.0);

        let _ = bridge.handle_pointer_event(PointerEvent {
            kind: PointerEventKind::LeftMouseDown,
            location: inside,
            is_local: true,
        });
        let drag_dirty = bridge.handle_pointer_event(PointerEvent {
            kind: PointerEventKind::LeftMouseDragged,
            location: outside,
            is_local: true,
        });
        assert!(drag_dirty.0.avatar);
        // Simulate stale hit-test right before mouse-up outside the bar.
        bridge.last_avatar_hit_test = Some(true);
        let up_dirty = bridge.handle_pointer_event(PointerEvent {
            kind: PointerEventKind::LeftMouseUp,
            location: outside,
            is_local: true,
        });
        assert!(
            up_dirty.0.avatar,
            "releasing outside composer must request hit-test resync"
        );
        bridge.acp.shutdown_and_join();
    }

    struct DynamicWindowsBackend {
        inner: FallbackBackend,
        windows: Mutex<Vec<haru_platform::WindowSnapshot>>,
    }

    impl PlatformBackend for DynamicWindowsBackend {
        fn primary_notch_spec(&self) -> haru_platform::NotchSpec {
            haru_platform::NotchSpec {
                screen_bounds: haru_platform::Rect::new(0.0, 0.0, 1512.0, 982.0),
                home_rect: haru_platform::Rect::new(660.0, 0.0, 192.0, 32.0),
                usable_top_y: 33.0,
                has_hardware_notch: true,
            }
        }

        fn configure_overlay_window(
            &self,
            window: raw_window_handle::WindowHandle<'_>,
            level: OverlayLevel,
        ) {
            self.inner.configure_overlay_window(window, level);
        }

        fn cursor_position(&self) -> Point {
            self.inner.cursor_position()
        }

        fn list_visible_windows(&self, _exclude_pid: u32) -> Vec<haru_platform::WindowSnapshot> {
            self.windows
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .clone()
        }

        fn resolve_process_cwd(&self, pid: u32) -> Option<PathBuf> {
            self.inner.resolve_process_cwd(pid)
        }

        fn can_capture_without_prompt(&self) -> bool {
            false
        }

        fn capture_window(
            &self,
            window_id: WindowId,
            quality: CaptureQuality,
        ) -> Result<CapturedFrame, haru_platform::PlatformError> {
            self.inner.capture_window(window_id, quality)
        }
    }

    #[test]
    fn refresh_anchor_checks_nudged_occlusion_and_bar_center_invalidation() {
        let target_bounds = haru_platform::Rect::new(0.0, 33.0, 1512.0, 873.0);
        let target_win = haru_platform::WindowSnapshot {
            id: WindowId(77),
            pid: 4242,
            app_name: "Antigravity".to_owned(),
            bundle_id: Some("com.example.antigravity".to_owned()),
            title: Some("haru".to_owned()),
            bounds: target_bounds,
            z_order: 1,
        };
        let blocker = haru_platform::WindowSnapshot {
            id: WindowId(88),
            pid: 5151,
            app_name: "Blocker".to_owned(),
            bundle_id: None,
            title: None,
            bounds: haru_platform::Rect::new(660.0, 33.0, 56.0, 200.0),
            z_order: 0,
        };
        let backend = Arc::new(DynamicWindowsBackend {
            inner: FallbackBackend::new(),
            windows: Mutex::new(vec![blocker, target_win.clone()]),
        });
        let (_acp_event_tx, acp_event_rx) = tokio_mpsc::unbounded_channel();
        let (live_tx, _live_rx) = tokio_mpsc::unbounded_channel();
        let acp = spawn_acp_runtime(None, live_tx);
        let backend_dyn = Arc::clone(&backend);
        let mut bridge = BridgeState::new(
            None,
            backend_dyn,
            acp,
            acp_event_rx,
            CaptureQueue::new(),
            None,
        );
        bridge.anchor = Some(WindowAnchor {
            window_id: WindowId(77),
            pid: 4242,
            anchor_ratio: 750.0 / 1512.0,
            last_bounds: target_bounds,
        });
        bridge.avatar.spawn_from_pinch_off(
            PinchOffSpawn {
                center: Point2::new(688.0, 45.0),
                velocity: (0.0, 0.0),
            },
            Point2::new(688.0, 45.0),
        );
        bridge
            .avatar
            .release_pointer(Some((77, Point2::new(688.0, 33.0))));
        for _ in 0..60 {
            bridge.avatar.step(1.0 / 60.0);
        }

        // Occlusion at nudged x=688 must hide Avatar and dismiss ComposerOpen while keeping draft.
        bridge.open_composer();
        bridge.draft.set("keep me");
        assert!(bridge.refresh_anchor().avatar);
        assert!(bridge.avatar.snapshot().occluded);
        assert_ne!(bridge.avatar.perch_ui(), PerchUiState::ComposerOpen);
        assert!(!bridge.composer_focus_requested);
        assert_eq!(bridge.draft.as_str(), "keep me");

        // Shifting a top-flush 600pt window changes bar_center.x while cat_center stays at 824.
        let win_a = haru_platform::WindowSnapshot {
            bounds: haru_platform::Rect::new(680.0, 33.0, 600.0, 500.0),
            z_order: 0,
            ..target_win.clone()
        };
        *backend
            .windows
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = vec![win_a];
        bridge.anchor = Some(WindowAnchor {
            window_id: WindowId(77),
            pid: 4242,
            anchor_ratio: 78.0 / 600.0,
            last_bounds: haru_platform::Rect::new(680.0, 33.0, 600.0, 500.0),
        });
        let _ = bridge.refresh_anchor();
        let before_bar_x = bridge.avatar.snapshot().bar_center.x;
        let before_cat_x = bridge.avatar.snapshot().cat_center.x;
        let win_b = haru_platform::WindowSnapshot {
            bounds: haru_platform::Rect::new(740.0, 33.0, 600.0, 500.0),
            z_order: 0,
            ..target_win
        };
        *backend
            .windows
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = vec![win_b];
        assert!(
            bridge.refresh_anchor().avatar,
            "moving bar_center.x with fixed cat_center and envelope must invalidate Avatar"
        );
        assert!((bridge.avatar.snapshot().cat_center.x - before_cat_x).abs() < f64::EPSILON);
        assert!((bridge.avatar.snapshot().bar_center.x - before_bar_x).abs() > 10.0);
        bridge.acp.shutdown_and_join();
    }

    #[cfg(target_os = "macos")]
    fn step_both(bridge: &mut BridgeState, frames: usize) {
        for _ in 0..frames {
            bridge.notch_host.step(1.0 / 60.0);
            bridge.avatar.step(1.0 / 60.0);
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn pat_and_drag_reactions_stay_isolated_between_notch_host_and_avatar() {
        use haru_platform::macos::{PointerEvent, PointerEventKind};

        let mut bridge = test_bridge();
        assert_eq!(bridge.avatar.mode(), StageMode::WindowPerch);
        let notch_cat = bridge.notch_host.cat_hit_rect();
        let notch_pt = Point::new(
            notch_cat.center_x(),
            notch_cat.height.mul_add(0.5, notch_cat.y),
        );

        // Patting NotchHost makes only NotchHost smile while perched Avatar stays neutral.
        let _ = bridge.handle_pointer_event(PointerEvent {
            kind: PointerEventKind::LeftMouseDown,
            location: notch_pt,
            is_local: true,
        });
        let _ = bridge.handle_pointer_event(PointerEvent {
            kind: PointerEventKind::LeftMouseUp,
            location: notch_pt,
            is_local: true,
        });
        step_both(&mut bridge, 12);
        assert!(
            bridge.notch_host.snapshot().happy_morph > 0.0,
            "patting NotchHost must smile on NotchHost"
        );
        assert_eq!(bridge.avatar.snapshot().happy_morph, 0.0);
        assert_eq!(bridge.avatar.snapshot().heart_progress, 0.0);

        // Starting a drag clears any prior pat smile and cancelled/full pulls never smile.
        for dy in [60.0, 110.0] {
            let _ = bridge.handle_pointer_event(PointerEvent {
                kind: PointerEventKind::LeftMouseDown,
                location: notch_pt,
                is_local: true,
            });
            let _ = bridge.handle_pointer_event(PointerEvent {
                kind: PointerEventKind::LeftMouseDragged,
                location: Point::new(notch_pt.x, notch_pt.y + dy),
                is_local: true,
            });
            let _ = bridge.handle_pointer_event(PointerEvent {
                kind: PointerEventKind::LeftMouseUp,
                location: Point::new(notch_pt.x, notch_pt.y + dy),
                is_local: true,
            });
            step_both(&mut bridge, 12);
            assert_eq!(bridge.notch_host.snapshot().happy_morph, 0.0);
            assert_eq!(bridge.avatar.snapshot().happy_morph, 0.0);
        }

        // Feed from NotchHost's popover smiles only on NotchHost and never closes an open Composer.
        bridge.open_composer();
        bridge.open_settings_tab();
        let _ = bridge.handle_action(UiAction::Feed(ReactionTarget::NotchHost));
        step_both(&mut bridge, 12);
        assert!(bridge.notch_host.snapshot().happy_morph > 0.0);
        assert_eq!(bridge.avatar.snapshot().happy_morph, 0.0);
        assert_eq!(bridge.avatar.perch_ui(), PerchUiState::ComposerOpen);
        bridge.restore_perch_ui();

        // Re-perch Avatar, verify Feed from Avatar's menu smiles only on Avatar even if the menu
        // closed before the queued action ran, and undocking clears the smile immediately.
        bridge.avatar.undock_to_free_drag(Point2::new(500.0, 200.0));
        bridge
            .avatar
            .release_pointer(Some((42, Point2::new(500.0, 200.0))));
        step_both(&mut bridge, 60);
        bridge.notch_host.trigger_happy_eyes(0.0);
        step_both(&mut bridge, 20);
        assert_eq!(bridge.notch_host.snapshot().happy_morph, 0.0);

        let _ = bridge.handle_action(UiAction::Feed(ReactionTarget::Avatar));
        step_both(&mut bridge, 12);
        assert_eq!(bridge.notch_host.snapshot().happy_morph, 0.0);
        assert!(bridge.avatar.snapshot().happy_morph > 0.0);

        bridge.avatar.undock_to_free_drag(Point2::new(500.0, 220.0));
        assert_eq!(bridge.avatar.snapshot().happy_morph, 0.0);
        assert_eq!(bridge.notch_host.snapshot().happy_morph, 0.0);
        bridge.acp.shutdown_and_join();
    }

    #[test]
    fn drain_acp_events_batches_deltas_supports_tool_only_and_cancels_permission() {
        let (acp_event_tx, mut bridge) = test_bridge_with_tx();

        // Tool-only status delta before prose initializes a streaming ReplyCardVm.
        acp_event_tx
            .send(AcpEvent::OperationUpdate {
                window_id: 42,
                turn_generation: 2,
                phase: OperationPhase::Begin,
                status_line: None,
                text_delta: None,
            })
            .expect("send begin");
        acp_event_tx
            .send(AcpEvent::OperationUpdate {
                window_id: 42,
                turn_generation: 2,
                phase: OperationPhase::Delta,
                status_line: Some("Reading bridge.rs".to_owned()),
                text_delta: None,
            })
            .expect("send tool delta");
        assert!(bridge.drain_acp_events().avatar);
        assert_eq!(bridge.avatar.perch_ui(), PerchUiState::ReplyVisible);
        assert_eq!(
            bridge.reply.as_ref().and_then(|r| r.tool_line.as_deref()),
            Some("Reading bridge.rs")
        );

        // Multiple prose deltas in one drain publish a single Arc<str> snapshot.
        for chunk in ["one ", "two ", "three"] {
            acp_event_tx
                .send(AcpEvent::OperationUpdate {
                    window_id: 42,
                    turn_generation: 2,
                    phase: OperationPhase::Delta,
                    status_line: None,
                    text_delta: Some(chunk.to_owned()),
                })
                .expect("send prose delta");
        }
        assert!(bridge.drain_acp_events().avatar);
        assert!(!bridge.reply_text_dirty);
        assert_eq!(
            bridge.reply.as_ref().map(|r| r.text.as_ref()),
            Some("one two three")
        );

        // Cancelling while awaiting permission exits PermissionPrompt cleanly.
        acp_event_tx
            .send(AcpEvent::PermissionRequested {
                request_id: 11,
                window_id: 42,
                turn_generation: 2,
                title: "Run check?".to_owned(),
                choices: vec![PermissionChoice {
                    option_id: "allow".to_owned(),
                    label: "Allow".to_owned(),
                    is_allow: true,
                }],
            })
            .expect("send permission");
        assert!(bridge.drain_acp_events().avatar);
        assert_eq!(bridge.avatar.perch_ui(), PerchUiState::PermissionPrompt);

        acp_event_tx
            .send(AcpEvent::OperationUpdate {
                window_id: 42,
                turn_generation: 2,
                phase: OperationPhase::Cancelled,
                status_line: Some("Cancelled".to_owned()),
                text_delta: None,
            })
            .expect("send cancelled");
        assert!(bridge.drain_acp_events().avatar);
        assert_eq!(bridge.permission_queue, VecDeque::new());
        assert_eq!(bridge.avatar.perch_ui(), PerchUiState::ReplyVisible);
        bridge.acp.shutdown_and_join();
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn enqueue_pointer_event_preserves_order_and_coalesces_consecutive_moves() {
        use haru_platform::macos::{PointerEvent, PointerEventKind};

        let mut queue = VecDeque::new();
        enqueue_pointer_event(
            &mut queue,
            PointerEvent {
                kind: PointerEventKind::Moved,
                location: Point::new(10.0, 10.0),
                is_local: false,
            },
        );
        enqueue_pointer_event(
            &mut queue,
            PointerEvent {
                kind: PointerEventKind::Moved,
                location: Point::new(20.0, 20.0),
                is_local: false,
            },
        );
        enqueue_pointer_event(
            &mut queue,
            PointerEvent {
                kind: PointerEventKind::LeftMouseDown,
                location: Point::new(20.0, 20.0),
                is_local: true,
            },
        );
        enqueue_pointer_event(
            &mut queue,
            PointerEvent {
                kind: PointerEventKind::Moved,
                location: Point::new(80.0, 80.0),
                is_local: false,
            },
        );
        assert_eq!(queue.len(), 3);
        assert_eq!(queue[0].kind, PointerEventKind::Moved);
        assert_eq!(queue[0].location, Point::new(20.0, 20.0));
        assert_eq!(queue[1].kind, PointerEventKind::LeftMouseDown);
        assert_eq!(queue[2].kind, PointerEventKind::Moved);
        assert_eq!(queue[2].location, Point::new(80.0, 80.0));
    }

    #[test]
    fn draft_buffer_blankness_cache_and_visible_window_track_tail() {
        let mut draft = DraftBuffer::new();
        assert!(draft.is_blank());
        draft.push_str("   ");
        assert!(draft.is_blank());
        draft.push('a');
        assert!(!draft.is_blank());
        assert_eq!(draft.pop(), Some('a'));
        assert!(draft.is_blank());
        draft.push_str("keep");
        assert!(!draft.is_blank());
        draft.clear();
        assert!(draft.is_blank());

        let mut long_draft = "a".repeat(80);
        long_draft.push_str("TAIL");
        let (vis_draft, vis_preedit, adv) = visible_composer_window(&long_draft, "你好");
        assert!(vis_draft.ends_with("TAIL"));
        assert!(vis_draft.len() < long_draft.len());
        assert_eq!(vis_preedit, "你好");
        assert!(adv <= 252.0);
    }

    #[test]
    fn escape_after_idle_composer_wakes_with_one_frame_step_and_retracts_monotonically() {
        let mut bridge = test_bridge();
        bridge.interaction.reduced_motion = Some(false);
        bridge.avatar.set_reduced_motion(false);
        bridge.open_composer();
        for _ in 0..45 {
            let _ = bridge.step_animations(bridge.last_tick + ANIMATION_FRAME_INTERVAL);
        }
        assert_eq!(bridge.avatar.perch_ui(), PerchUiState::ComposerOpen);
        assert!(bridge.avatar.bar_morph() > 0.99);

        // Simulate sitting idle for 5 seconds before pressing Esc.
        let wake_now = bridge.last_tick + Duration::from_secs(5);
        bridge.next_anim_frame = None;
        let dirty = bridge.handle_escape();
        assert!(dirty.avatar);
        assert_eq!(bridge.avatar.perch_ui(), PerchUiState::Idle);

        bridge.prepare_animation_wake(wake_now);
        let _ = bridge.step_animations(wake_now);
        let first_morph = bridge.avatar.bar_morph();
        assert!(
            first_morph > 0.80 && first_morph < 1.0,
            "wake from idle should step ~16ms instead of jumping by 50ms, got {first_morph}"
        );

        let mut prev_morph = first_morph;
        let mut tick = wake_now;
        for _ in 0..60 {
            tick += ANIMATION_FRAME_INTERVAL;
            let _ = bridge.step_animations(tick);
            let next_morph = bridge.avatar.bar_morph();
            assert!(
                next_morph <= prev_morph + 1e-6,
                "bar_morph must retract monotonically: {prev_morph} -> {next_morph}"
            );
            prev_morph = next_morph;
        }
        assert!(
            prev_morph <= 0.005,
            "expected settled bar_morph, got {prev_morph}"
        );
        bridge.acp.shutdown_and_join();
    }
}
