//! Root Dioxus component rendering Tailwind CSS v4 overlays above the Vello cat scene.

#![expect(
    clippy::empty_enums,
    clippy::same_name_method,
    reason = "dioxus::Props derive macro generates module-level helper enums and builder methods"
)]

use dioxus::prelude::*;

use crate::physics::{PerchUiState, StageMode};
use crate::ui::composer::ComposerBar;
use crate::ui::permission_pills::PermissionPills;
use crate::ui::reply_card::ReplyCard;
use crate::ui::settings_panel::SettingsPanel;
use crate::ui::status_menu::StatusMenu;
use crate::ui::view_model::{
    ControlId, HaruViewModel, ListGroup, LocalePrefVm, MotionPrefVm, NotchPopoverTab, VisionMode,
    WindowRole,
};

/// Compiled Tailwind CSS v4 bundle embedded into the binary for zero-fetch startup.
pub(crate) const TAILWIND_CSS: &str = include_str!("../../assets/tailwind.css");

/// Props for [`HaruApp`].
#[expect(
    missing_debug_implementations,
    reason = "EventHandler callbacks do not implement Debug"
)]
#[derive(Props, Clone)]
pub struct HaruAppProps {
    /// Immutable view model for the current frame.
    pub vm: HaruViewModel,
    /// Called when the user cycles the vision mode badge.
    #[props(default)]
    pub on_cycle_vision: Option<EventHandler<()>>,
    /// Called when the user dismisses the reply bubble.
    #[props(default)]
    pub on_dismiss_reply: Option<EventHandler<()>>,
    /// Called with `(request_id, option_id)` when the user selects a numbered permission pill.
    #[props(default)]
    pub on_select_permission: Option<EventHandler<(u64, String)>>,
    /// Called when the user selects an agent from the status menu.
    #[props(default)]
    pub on_select_agent: Option<EventHandler<String>>,
    /// Called when the user feeds Haru a treat.
    #[props(default)]
    pub on_feed: Option<EventHandler<()>>,
    /// Called when the user returns Haru to the notch.
    #[props(default)]
    pub on_return_notch: Option<EventHandler<()>>,
    /// Called when the user resets the workspace session.
    #[props(default)]
    pub on_reset_session: Option<EventHandler<()>>,
    /// Called when the user opens the Settings tab on the Notch Host.
    #[props(default)]
    pub on_open_settings: Option<EventHandler<()>>,
    /// Called when the user switches tabs inside the Notch Host popover.
    #[props(default)]
    pub on_select_popover_tab: Option<EventHandler<NotchPopoverTab>>,
    /// Called when the user closes the Notch Host popover.
    #[props(default)]
    pub on_close_popover: Option<EventHandler<()>>,
    /// Called when the user recalls the split-off Avatar Cat into the notch.
    #[props(default)]
    pub on_recall_avatar: Option<EventHandler<()>>,
    /// Called when the user selects a vision mode in Settings.
    #[props(default)]
    pub on_set_vision: Option<EventHandler<VisionMode>>,
    /// Called when the user selects a pull distance preset in Settings.
    #[props(default)]
    pub on_set_detach_distance: Option<EventHandler<f64>>,
    /// Called when the user changes motion preference in Settings.
    #[props(default)]
    pub on_set_motion_pref: Option<EventHandler<MotionPrefVm>>,
    /// Called when the user changes language preference in Settings.
    #[props(default)]
    pub on_set_locale_pref: Option<EventHandler<LocalePrefVm>>,
    /// Called when the user opens `config.toml` from Settings.
    #[props(default)]
    pub on_open_config: Option<EventHandler<()>>,
    /// Called when the user reloads `config.toml` from Settings.
    #[props(default)]
    pub on_reload_config: Option<EventHandler<()>>,
    /// Called when pointer down/up updates tactile press feedback in Settings.
    #[props(default)]
    pub on_press_control: Option<EventHandler<Option<ControlId>>>,
    /// Called when the pointer moves over fluid-hover list rows in Settings.
    #[props(default)]
    pub on_hover_row: Option<EventHandler<(ListGroup, Option<usize>)>>,
    /// Called when the user quits Haru.
    #[props(default)]
    pub on_quit: Option<EventHandler<()>>,
}

