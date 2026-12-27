//! Self-contained UI view models and localized copy for Wave 1 and Wave 2 integration.

use std::ops::Deref;
use std::sync::{Arc, OnceLock};

use crate::physics::{PerchUiState, StageMode};

static EMPTY_SHARED_STR: OnceLock<Arc<str>> = OnceLock::new();

/// Returns a cached empty `Arc<str>` so empty defaults avoid heap allocations.
pub(crate) fn empty_shared_str() -> Arc<str> {
    Arc::clone(EMPTY_SHARED_STR.get_or_init(|| Arc::from("")))
}

/// Active visual theme for translucent surfaces and border rings.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum ThemeMode {
    /// Light translucent surface with dark layered ring shadows.
    #[default]
    Light,
    /// Dark translucent surface with single white border ring.
    Dark,
}

impl ThemeMode {
    /// Returns the root Tailwind class string for this theme.
    #[must_use]
    pub const fn root_class(self) -> &'static str {
        match self {
            Self::Light => "fixed inset-0 w-full h-full bg-transparent text-zinc-900 font-sans",
            Self::Dark => "dark fixed inset-0 w-full h-full bg-transparent text-zinc-100 font-sans",
        }
    }
}

/// Identifies which overlay window a [`HaruViewModel`] drives.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum WindowRole {
    /// Permanent fixed Notch Host window under the camera notch.
    #[default]
    NotchHost,
    /// Split-off Avatar Cat window dragged freely or perched on an app window.
    Avatar,
}

/// Active tab inside the Notch Host popover.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum NotchPopoverTab {
    /// Quick companion status, agent list, and actions.
    #[default]
    Status,
    /// Persisted Haru preferences and `config.toml` controls.
    Settings,
}

/// Persisted motion preference mirrored from `InteractionConfig::reduced_motion`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum MotionPrefVm {
    /// Follow the operating system preference (`None`).
    #[default]
    System,
    /// Always use full spring animations (`Some(false)`).
    Standard,
    /// Reduce motion and settle springs quickly (`Some(true)`).
    Reduced,
}

/// Persisted interface locale preference mirrored from `HaruConfig::locale`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum LocalePrefVm {
    /// Follow the operating system locale (`None`).
    #[default]
    System,
    /// Simplified Chinese (`"zh"`).
    Zh,
    /// English (`"en"`).
    En,
    /// Japanese (`"ja"`).
    Ja,
}

impl LocalePrefVm {
    /// Converts a persisted config locale string into a selector variant.
    #[must_use]
    pub fn from_config(raw: Option<&str>) -> Self {
        match raw.map(str::trim) {
            Some(tag) if tag.eq_ignore_ascii_case("zh") => Self::Zh,
            Some(tag) if tag.eq_ignore_ascii_case("en") => Self::En,
            Some(tag) if tag.eq_ignore_ascii_case("ja") => Self::Ja,
            _ => Self::System,
        }
    }

    /// Converts this selector variant into the value written to `config.toml`.
    #[must_use]
    pub const fn to_config_value(self) -> Option<&'static str> {
        match self {
            Self::System => None,
            Self::Zh => Some("zh"),
            Self::En => Some("en"),
            Self::Ja => Some("ja"),
        }
    }
}

/// Supported UI locales matching `haru-core`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum UiLocale {
    /// English interface strings.
    #[default]
    En,
    /// Simplified Chinese interface strings.
    Zh,
    /// Japanese interface strings.
    Ja,
}

