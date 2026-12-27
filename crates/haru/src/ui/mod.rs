//! UI components and view models for Haru's translucent native chrome.

mod app;
mod composer;
mod fonts;
mod permission_pills;
mod reply_card;
mod settings_panel;
mod status_menu;
mod view_model;

pub use app::{HaruApp, HaruAppProps};
pub(crate) use composer::visible_composer_window;
pub use composer::{ComposerBar, ComposerBarProps};
pub use permission_pills::{PermissionPills, PermissionPillsProps};
pub use reply_card::{ReplyCard, ReplyCardProps};
pub use settings_panel::{SettingsPanel, SettingsPanelProps, list_row_offset_y};
pub use status_menu::{StatusMenu, StatusMenuProps};
pub(crate) use view_model::empty_shared_str;
pub use view_model::{
    AgentOptionVm, CacheTelemetryVm, ComposerVm, ControlId, HaruViewModel, ListGroup, LocaleCopy,
    LocaleCopyFields, LocalePrefVm, MotionPrefVm, NotchPopoverTab, PanelAnimVm, PermissionChoiceVm,
    PermissionPromptVm, ReplyCardVm, SettingsVm, StatusMenuVm, ThemeMode, UiLocale, VisionMode,
    WindowRole,
};

pub use self::fonts::build_system_font_context;