impl PartialEq for HaruAppProps {
    fn eq(&self, other: &Self) -> bool {
        self.vm == other.vm
    }
}

/// Mounts the embedded Tailwind CSS bundle once per window document so root rerenders skip copying it.
#[component]
fn TailwindStylesheet() -> Element {
    rsx! {
        style { {TAILWIND_CSS} }
    }
}

/// Root spatial companion UI rendered inside Haru's transparent overlay stage.
#[component]
pub fn HaruApp(props: HaruAppProps) -> Element {
    let root_class = props.vm.theme.root_class();

    if props.vm.role == WindowRole::NotchHost {
        let show_popover = props.vm.notch_popover_open || props.vm.notch_popover_reveal > 0.01;
        let base_top = props.vm.popover_top_px.unwrap_or(55.0);
        let popover_top = popover_top_style(
            props.vm.notch_popover_reveal,
            props.vm.reduced_motion,
            base_top,
        );
        let popover_fade = fade_only_style(props.vm.notch_popover_reveal);
        return rsx! {
            TailwindStylesheet {}
            div { class: root_class,
                if show_popover {
                    div {
                        class: "absolute inset-x-0 z-10 flex flex-col items-center px-3",
                        style: popover_top,
                        div {
                            class: "p-px rounded-[17px]",
                            style: popover_fade,
                            SettingsPanel {
                                status: props.vm.status_menu.clone(),
                                settings: props.vm.settings.clone(),
                                copy: props.vm.copy.clone(),
                                reduced_motion: props.vm.reduced_motion,
                                on_select_tab: props.on_select_popover_tab,
                                on_close: props.on_close_popover,
                                on_select_agent: props.on_select_agent,
                                on_set_vision: props.on_set_vision,
                                on_set_detach_distance: props.on_set_detach_distance,
                                on_set_motion_pref: props.on_set_motion_pref,
                                on_set_locale_pref: props.on_set_locale_pref,
                                on_open_config: props.on_open_config,
                                on_reload_config: props.on_reload_config,
                                on_feed: props.on_feed,
                                on_recall_avatar: props.on_recall_avatar,
                                on_reset_session: props.on_reset_session,
                                on_quit: props.on_quit,
                                on_press_control: props.on_press_control,
                                on_hover_row: props.on_hover_row,
                            }
                        }
                    }
                }
            }
        };
    }

    let is_perched = props.vm.stage_mode == StageMode::WindowPerch;
    let show_bar_input = is_perched
        && ((props.vm.composer_open && props.vm.bar_morph > 0.55)
            || (props.vm.bar_morph > 0.62
                && matches!(
                    props.vm.perch_ui,
                    PerchUiState::Idle | PerchUiState::Working | PerchUiState::ReplyVisible
                )));
    let show_menu = is_perched
        && (props.vm.menu_open
            || props.vm.perch_ui == PerchUiState::MenuOpen
            || props.vm.menu_reveal > 0.01);
    let show_reply = is_perched
        && !show_menu
        && props.vm.reply.as_ref().is_some_and(|reply| {
            !reply.text.is_empty() || reply.tool_line.as_deref().is_some_and(|s| !s.is_empty())
        })
        && matches!(
            props.vm.perch_ui,
            PerchUiState::ReplyVisible | PerchUiState::Working | PerchUiState::ComposerOpen
        );
    let show_permission = is_perched
        && !show_menu
        && props.vm.permission.is_some()
        && props.vm.perch_ui == PerchUiState::PermissionPrompt;
    let menu_style = relative_reveal_style(props.vm.menu_reveal, props.vm.reduced_motion);

    // Position the single-line input squarely inside the animated Vello track (`cat_center_x`)
    // so clipping stays aligned with `cat_hit_rect()` when anchored near window edges.
    let bar_top_px = props.vm.bar_center_y - 12.0;
    let bar_wrapper_style = if props.vm.bar_morph >= 0.995 {
        let bar_left_px = props.vm.cat_center_x - 150.0;
        format!("width: 300px; left: {bar_left_px:.1}px; top: {bar_top_px:.1}px;")
    } else {
        let track_w = 2.0 * 139.2_f32.mul_add(props.vm.bar_morph.clamp(0.0, 1.0), 10.8);
        let bar_left_px = 0.5_f32.mul_add(-track_w, props.vm.cat_center_x);
        let opacity = ((props.vm.bar_morph - 0.58) / 0.38).clamp(0.0, 1.0);
        format!(
            "width: {track_w:.1}px; left: {bar_left_px:.1}px; top: {bar_top_px:.1}px; overflow: hidden; display: flex; justify-content: center; opacity: {opacity:.3};"
        )
    };
    let bar_wrapper_class = if props.vm.composer_open {
        "absolute z-10"
    } else {
        "absolute z-10 pointer-events-none"
    };

    // Below-rim popovers stay centered beneath the perched cat/bar and flip above near display bottom.
    let below_left_px = props.vm.bar_center_x - 172.0;
    let below_top_px = props.vm.popover_top_px.unwrap_or({
        if props.vm.above_rim {
            props.vm.rim_y + 8.0
        } else {
            props.vm.rim_y + 40.0
        }
    });

    rsx! {
        TailwindStylesheet {}
        div { class: root_class,
            if show_bar_input {
                div {
                    class: bar_wrapper_class,
                    style: bar_wrapper_style,
                    ComposerBar {
                        vm: props.vm.composer.clone(),
                        copy: props.vm.copy.clone(),
                        focused: props.vm.composer_open,
                        on_cycle_vision: props.on_cycle_vision,
                    }
                }
            }
            if show_permission || show_reply || show_menu {
                div {
                    class: "absolute z-10 flex flex-col items-center px-3",
                    style: "left: {below_left_px}px; width: 344px; top: {below_top_px}px;",
                    if show_permission
                        && let Some(prompt) = props.vm.permission.clone()
                    {
                        PermissionPills {
                            prompt,
                            copy: props.vm.copy.clone(),
                            on_select: props.on_select_permission,
                        }
                    } else if show_reply
                        && let Some(reply) = props.vm.reply.clone()
                    {
                        ReplyCard {
                            reply,
                            copy: props.vm.copy.clone(),
                            on_dismiss: props.on_dismiss_reply,
                        }
                    } else if show_menu {
                        div {
                            class: "p-px rounded-[17px]",
                            style: menu_style,
                            StatusMenu {
                                vm: props.vm.status_menu.clone(),
                                vision_mode: props.vm.composer.vision_mode,
                                copy: props.vm.copy.clone(),
                                on_select_agent: props.on_select_agent,
                                on_cycle_vision: props.on_cycle_vision,
                                on_feed: props.on_feed,
                                on_return_notch: props.on_return_notch,
                                on_reset_session: props.on_reset_session,
                                on_open_settings: props.on_open_settings,
                                on_quit: props.on_quit,
                            }
                        }
                    }
                }
            }
        }
    }
}

fn popover_top_style(reveal: f32, reduced_motion: bool, base_top_px: f32) -> String {
    let clamped = reveal.clamp(0.0, 1.0);
    if clamped >= 0.995 || reduced_motion {
        return format!("top: {base_top_px:.1}px;");
    }
    let raw_top = (1.0 - clamped).mul_add(-4.0, base_top_px);
    let snapped_top = (raw_top * 2.0).round() * 0.5;
    format!("top: {snapped_top:.1}px;")
}

fn fade_only_style(reveal: f32) -> String {
    let clamped = reveal.clamp(0.0, 1.0);
    if clamped >= 0.995 {
        String::new()
    } else {
        format!("opacity: {clamped:.3};")
    }
}

fn relative_reveal_style(reveal: f32, reduced_motion: bool) -> String {
    let clamped = reveal.clamp(0.0, 1.0);
    if clamped >= 0.995 {
        return String::new();
    }
    if reduced_motion {
        return format!("opacity: {clamped:.3};");
    }
    let ty = ((1.0 - clamped) * -4.0 * 2.0).round() * 0.5;
    format!("position: relative; top: {ty:.1}px; opacity: {clamped:.3};")
}