/// Localized desktop UI copy fields stored behind [`LocaleCopy`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocaleCopyFields {
    /// Placeholder inside the composer when idle.
    pub composer_placeholder: String,
    /// Placeholder inside the composer while a turn is running (steer mid-turn).
    pub composer_steer_placeholder: String,
    /// Primary send button label when idle.
    pub send_label: String,
    /// Primary send button label while steering a running turn.
    pub steer_label: String,
    /// Vision chip label for delta-gated auto capture (`1120px`).
    pub vision_auto_label: String,
    /// Vision chip label for forced high-detail capture (`1920px`).
    pub vision_hd_label: String,
    /// Vision chip label when screenshots are disabled.
    pub vision_off_label: String,
    /// Quiet status label shown while an ACP turn is active.
    pub status_thinking: String,
    /// Quiet status label shown while waiting for permission approval.
    pub status_waiting_approval: String,
    /// Quiet status label shown after a turn is cancelled by barge-in.
    pub status_cancelled: String,
    /// Status menu label for feeding Haru a treat.
    pub menu_feed: String,
    /// Status menu label for returning Haru to the notch.
    pub menu_return_notch: String,
    /// Status menu label for resetting the active workspace session.
    pub menu_reset_session: String,
    /// Menu action opening the Settings tab on the Notch Host.
    pub menu_open_settings: String,
    /// Menu action recalling the detached Avatar Cat back into the notch.
    pub menu_recall_avatar: String,
    /// Status menu label for quitting Haru.
    pub menu_quit: String,
    /// Section heading for configured ACP agents.
    pub menu_agents_heading: String,
    /// Tab title for the quick status view inside the Notch Host popover.
    pub tab_status: String,
    /// Tab title for the settings view inside the Notch Host popover.
    pub tab_settings: String,
    /// Row label for screenshot capture mode in Settings.
    pub settings_vision_label: String,
    /// Row label for pinch-off pull distance in Settings.
    pub settings_pull_distance_label: String,
    /// Row label for animation motion mode in Settings.
    pub settings_motion_label: String,
    /// Option label following system motion or locale settings.
    pub settings_system_label: String,
    /// Option label forcing standard motion animations.
    pub settings_motion_standard_label: String,
    /// Option label enabling reduced motion animations.
    pub settings_motion_reduced_label: String,
    /// Row label for interface language in Settings.
    pub settings_language_label: String,
    /// Button label opening `config.toml` in the default editor.
    pub settings_edit_config_label: String,
    /// Button label reloading `config.toml` from disk.
    pub settings_reload_label: String,
    /// Accessibility label for closing the popover.
    pub close_label: String,
    /// Prefix label for prompt cache telemetry.
    pub cache_label: String,
    /// Short hint shown when post-warmup prompt cache hit rate drops below 90%.
    pub cache_low_hint: String,
    /// Shown when no ACP agent is configured or detected.
    pub no_agent_configured: String,
    /// Short label for daily pat count.
    pub pats_label: String,
    /// Short label for daily treat/feed count.
    pub feeds_label: String,
    /// Hint shown under permission choice pills.
    pub approval_hint: String,
}

impl LocaleCopyFields {
    /// Builds default localized copy for `locale`.
    #[expect(
        clippy::too_many_lines,
        reason = "flat localized copy table covering En, Zh, and Ja strings"
    )]
    #[must_use]
    pub fn for_locale(locale: UiLocale) -> Self {
        match locale {
            UiLocale::En => Self {
                composer_placeholder: "Message...".to_owned(),
                composer_steer_placeholder: "Steer...".to_owned(),
                send_label: "Send".to_owned(),
                steer_label: "Steer".to_owned(),
                vision_auto_label: "Auto".to_owned(),
                vision_hd_label: "HD".to_owned(),
                vision_off_label: "Off".to_owned(),
                status_thinking: "Thinking".to_owned(),
                status_waiting_approval: "Approval needed".to_owned(),
                status_cancelled: "Turn updated".to_owned(),
                menu_feed: "Give treat".to_owned(),
                menu_return_notch: "Return to notch".to_owned(),
                menu_reset_session: "Reset session".to_owned(),
                menu_open_settings: "Open Settings…".to_owned(),
                menu_recall_avatar: "Recall cat".to_owned(),
                menu_quit: "Quit Haru".to_owned(),
                menu_agents_heading: "Agent".to_owned(),
                tab_status: "Status".to_owned(),
                tab_settings: "Settings".to_owned(),
                settings_vision_label: "Capture".to_owned(),
                settings_pull_distance_label: "Pull distance".to_owned(),
                settings_motion_label: "Motion".to_owned(),
                settings_system_label: "System".to_owned(),
                settings_motion_standard_label: "Standard".to_owned(),
                settings_motion_reduced_label: "Reduced".to_owned(),
                settings_language_label: "Language".to_owned(),
                settings_edit_config_label: "Edit config.toml".to_owned(),
                settings_reload_label: "Reload".to_owned(),
                close_label: "Close".to_owned(),
                cache_label: "Cache".to_owned(),
                cache_low_hint: "Low hit rate".to_owned(),
                no_agent_configured: "No agent configured".to_owned(),
                pats_label: "pats today".to_owned(),
                feeds_label: "treats today".to_owned(),
                approval_hint: "Press 1–9 or click to decide".to_owned(),
            },
            UiLocale::Zh => Self {
                composer_placeholder: "发消息...".to_owned(),
                composer_steer_placeholder: "补充指令...".to_owned(),
                send_label: "发送".to_owned(),
                steer_label: "插入".to_owned(),
                vision_auto_label: "自动".to_owned(),
                vision_hd_label: "高清".to_owned(),
                vision_off_label: "关闭".to_owned(),
                status_thinking: "思考中".to_owned(),
                status_waiting_approval: "等待确认".to_owned(),
                status_cancelled: "已切换方向".to_owned(),
                menu_feed: "喂点零食".to_owned(),
                menu_return_notch: "回到刘海".to_owned(),
                menu_reset_session: "重置会话".to_owned(),
                menu_open_settings: "打开设置…".to_owned(),
                menu_recall_avatar: "收回小猫".to_owned(),
                menu_quit: "退出 Haru".to_owned(),
                menu_agents_heading: "助手".to_owned(),
                tab_status: "状态".to_owned(),
                tab_settings: "设置".to_owned(),
                settings_vision_label: "截图".to_owned(),
                settings_pull_distance_label: "拉出距离".to_owned(),
                settings_motion_label: "动效".to_owned(),
                settings_system_label: "系统".to_owned(),
                settings_motion_standard_label: "标准".to_owned(),
                settings_motion_reduced_label: "减弱".to_owned(),
                settings_language_label: "语言".to_owned(),
                settings_edit_config_label: "编辑 config.toml".to_owned(),
                settings_reload_label: "重载".to_owned(),
                close_label: "关闭".to_owned(),
                cache_label: "缓存".to_owned(),
                cache_low_hint: "命中偏低".to_owned(),
                no_agent_configured: "未配置助手".to_owned(),
                pats_label: "次轻抚".to_owned(),
                feeds_label: "次投喂".to_owned(),
                approval_hint: "按 1–9 或点击确认".to_owned(),
            },
            UiLocale::Ja => Self {
                composer_placeholder: "このウィンドウについて質問".to_owned(),
                composer_steer_placeholder: "実行中でも指示を追加…".to_owned(),
                send_label: "送信".to_owned(),
                steer_label: "追加".to_owned(),
                vision_auto_label: "自動".to_owned(),
                vision_hd_label: "高精細".to_owned(),
                vision_off_label: "オフ".to_owned(),
                status_thinking: "処理中".to_owned(),
                status_waiting_approval: "確認待ち".to_owned(),
                status_cancelled: "指示を更新".to_owned(),
                menu_feed: "おやつをあげる".to_owned(),
                menu_return_notch: "ノッチに戻る".to_owned(),
                menu_reset_session: "セッションをリセット".to_owned(),
                menu_open_settings: "設定を開く…".to_owned(),
                menu_recall_avatar: "猫を戻す".to_owned(),
                menu_quit: "Haru を終了".to_owned(),
                menu_agents_heading: "エージェント".to_owned(),
                tab_status: "状態".to_owned(),
                tab_settings: "設定".to_owned(),
                settings_vision_label: "キャプチャ".to_owned(),
                settings_pull_distance_label: "引き離し".to_owned(),
                settings_motion_label: "モーション".to_owned(),
                settings_system_label: "システム".to_owned(),
                settings_motion_standard_label: "標準".to_owned(),
                settings_motion_reduced_label: "軽減".to_owned(),
                settings_language_label: "言語".to_owned(),
                settings_edit_config_label: "config.toml を編集".to_owned(),
                settings_reload_label: "再読込".to_owned(),
                close_label: "閉じる".to_owned(),
                cache_label: "キャッシュ".to_owned(),
                cache_low_hint: "一致率低下".to_owned(),
                no_agent_configured: "エージェント未設定".to_owned(),
                pats_label: "回なでた".to_owned(),
                feeds_label: "回おやつ".to_owned(),
                approval_hint: "1–9 キーまたはクリックで選択".to_owned(),
            },
        }
    }
}

/// Reference-counted localized desktop UI copy with pointer-fast equality checks.
#[derive(Debug, Clone, Eq)]
pub struct LocaleCopy(Arc<LocaleCopyFields>);

impl PartialEq for LocaleCopy {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0) || self.0 == other.0
    }
}

impl Deref for LocaleCopy {
    type Target = LocaleCopyFields;

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl LocaleCopy {
    /// Builds default localized copy for `locale`.
    #[must_use]
    pub fn for_locale(locale: UiLocale) -> Self {
        Self(Arc::new(LocaleCopyFields::for_locale(locale)))
    }

    /// Returns a mutable reference to the underlying fields using copy-on-write sharing.
    pub fn fields_mut(&mut self) -> &mut LocaleCopyFields {
        Arc::make_mut(&mut self.0)
    }

    /// Returns `true` when both handles share the same underlying allocation.
    #[must_use]
    pub fn ptr_eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

/// Vision attachment mode controlled by the compact composer chip.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum VisionMode {
    /// Delta-gated fast capture (`1120px`, zero tokens when unchanged).
    #[default]
    Auto,
    /// Forces a fresh high-detail capture (`1920px`).
    Hd,
    /// Disables screenshot attachment.
    Off,
}

impl VisionMode {
    /// Cycles `Auto -> Hd -> Off -> Auto`.
    #[must_use]
    pub const fn next(self) -> Self {
        match self {
            Self::Auto => Self::Hd,
            Self::Hd => Self::Off,
            Self::Off => Self::Auto,
        }
    }

    /// Returns the localized chip label.
    #[must_use]
    pub fn label(self, copy: &LocaleCopy) -> &str {
        match self {
            Self::Auto => &copy.vision_auto_label,
            Self::Hd => &copy.vision_hd_label,
            Self::Off => &copy.vision_off_label,
        }
    }
}

/// One selectable permission option displayed as a numbered pill.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PermissionChoiceVm {
    /// ACP option identifier echoed back on selection.
    pub option_id: Arc<str>,
    /// Concise human-readable decision label.
    pub label: Arc<str>,
    /// Whether this choice grants permission.
    pub is_allow: bool,
}

/// Active permission request displayed inline beneath Haru.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PermissionPromptVm {
    /// Correlation ID for resolving the request.
    pub request_id: u64,
    /// Concise title describing the action awaiting approval.
    pub title: Arc<str>,
    /// Ordered options mapped to `1`..`9`.
    pub choices: Arc<[PermissionChoiceVm]>,
    /// Currently selected option ID during the `300ms` visual confirmation hold.
    pub selected_option_id: Option<Arc<str>>,
}

/// Agent entry rendered inside the right-click status menu.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentOptionVm {
    /// Stable agent profile identifier.
    pub id: Arc<str>,
    /// Human-readable display name.
    pub name: Arc<str>,
    /// Whether this agent is currently selected.
    pub active: bool,
}

/// Prompt KV cache telemetry displayed discreetly inside the status menu.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CacheTelemetryVm {
    /// Rolling post-warmup cache hit rate in `[0.0, 1.0]`.
    pub hit_rate: Option<f64>,
    /// Whether post-warmup hit rate dropped below the 90% target.
    pub below_target: bool,
}

impl CacheTelemetryVm {
    /// Formats the hit rate readout as `XX.X%` or `--.-%` before warmup.
    #[must_use]
    pub fn formatted_percent(self) -> String {
        self.hit_rate.map_or_else(
            || "--.-%".to_owned(),
            |rate| format!("{:.1}%", (rate.clamp(0.0, 1.0)) * 100.0),
        )
    }
}

/// View model for the always-live composer bar.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ComposerVm {
    /// Current draft text.
    pub draft: Arc<str>,
    /// Active IME pre-edit composition string rendered before commit.
    pub ime_preedit: Arc<str>,
    /// Compact label describing the anchored target window (`"Xcode · Face.swift"`).
    pub target_label: Arc<str>,
    /// Active screenshot capture mode.
    pub vision_mode: VisionMode,
    /// Whether an agent turn is currently streaming (input stays enabled for steering).
    pub is_working: bool,
    /// Whether the submit button should be disabled (true when draft is empty or no agent).
    pub submit_disabled: bool,
    /// Optional inline warning when no agent is configured or an error occurred.
    pub inline_notice: Option<Arc<str>>,
}

/// View model for the calm streaming reply and single-line tool activity card.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReplyCardVm {
    /// Streamed assistant text rendered without `text-wrap: balance/pretty`.
    pub text: Arc<str>,
    /// Optional single-line active tool status (`"Reading src/main.rs"`).
    pub tool_line: Option<Arc<str>>,
    /// Whether the turn is actively streaming.
    pub is_streaming: bool,
    /// Whether the turn was recently cancelled by mid-turn steering.
    pub was_cancelled: bool,
}

/// View model for the compact right-click status and agent menu.
#[derive(Debug, Clone, PartialEq)]
pub struct StatusMenuVm {
    /// Localized mood label (`"Calm"`, `"Happy"`, etc.).
    pub mood_label: Arc<str>,
    /// Number of pats recorded today.
    pub pats_today: u32,
    /// Number of feeds recorded today.
    pub feeds_today: u32,
    /// Latest reaction line returned after petting or feeding Haru.
    pub reaction_line: Option<Arc<str>>,
    /// Available agent profiles.
    pub agents: Arc<[AgentOptionVm]>,
    /// Optional discrete KV cache hit rate telemetry.
    pub cache: CacheTelemetryVm,
    /// Whether the return-to-notch action is applicable.
    pub is_perched: bool,
}

/// Identifies a tactile control inside [`crate::ui::SettingsPanel`] for press feedback.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ControlId {
    /// Header `Status` tab button.
    TabStatus,
    /// Header `Settings` tab button.
    TabSettings,
    /// Header close button.
    ClosePopover,
    /// `Edit config.toml` button.
    EditConfig,
    /// `Reload` button.
    ReloadConfig,
    /// `Give treat` row button.
    Feed,
    /// `Recall cat` row button.
    RecallAvatar,
    /// `Reset session` row button.
    ResetSession,
    /// `Quit Haru` row button.
    Quit,
    /// Agent row at index.
    Agent(usize),
    /// Vision option at index (`0..3`).
    Vision(usize),
    /// Pull distance preset at index (`0..3`).
    Detach(usize),
    /// Motion option at index (`0..3`).
    Motion(usize),
    /// Language option at index (`0..4`).
    Locale(usize),
}

/// Identifies a fluid-hover list group inside [`crate::ui::SettingsPanel`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ListGroup {
    /// Selectable ACP agent list.
    Agents,
    /// Quick action rows on the `Status` tab.
    Actions,
}

/// Spring-driven UI animation snapshot consumed by [`crate::ui::SettingsPanel`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PanelAnimVm {
    /// Continuous tab indicator position in `[0.0, 1.0]`.
    pub tab_slide: f32,
    /// Continuous body-pane horizontal and height progress in `[0.0, 1.0]`.
    pub tab_pane_slide: f32,
    /// Opacity of the `Status` tab pane in `[0.0, 1.0]`.
    pub status_tab_alpha: f32,
    /// Opacity of the `Settings` tab pane in `[0.0, 1.0]`.
    pub settings_tab_alpha: f32,
    /// Interpolated height in logical pixels for the sliding tab viewport.
    pub tab_body_height_px: f32,
    /// Continuous vision segment indicator position in `[0.0, 2.0]`.
    pub vision_slide: f32,
    /// Continuous detach-distance indicator position in `[0.0, 2.0]`.
    pub detach_slide: f32,
    /// Continuous motion indicator position in `[0.0, 2.0]`.
    pub motion_slide: f32,
    /// Continuous language indicator position in `[0.0, 3.0]`.
    pub locale_slide: f32,
    /// Control receiving tactile 1px inward surface press feedback.
    pub pressed_control: Option<ControlId>,
    /// Press depth in `[0.0, 1.0]`.
    pub press_amount: f32,
    /// Vertical offset of the shared hover pill in the agent list.
    pub agent_hover_y: f32,
    /// Opacity of the shared hover pill in the agent list.
    pub agent_hover_alpha: f32,
    /// Vertical offset of the shared hover pill in the action list.
    pub action_hover_y: f32,
    /// Opacity of the shared hover pill in the action list.
    pub action_hover_alpha: f32,
}

impl PanelAnimVm {
    /// Returns settled animation values matching `tab` with zero transition artifacts.
    #[must_use]
    pub const fn settled(tab: NotchPopoverTab) -> Self {
        let (slide, status_alpha, settings_alpha) = match tab {
            NotchPopoverTab::Status => (0.0, 1.0, 0.0),
            NotchPopoverTab::Settings => (1.0, 0.0, 1.0),
        };
        Self {
            tab_slide: slide,
            tab_pane_slide: slide,
            status_tab_alpha: status_alpha,
            settings_tab_alpha: settings_alpha,
            tab_body_height_px: 0.0,
            vision_slide: 0.0,
            detach_slide: 1.0,
            motion_slide: 0.0,
            locale_slide: 0.0,
            pressed_control: None,
            press_amount: 0.0,
            agent_hover_y: 0.0,
            agent_hover_alpha: 0.0,
            action_hover_y: 0.0,
            action_hover_alpha: 0.0,
        }
    }
}

impl Default for PanelAnimVm {
    fn default() -> Self {
        Self::settled(NotchPopoverTab::Status)
    }
}

/// View model for the Notch Host Status/Settings popover.
#[derive(Debug, Clone, PartialEq)]
pub struct SettingsVm {
    /// Selected popover tab.
    pub tab: NotchPopoverTab,
    /// Active screenshot mode.
    pub vision_mode: VisionMode,
    /// Pull distance threshold in logical points (`72`, `96`, or `128`).
    pub detach_distance_pt: f64,
    /// Active motion preference.
    pub motion_pref: MotionPrefVm,
    /// Active language preference.
    pub locale_pref: LocalePrefVm,
    /// Command preview line for the currently selected agent profile.
    pub active_agent_command: Option<Arc<str>>,
    /// Optional status or error notice displayed inside the Settings tab.
    pub notice: Option<Arc<str>>,
    /// Whether the split-off Avatar Cat is currently visible on screen.
    pub avatar_visible: bool,
    /// Whether the Avatar Cat is perched on a window.
    pub avatar_perched: bool,
    /// Spring-driven slider, hover, and press animation values.
    pub anim: PanelAnimVm,
}

impl Default for SettingsVm {
    fn default() -> Self {
        Self {
            tab: NotchPopoverTab::Status,
            vision_mode: VisionMode::Auto,
            detach_distance_pt: 96.0,
            motion_pref: MotionPrefVm::System,
            locale_pref: LocalePrefVm::System,
            active_agent_command: None,
            notice: None,
            avatar_visible: false,
            avatar_perched: false,
            anim: PanelAnimVm::default(),
        }
    }
}

/// Top-level immutable view model driving [`crate::ui::HaruApp`].
#[expect(
    clippy::struct_excessive_bools,
    reason = "independent top-level UI visibility and rendering toggles"
)]
#[derive(Debug, Clone, PartialEq)]
pub struct HaruViewModel {
    /// Which overlay window this view model renders.
    pub role: WindowRole,
    /// Active light or dark theme.
    pub theme: ThemeMode,
    /// Active locale copy.
    pub copy: LocaleCopy,
    /// Whether reduced motion is active.
    pub reduced_motion: bool,
    /// Companion spatial stage mode for the Avatar Cat window.
    pub stage_mode: StageMode,
    /// Active perched UI sub-state.
    pub perch_ui: PerchUiState,
    /// Whether the cat shader draws happy squinting eyes.
    pub happy_eyes: bool,
    /// Normalized gaze direction in `[-1.0, 1.0]`.
    pub gaze_x: f32,
    /// Normalized gaze vertical direction in `[-1.0, 1.0]`.
    pub gaze_y: f32,
    /// Velocity-coupled ear tilt angle in radians.
    pub ear_tilt_rad: f32,
    /// Ferrofluid notch stretch ratio in `[0.0, 1.0]`.
    pub stretch_ratio: f32,
    /// Horizontal cat-to-bar morph ratio in `[0.0, 1.0]`.
    pub bar_morph: f32,
    /// Stage-local horizontal center of the animated cat or morphed rim track.
    pub cat_center_x: f32,
    /// Stage-local horizontal center of the morphed single-line rim bar.
    pub bar_center_x: f32,
    /// Stage-local vertical center of the morphed single-line rim bar.
    pub bar_center_y: f32,
    /// Stage-local vertical coordinate of the anchored window's top edge.
    pub rim_y: f32,
    /// Optional stage-local vertical coordinate for below/above-rim popovers.
    pub popover_top_px: Option<f32>,
    /// Whether the perched hood sits above the window rim (`true` for floating windows).
    pub above_rim: bool,
    /// Whether an agent turn is actively running.
    pub turn_in_flight: bool,
    /// Stage logical width passed to `<canvas>` so Blitz lays out non-zero bounds.
    pub stage_width: u32,
    /// Stage logical height passed to `<canvas>` so Blitz lays out non-zero bounds.
    pub stage_height: u32,
    /// Active composer state.
    pub composer: ComposerVm,
    /// Optional streaming reply card.
    pub reply: Option<ReplyCardVm>,
    /// Optional active permission prompt.
    pub permission: Option<PermissionPromptVm>,
    /// Right-click status menu state.
    pub status_menu: StatusMenuVm,
    /// Whether the Avatar right-click menu popover is open.
    pub menu_open: bool,
    /// Status menu reveal progress in `[0.0, 1.0]`.
    pub menu_reveal: f32,
    /// Whether the composer bar is open.
    pub composer_open: bool,
    /// Whether the Notch Host Status/Settings popover is open.
    pub notch_popover_open: bool,
    /// Notch Host popover reveal progress in `[0.0, 1.0]`.
    pub notch_popover_reveal: f32,
    /// Settings popover view model.
    pub settings: SettingsVm,
}

impl Default for HaruViewModel {
    fn default() -> Self {
        Self {
            role: WindowRole::NotchHost,
            theme: ThemeMode::Light,
            copy: LocaleCopy::for_locale(UiLocale::En),
            reduced_motion: false,
            stage_mode: StageMode::Hidden,
            perch_ui: PerchUiState::Idle,
            happy_eyes: false,
            gaze_x: 0.0,
            gaze_y: 0.0,
            ear_tilt_rad: 0.0,
            stretch_ratio: 0.0,
            bar_morph: 0.0,
            cat_center_x: 220.0,
            bar_center_x: 220.0,
            bar_center_y: 31.0,
            rim_y: 48.0,
            popover_top_px: None,
            above_rim: true,
            turn_in_flight: false,
            stage_width: 360,
            stage_height: 240,
            composer: ComposerVm {
                draft: empty_shared_str(),
                ime_preedit: empty_shared_str(),
                target_label: empty_shared_str(),
                vision_mode: VisionMode::Auto,
                is_working: false,
                submit_disabled: true,
                inline_notice: None,
            },
            reply: None,
            permission: None,
            status_menu: StatusMenuVm {
                mood_label: Arc::from("Calm"),
                pats_today: 0,
                feeds_today: 0,
                reaction_line: None,
                agents: Arc::from([]),
                cache: CacheTelemetryVm {
                    hit_rate: None,
                    below_target: false,
                },
                is_perched: false,
            },
            menu_open: false,
            menu_reveal: 0.0,
            composer_open: false,
            notch_popover_open: false,
            notch_popover_reveal: 0.0,
            settings: SettingsVm::default(),
        }
    }
}
