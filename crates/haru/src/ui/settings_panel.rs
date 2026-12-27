//! Pure-black Tailwind CSS v4 Status and Settings popover anchored under the Notch Host.

#![expect(
    clippy::empty_enums,
    clippy::same_name_method,
    reason = "dioxus::Props derive macro generates module-level helper enums and builder methods"
)]

use std::sync::Arc;

use dioxus::prelude::*;

use crate::ui::view_model::{
    AgentOptionVm, ControlId, ListGroup, LocaleCopy, LocalePrefVm, MotionPrefVm, NotchPopoverTab,
    SettingsVm, StatusMenuVm, VisionMode,
};

const DETACH_PRESETS: [(f64, &str); 3] = [(72.0, "72pt"), (96.0, "96pt"), (128.0, "128pt")];
const TAB_CELL_WIDTH_PX: f32 = 58.0;
const TAB_CARD_PAD_X_PX: f32 = 12.0;
const TAB_SLIDE_OFFSET_PX: f32 = 20.0;
const TAB_SETTLE_EPS: f32 = 0.001;
const TAB_VISIBLE_ALPHA_MIN: f32 = 0.004;
const TAB_INTERACTIVE_ALPHA_MIN: f32 = 0.55;
const TAB_INACTIVE_GUARD_ALPHA_MAX: f32 = 0.25;
const SEG3_CELL_WIDTH_PX: f32 = 48.0;
const SEG4_CELL_WIDTH_PX: f32 = 44.0;
const LIST_ROW_STRIDE_PX: f32 = 30.0;

/// Props for [`SettingsPanel`].
#[expect(
    missing_debug_implementations,
    reason = "EventHandler callbacks do not implement Debug"
)]
#[derive(Props, Clone, PartialEq)]
pub struct SettingsPanelProps {
    /// Status summary shown in the `Status` tab and header cache readout.
    pub status: StatusMenuVm,
    /// Settings state, active tab, and spring-driven motion values.
    pub settings: SettingsVm,
    /// Localized labels.
    pub copy: LocaleCopy,
    /// Whether reduced motion suppresses non-opacity movement.
    #[props(default)]
    pub reduced_motion: bool,
    /// Called when the user switches between `Status` and `Settings`.
    #[props(default)]
    pub on_select_tab: Option<EventHandler<NotchPopoverTab>>,
    /// Called when the user dismisses the popover.
    #[props(default)]
    pub on_close: Option<EventHandler<()>>,
    /// Called when the user selects an ACP agent by ID.
    #[props(default)]
    pub on_select_agent: Option<EventHandler<String>>,
    /// Called when the user changes the screenshot capture mode.
    #[props(default)]
    pub on_set_vision: Option<EventHandler<VisionMode>>,
    /// Called when the user changes the pull-out detach distance.
    #[props(default)]
    pub on_set_detach_distance: Option<EventHandler<f64>>,
    /// Called when the user changes motion preference.
    #[props(default)]
    pub on_set_motion_pref: Option<EventHandler<MotionPrefVm>>,
    /// Called when the user changes interface language preference.
    #[props(default)]
    pub on_set_locale_pref: Option<EventHandler<LocalePrefVm>>,
    /// Called when the user asks to edit `config.toml`.
    #[props(default)]
    pub on_open_config: Option<EventHandler<()>>,
    /// Called when the user reloads `config.toml`.
    #[props(default)]
    pub on_reload_config: Option<EventHandler<()>>,
    /// Called when the user feeds Haru a treat.
    #[props(default)]
    pub on_feed: Option<EventHandler<()>>,
    /// Called when the user recalls the split-off Avatar Cat back into the notch.
    #[props(default)]
    pub on_recall_avatar: Option<EventHandler<()>>,
    /// Called when the user resets the current workspace session.
    #[props(default)]
    pub on_reset_session: Option<EventHandler<()>>,
    /// Called when the user quits Haru.
    #[props(default)]
    pub on_quit: Option<EventHandler<()>>,
    /// Called when pointer down/up updates tactile press feedback on a control.
    #[props(default)]
    pub on_press_control: Option<EventHandler<Option<ControlId>>>,
    /// Called when the cursor moves across fluid-hover list rows.
    #[props(default)]
    pub on_hover_row: Option<EventHandler<(ListGroup, Option<usize>)>>,
}

/// Renders the pure-black `w-[316px]` popover with sliding indicators and fluid list hover.
#[component]
pub fn SettingsPanel(props: SettingsPanelProps) -> Element {
    let anim = props.settings.anim;
    let cache_pct = props.status.cache.formatted_percent();
    let cache_class = if props.status.cache.below_target {
        "inline-flex items-center gap-1 px-1.5 py-0.5 rounded-full bg-amber-500/20 text-amber-300 text-[11px] font-medium tabular-nums whitespace-nowrap shrink-0"
    } else {
        "inline-flex items-center gap-1 px-1.5 py-0.5 rounded-full bg-white/[0.10] text-zinc-300 text-[11px] font-medium tabular-nums whitespace-nowrap shrink-0"
    };

    let tab_status_active = props.settings.tab == NotchPopoverTab::Status;
    let tab_inset = tab_press_inset(anim.pressed_control, anim.press_amount);
    let tab_style = pill_layout_style(anim.tab_slide, TAB_CELL_WIDTH_PX, tab_inset);

    let on_select_tab = props.on_select_tab;
    let on_close = props.on_close;
    let on_press_control = props.on_press_control;
    let on_hover_row = props.on_hover_row;
    let has_active_hover = anim.agent_hover_alpha > 0.005 || anim.action_hover_alpha > 0.005;

    let close_surface_style = button_surface_style(
        anim.pressed_control == Some(ControlId::ClosePopover),
        anim.press_amount,
        false,
    );

    let target_slide = if tab_status_active { 0.0 } else { 1.0 };
    let status_alpha = anim.status_tab_alpha.clamp(0.0, 1.0);
    let settings_alpha = anim.settings_tab_alpha.clamp(0.0, 1.0);
    let (active_alpha, inactive_alpha) = if tab_status_active {
        (status_alpha, settings_alpha)
    } else {
        (settings_alpha, status_alpha)
    };
    let is_tab_settled = (anim.tab_pane_slide - target_slide).abs() <= TAB_SETTLE_EPS
        && active_alpha >= 1.0 - TAB_SETTLE_EPS
        && inactive_alpha <= TAB_SETTLE_EPS;
    let body_interactive = is_tab_settled
        || (active_alpha >= TAB_INTERACTIVE_ALPHA_MIN
            && inactive_alpha <= TAB_INACTIVE_GUARD_ALPHA_MAX);
    let show_status_pane = if is_tab_settled {
        tab_status_active
    } else {
        status_alpha > TAB_VISIBLE_ALPHA_MIN
    };
    let show_settings_pane = if is_tab_settled {
        !tab_status_active
    } else {
        settings_alpha > TAB_VISIBLE_ALPHA_MIN
    };
    let (body_class, body_style) = if is_tab_settled {
        ("relative", String::new())
    } else {
        let viewport_height = anim.tab_body_height_px.max(1.0);
        // Bleed across the 12px horizontal card padding so ±20px glides never slice left glyphs.
        (
            "relative overflow-hidden",
            format!("margin-left: -12px; margin-right: -12px; height: {viewport_height:.2}px;"),
        )
    };
    let slide = anim.tab_pane_slide.clamp(0.0, 1.0);
    let offset = if props.reduced_motion {
        0.0
    } else {
        TAB_SLIDE_OFFSET_PX
    };
    let (status_class, status_style) = if is_tab_settled {
        ("w-[290px]", String::new())
    } else {
        let status_x = slide.mul_add(-offset, TAB_CARD_PAD_X_PX);
        let cls = if tab_status_active && body_interactive {
            "absolute top-0 w-[290px]"
        } else {
            "absolute top-0 w-[290px] pointer-events-none"
        };
        (
            cls,
            format!("left: {status_x:.2}px; opacity: {status_alpha:.3};"),
        )
    };
    let (settings_class, settings_style) = if is_tab_settled {
        ("w-[290px]", String::new())
    } else {
        let settings_x = (1.0 - slide).mul_add(offset, TAB_CARD_PAD_X_PX);
        let cls = if !tab_status_active && body_interactive {
            "absolute top-0 w-[290px]"
        } else {
            "absolute top-0 w-[290px] pointer-events-none"
        };
        (
            cls,
            format!("left: {settings_x:.2}px; opacity: {settings_alpha:.3};"),
        )
    };

    // Keep keyed pane wrappers inside one stable container so AgentList scroll state survives transitions.
    let status_key = "tab-status";
    let settings_key = "tab-settings";
    let body = rsx! {
        div {
            class: body_class,
            style: body_style,
            if show_status_pane {
                div {
                    key: "{status_key}",
                    class: status_class,
                    style: status_style,
                    {render_status_tab(&props)}
                }
            }
            if show_settings_pane {
                div {
                    key: "{settings_key}",
                    class: settings_class,
                    style: settings_style,
                    {render_settings_tab(&props)}
                }
            }
        }
    };

    rsx! {
        div {
            class: "w-[316px] max-w-full rounded-2xl bg-black border border-white/14 p-3 flex flex-col gap-2.5 text-zinc-100",
            onmousemove: move |_| {
                if has_active_hover {
                    emit_hover(on_hover_row, ListGroup::Actions, None);
                }
            },
            // Header row: sliding segmented tabs + cache readout + close button.
            div {
                class: "flex items-center justify-between gap-2",
                div {
                    class: "relative inline-grid grid-cols-2 w-[120px] h-7 p-0.5 rounded-[10px] bg-white/[0.07] border border-white/[0.06] shrink-0",
                    div {
                        class: "absolute rounded-[8px] bg-white/[0.16] border border-white/[0.12] pointer-events-none",
                        style: tab_style,
                    }
                    button {
                        class: segment_label_class(tab_status_active, SegmentWidth::Tab),
                        r#type: "button",
                        onmousedown: move |_| emit_press(on_press_control, Some(ControlId::TabStatus)),
                        onmouseup: move |_| emit_press(on_press_control, None),
                        onclick: move |_| {
                            if let Some(handler) = on_select_tab {
                                handler.call(NotchPopoverTab::Status);
                            }
                        },
                        "{props.copy.tab_status}"
                    }
                    button {
                        class: segment_label_class(!tab_status_active, SegmentWidth::Tab),
                        r#type: "button",
                        onmousedown: move |_| emit_press(on_press_control, Some(ControlId::TabSettings)),
                        onmouseup: move |_| emit_press(on_press_control, None),
                        onclick: move |_| {
                            if let Some(handler) = on_select_tab {
                                handler.call(NotchPopoverTab::Settings);
                            }
                        },
                        "{props.copy.tab_settings}"
                    }
                }
                div {
                    class: "flex items-center gap-1.5 shrink-0",
                    span {
                        class: cache_class,
                        span { "{props.copy.cache_label}" }
                        span { {cache_pct} }
                    }
                    button {
                        class: "relative w-6 h-6 inline-flex items-center justify-center rounded-md bg-transparent text-zinc-400 hover:text-zinc-100 border-0 text-[13px] leading-none cursor-pointer",
                        r#type: "button",
                        aria_label: "{props.copy.close_label}",
                        onmousedown: move |_| emit_press(on_press_control, Some(ControlId::ClosePopover)),
                        onmouseup: move |_| emit_press(on_press_control, None),
                        onclick: move |_| {
                            if let Some(handler) = on_close {
                                handler.call(());
                            }
                        },
                        div {
                            class: "absolute rounded-md pointer-events-none",
                            style: close_surface_style,
                        }
                        span { class: "relative z-10", "×" }
                    }
                }
            }

            div { class: "h-px w-full bg-white/10" }

            {body}
        }
    }
}

#[derive(Props, Clone, PartialEq)]
struct AgentListProps {
    agents: Arc<[AgentOptionVm]>,
    list_class: &'static str,
    copy: LocaleCopy,
    agent_hover_y: f32,
    agent_hover_alpha: f32,
    pressed_agent: Option<usize>,
    pressed_agent_amount: f32,
    #[props(default)]
    on_select_agent: Option<EventHandler<String>>,
    #[props(default)]
    on_press_control: Option<EventHandler<Option<ControlId>>>,
    #[props(default)]
    on_hover_row: Option<EventHandler<(ListGroup, Option<usize>)>>,
}

#[component]
fn AgentList(props: AgentListProps) -> Element {
    let agent_highlight_style =
        highlight_surface_style(props.agent_hover_y, props.agent_hover_alpha);

    if props.agents.is_empty() {
        return rsx! {
            div {
                class: "text-[12px] text-zinc-400 px-1.5 py-1",
                "{props.copy.no_agent_configured}"
            }
        };
    }

    let on_hover_row = props.on_hover_row;
    rsx! {
        div {
            class: props.list_class,
            onmousemove: move |ev| ev.stop_propagation(),
            div {
                class: "absolute inset-x-0 h-7 rounded-[9px] pointer-events-none",
                style: agent_highlight_style,
            }
            for (idx, agent) in props.agents.iter().enumerate() {
                {
                    render_agent_row(
                        idx,
                        Arc::clone(&agent.id),
                        agent.name.as_ref(),
                        agent.active,
                        props.pressed_agent == Some(idx),
                        props.pressed_agent_amount,
                        props.on_select_agent,
                        props.on_press_control,
                        on_hover_row,
                    )
                }
            }
        }
    }
}

fn render_agent_list(props: &SettingsPanelProps, list_class: &'static str) -> Element {
    let anim = props.settings.anim;
    let pressed_agent = match anim.pressed_control {
        Some(ControlId::Agent(idx)) => Some(idx),
        _ => None,
    };
    let pressed_agent_amount = if pressed_agent.is_some() {
        anim.press_amount
    } else {
        0.0
    };
    rsx! {
        AgentList {
            agents: Arc::clone(&props.status.agents),
            list_class,
            copy: props.copy.clone(),
            agent_hover_y: anim.agent_hover_y,
            agent_hover_alpha: anim.agent_hover_alpha,
            pressed_agent,
            pressed_agent_amount,
            on_select_agent: props.on_select_agent,
            on_press_control: props.on_press_control,
            on_hover_row: props.on_hover_row,
        }
    }
}

#[expect(
    clippy::too_many_arguments,
    reason = "row rendering takes flat value fields and copyable handlers to keep rsx! closures simple"
)]
#[expect(
    unused_qualifications,
    reason = "dioxus rsx! event attributes expand with qualified paths"
)]
fn render_agent_row(
    idx: usize,
    agent_id: Arc<str>,
    name: &str,
    active: bool,
    is_pressed: bool,
    press_amount: f32,
    on_select_agent: Option<EventHandler<String>>,
    on_press_control: Option<EventHandler<Option<ControlId>>>,
    on_hover_row: Option<EventHandler<(ListGroup, Option<usize>)>>,
) -> Element {
    let row_class = agent_row_class(active);
    rsx! {
        button {
            key: "{agent_id}",
            class: row_class,
            style: row_press_style(is_pressed, press_amount, active),
            r#type: "button",
            onmousemove: move |ev| {
                ev.stop_propagation();
                emit_hover(on_hover_row, ListGroup::Agents, Some(idx));
            },
            onmousedown: move |_| emit_press(on_press_control, Some(ControlId::Agent(idx))),
            onmouseup: move |_| emit_press(on_press_control, None),
            onclick: move |_| {
                if let Some(handler) = on_select_agent {
                    handler.call(agent_id.as_ref().to_owned());
                }
            },
            span { class: "flex-1 min-w-0 text-left truncate", {name} }
            if active {
                span { class: "w-1.5 h-1.5 ml-2 rounded-full bg-zinc-100 shrink-0" }
            }
        }
    }
}

#[expect(
    clippy::too_many_arguments,
    reason = "row rendering takes flat value fields and copyable handlers to avoid EventHandler slab allocations"
)]
#[expect(
    unused_qualifications,
    reason = "dioxus rsx! event attributes expand with qualified paths"
)]
fn render_action_row(
    row_key: &'static str,
    class: &'static str,
    control: ControlId,
    hover_idx: usize,
    label: &str,
    pressed_control: Option<ControlId>,
    press_amount: f32,
    on_press_control: Option<EventHandler<Option<ControlId>>>,
    on_hover_row: Option<EventHandler<(ListGroup, Option<usize>)>>,
    on_click: impl Fn() + 'static,
) -> Element {
    rsx! {
        button {
            key: "{row_key}",
            class,
            style: row_press_style(pressed_control == Some(control), press_amount, false),
            r#type: "button",
            onmousemove: move |ev| {
                ev.stop_propagation();
                emit_hover(on_hover_row, ListGroup::Actions, Some(hover_idx));
            },
            onmousedown: move |_| emit_press(on_press_control, Some(control)),
            onmouseup: move |_| emit_press(on_press_control, None),
            onclick: move |_| on_click(),
            span { {label} }
        }
    }
}

fn render_status_tab(props: &SettingsPanelProps) -> Element {
    rsx! {
        div {
            class: "flex flex-col gap-1.5",
            div {
                class: "flex flex-col",
                div {
                    class: "flex items-center justify-between gap-2 px-1.5 py-0.5",
                    span {
                        class: "text-[12px] font-medium leading-tight truncate text-zinc-100",
                        "{props.status.mood_label}"
                    }
                    span {
                        class: "text-[11px] leading-tight text-zinc-400 tabular-nums whitespace-nowrap shrink-0",
                        "{props.status.pats_today} {props.copy.pats_label} · {props.status.feeds_today} {props.copy.feeds_label}"
                    }
                }
                if let Some(line) = props.status.reaction_line.as_deref() {
                    div {
                        class: "mt-1 text-[11px] leading-snug text-zinc-300 px-1.5 truncate",
                        {line}
                    }
                }
                if props.status.cache.below_target {
                    div {
                        class: "mt-1 text-[11px] leading-tight text-amber-300 px-1.5",
                        "{props.copy.cache_low_hint}"
                    }
                }
            }
            div {
                class: "text-[10px] font-medium text-zinc-400 px-1.5 pt-0.5",
                "{props.copy.menu_agents_heading}"
            }
            {render_agent_list(props, "relative flex flex-col gap-0.5 max-h-28 overflow-y-auto")}
            div { class: "h-px w-full bg-white/10 my-0.5" }
            {render_status_actions(props)}
        }
    }
}

#[derive(Clone, Copy)]
enum StatusAction {
    Feed,
    RecallAvatar,
    ResetSession,
    Quit,
}

#[expect(
    unused_qualifications,
    reason = "dioxus rsx! event attributes expand with qualified paths"
)]
fn render_status_actions(props: &SettingsPanelProps) -> Element {
    let anim = props.settings.anim;
    let on_feed = props.on_feed;
    let on_recall_avatar = props.on_recall_avatar;
    let on_reset_session = props.on_reset_session;
    let on_quit = props.on_quit;
    let on_press_control = props.on_press_control;
    let on_hover_row = props.on_hover_row;

    let action_highlight_style =
        highlight_surface_style(anim.action_hover_y, anim.action_hover_alpha);

    let actions = [
        Some(StatusAction::Feed),
        props
            .settings
            .avatar_visible
            .then_some(StatusAction::RecallAvatar),
        Some(StatusAction::ResetSession),
        Some(StatusAction::Quit),
    ];

    rsx! {
        div {
            class: "relative flex flex-col gap-0.5",
            onmousemove: move |ev| ev.stop_propagation(),
            div {
                class: "absolute inset-x-0 h-7 rounded-[9px] pointer-events-none",
                style: action_highlight_style,
            }
            for (idx, action) in actions.into_iter().flatten().enumerate() {
                {
                    match action {
                        StatusAction::Feed => render_action_row(
                            "feed",
                            action_row_class(),
                            ControlId::Feed,
                            idx,
                            &props.copy.menu_feed,
                            anim.pressed_control,
                            anim.press_amount,
                            on_press_control,
                            on_hover_row,
                            move || {
                                if let Some(handler) = on_feed {
                                    handler.call(());
                                }
                            },
                        ),
                        StatusAction::RecallAvatar => render_action_row(
                            "recall-avatar",
                            action_row_class(),
                            ControlId::RecallAvatar,
                            idx,
                            &props.copy.menu_recall_avatar,
                            anim.pressed_control,
                            anim.press_amount,
                            on_press_control,
                            on_hover_row,
                            move || {
                                if let Some(handler) = on_recall_avatar {
                                    handler.call(());
                                }
                            },
                        ),
                        StatusAction::ResetSession => render_action_row(
                            "reset-session",
                            action_row_class(),
                            ControlId::ResetSession,
                            idx,
                            &props.copy.menu_reset_session,
                            anim.pressed_control,
                            anim.press_amount,
                            on_press_control,
                            on_hover_row,
                            move || {
                                if let Some(handler) = on_reset_session {
                                    handler.call(());
                                }
                            },
                        ),
                        StatusAction::Quit => render_action_row(
                            "quit",
                            "relative z-10 flex items-center justify-start gap-2 w-full h-7 px-2 rounded-[9px] bg-transparent text-rose-400 border-0 text-[12px] text-left cursor-pointer",
                            ControlId::Quit,
                            idx,
                            &props.copy.menu_quit,
                            anim.pressed_control,
                            anim.press_amount,
                            on_press_control,
                            on_hover_row,
                            move || {
                                if let Some(handler) = on_quit {
                                    handler.call(());
                                }
                            },
                        ),
                    }
                }
            }
        }
    }
}

#[expect(
    unused_qualifications,
    reason = "dioxus rsx! event attributes expand with qualified paths"
)]
fn render_settings_agent_section(props: &SettingsPanelProps) -> Element {
    let anim = props.settings.anim;
    let on_open_config = props.on_open_config;
    let on_reload_config = props.on_reload_config;
    let on_press_control = props.on_press_control;

    let edit_surface_style = button_surface_style(
        anim.pressed_control == Some(ControlId::EditConfig),
        anim.press_amount,
        true,
    );
    let reload_surface_style = button_surface_style(
        anim.pressed_control == Some(ControlId::ReloadConfig),
        anim.press_amount,
        true,
    );

    rsx! {
        // ACP Agents section + command preview + tactile config buttons.
        div {
            class: "flex flex-col gap-1.5",
            div {
                class: "text-[10px] font-medium text-zinc-400 px-1",
                "{props.copy.menu_agents_heading}"
            }
            div {
                class: "flex flex-col",
                {render_agent_list(props, "relative flex flex-col gap-0.5 max-h-24 overflow-y-auto")}
                if let Some(cmd) = props.settings.active_agent_command.as_deref() {
                    div {
                        class: "mt-1.5 px-2 py-1 rounded-[8px] bg-white/[0.06] border border-white/[0.06] text-[11px] font-mono text-zinc-300 truncate",
                        {cmd}
                    }
                }
            }
            div {
                class: "flex items-center gap-1.5",
                button {
                    class: "relative flex-1 h-7 px-2 rounded-[9px] bg-transparent text-zinc-100 border-0 text-[11px] font-medium leading-none inline-flex items-center justify-center whitespace-nowrap cursor-pointer",
                    r#type: "button",
                    onmousedown: move |_| emit_press(on_press_control, Some(ControlId::EditConfig)),
                    onmouseup: move |_| emit_press(on_press_control, None),
                    onclick: move |_| {
                        if let Some(handler) = on_open_config {
                            handler.call(());
                        }
                    },
                    div {
                        class: "absolute rounded-[9px] pointer-events-none",
                        style: edit_surface_style,
                    }
                    span { class: "relative z-10", "{props.copy.settings_edit_config_label}" }
                }
                button {
                    class: "relative h-7 px-2.5 rounded-[9px] bg-transparent text-zinc-100 border-0 text-[11px] font-medium leading-none inline-flex items-center justify-center whitespace-nowrap cursor-pointer shrink-0",
                    r#type: "button",
                    onmousedown: move |_| emit_press(on_press_control, Some(ControlId::ReloadConfig)),
                    onmouseup: move |_| emit_press(on_press_control, None),
                    onclick: move |_| {
                        if let Some(handler) = on_reload_config {
                            handler.call(());
                        }
                    },
                    div {
                        class: "absolute rounded-[9px] pointer-events-none",
                        style: reload_surface_style,
                    }
                    span { class: "relative z-10", "{props.copy.settings_reload_label}" }
                }
            }
        }
    }
}

fn render_settings_tab(props: &SettingsPanelProps) -> Element {
    let anim = props.settings.anim;
    let on_set_vision = props.on_set_vision;
    let on_set_detach_distance = props.on_set_detach_distance;
    let on_set_motion_pref = props.on_set_motion_pref;
    let on_set_locale_pref = props.on_set_locale_pref;
    let on_press_control = props.on_press_control;

    rsx! {
        div {
            class: "flex flex-col",
            div {
                class: "flex flex-col gap-2.5",
                {render_settings_agent_section(props)}

                div { class: "h-px w-full bg-white/10" }

                {render_segment_row(
                    &props.copy.settings_vision_label,
                    "relative inline-grid grid-cols-3 w-[148px] h-7 p-0.5 rounded-[10px] bg-white/[0.07] border border-white/[0.06] shrink-0",
                    SegmentWidth::Three,
                    false,
                    seg_pill_style(anim.vision_slide, SEG3_CELL_WIDTH_PX, anim.pressed_control, anim.press_amount, ControlId::Vision),
                    [VisionMode::Auto, VisionMode::Hd, VisionMode::Off]
                        .into_iter()
                        .map(|mode| (mode, mode.label(&props.copy), props.settings.vision_mode == mode)),
                    ControlId::Vision,
                    on_press_control,
                    on_set_vision,
                )}
                {render_segment_row(
                    &props.copy.settings_pull_distance_label,
                    "relative inline-grid grid-cols-3 w-[148px] h-7 p-0.5 rounded-[10px] bg-white/[0.07] border border-white/[0.06] shrink-0",
                    SegmentWidth::Three,
                    true,
                    seg_pill_style(anim.detach_slide, SEG3_CELL_WIDTH_PX, anim.pressed_control, anim.press_amount, ControlId::Detach),
                    DETACH_PRESETS
                        .into_iter()
                        .map(|(preset, label)| (preset, label, (props.settings.detach_distance_pt - preset).abs() < 4.0)),
                    ControlId::Detach,
                    on_press_control,
                    on_set_detach_distance,
                )}
                {render_segment_row(
                    &props.copy.settings_motion_label,
                    "relative inline-grid grid-cols-3 w-[148px] h-7 p-0.5 rounded-[10px] bg-white/[0.07] border border-white/[0.06] shrink-0",
                    SegmentWidth::Three,
                    false,
                    seg_pill_style(anim.motion_slide, SEG3_CELL_WIDTH_PX, anim.pressed_control, anim.press_amount, ControlId::Motion),
                    [
                        (MotionPrefVm::System, props.copy.settings_system_label.as_str(), props.settings.motion_pref == MotionPrefVm::System),
                        (MotionPrefVm::Standard, props.copy.settings_motion_standard_label.as_str(), props.settings.motion_pref == MotionPrefVm::Standard),
                        (MotionPrefVm::Reduced, props.copy.settings_motion_reduced_label.as_str(), props.settings.motion_pref == MotionPrefVm::Reduced),
                    ],
                    ControlId::Motion,
                    on_press_control,
                    on_set_motion_pref,
                )}
                {render_segment_row(
                    &props.copy.settings_language_label,
                    "relative inline-grid grid-cols-4 w-[180px] h-7 p-0.5 rounded-[10px] bg-white/[0.07] border border-white/[0.06] shrink-0",
                    SegmentWidth::Four,
                    false,
                    seg_pill_style(anim.locale_slide, SEG4_CELL_WIDTH_PX, anim.pressed_control, anim.press_amount, ControlId::Locale),
                    [
                        (LocalePrefVm::System, props.copy.settings_system_label.as_str(), props.settings.locale_pref == LocalePrefVm::System),
                        (LocalePrefVm::Zh, "中文", props.settings.locale_pref == LocalePrefVm::Zh),
                        (LocalePrefVm::En, "EN", props.settings.locale_pref == LocalePrefVm::En),
                        (LocalePrefVm::Ja, "日本語", props.settings.locale_pref == LocalePrefVm::Ja),
                    ],
                    ControlId::Locale,
                    on_press_control,
                    on_set_locale_pref,
                )}
            }
            if let Some(notice) = props.settings.notice.as_deref() {
                div {
                    class: "mt-2 text-[11px] leading-tight text-amber-300 px-1 truncate",
                    {notice}
                }
            }
        }
    }
}

#[expect(
    clippy::too_many_arguments,
    reason = "shared segmented control row eliminates four duplicated RSX blocks"
)]
#[expect(
    unused_qualifications,
    reason = "dioxus rsx! event attributes expand with qualified paths"
)]
fn render_segment_row<'a, T: Copy + 'static>(
    label: &str,
    track_class: &'static str,
    width: SegmentWidth,
    tabular_nums: bool,
    pill_style: String,
    options: impl IntoIterator<Item = (T, &'a str, bool)>,
    make_id: fn(usize) -> ControlId,
    on_press_control: Option<EventHandler<Option<ControlId>>>,
    on_select: Option<EventHandler<T>>,
) -> Element {
    rsx! {
        div {
            class: "flex items-center justify-between gap-2",
            span {
                class: "text-[12px] text-zinc-300 whitespace-nowrap shrink-0",
                {label}
            }
            div {
                class: track_class,
                div {
                    class: "absolute rounded-[8px] bg-white/[0.16] border border-white/[0.12] pointer-events-none",
                    style: pill_style,
                }
                for (idx, (value, option_label, active)) in options.into_iter().enumerate() {
                    {
                        let cls = if tabular_nums {
                            format!("{} tabular-nums", segment_label_class(active, width))
                        } else {
                            segment_label_class(active, width).to_owned()
                        };
                        rsx! {
                            button {
                                key: "{idx}",
                                class: cls,
                                r#type: "button",
                                onmousedown: move |_| emit_press(on_press_control, Some(make_id(idx))),
                                onmouseup: move |_| emit_press(on_press_control, None),
                                onclick: move |_| {
                                    if let Some(handler) = on_select {
                                        handler.call(value);
                                    }
                                },
                                {option_label}
                            }
                        }
                    }
                }
            }
        }
    }
}

/// Computes the vertical offset of a fluid-hover highlight inside a 28px-row list with 2px gap.
#[must_use]
pub fn list_row_offset_y(index: usize) -> f64 {
    #[expect(
        clippy::cast_precision_loss,
        reason = "list index is small and fits exactly in f64"
    )]
    {
        index as f64 * f64::from(LIST_ROW_STRIDE_PX)
    }
}

fn emit_press(handler: Option<EventHandler<Option<ControlId>>>, control: Option<ControlId>) {
    if let Some(cb) = handler {
        cb.call(control);
    }
}

fn emit_hover(
    handler: Option<EventHandler<(ListGroup, Option<usize>)>>,
    group: ListGroup,
    index: Option<usize>,
) {
    if let Some(cb) = handler {
        cb.call((group, index));
    }
}

const fn tab_press_inset(pressed: Option<ControlId>, amount: f32) -> f32 {
    if matches!(pressed, Some(ControlId::TabStatus | ControlId::TabSettings)) {
        amount.clamp(0.0, 1.0)
    } else {
        0.0
    }
}

fn pill_layout_style(slide: f32, cell_width: f32, inset: f32) -> String {
    let left = slide.mul_add(cell_width, 2.0) + inset;
    let top = 2.0 + inset;
    let width = 2.0_f32.mul_add(-inset, cell_width);
    let height = 2.0_f32.mul_add(-inset, 24.0);
    format!("left: {left:.2}px; top: {top:.2}px; width: {width:.2}px; height: {height:.2}px;")
}

fn seg_pill_style(
    slide: f32,
    cell_width: f32,
    pressed: Option<ControlId>,
    press_amount: f32,
    make_id: fn(usize) -> ControlId,
) -> String {
    let is_group_pressed = matches!(pressed, Some(id) if (0..4).any(|i| make_id(i) == id));
    let inset = if is_group_pressed {
        press_amount.clamp(0.0, 1.0)
    } else {
        0.0
    };
    pill_layout_style(slide, cell_width, inset)
}

fn snap_half_px(value: f32) -> f32 {
    (value * 2.0).round() * 0.5
}

fn highlight_surface_style(hover_y: f32, hover_alpha: f32) -> String {
    let clamped = hover_alpha.clamp(0.0, 1.0);
    if clamped <= 0.005 {
        return "display: none;".to_owned();
    }
    let alpha = 0.08 * clamped;
    let snapped_y = snap_half_px(hover_y);
    format!("top: {snapped_y:.1}px; background-color: rgba(255, 255, 255, {alpha:.4});")
}

fn row_press_style(is_pressed: bool, amount: f32, active: bool) -> String {
    if !is_pressed {
        return String::new();
    }
    let t = amount.clamp(0.0, 1.0);
    if t <= 0.01 {
        return String::new();
    }
    let base = if active { 0.12_f32 } else { 0.0 };
    let alpha = 0.14_f32.mul_add(t, base);
    format!("background-color: rgba(255, 255, 255, {alpha:.3});")
}

fn button_surface_style(is_pressed: bool, amount: f32, filled: bool) -> String {
    let t = if is_pressed {
        amount.clamp(0.0, 1.0)
    } else {
        0.0
    };
    let alpha = if filled {
        0.08_f32.mul_add(t, 0.10)
    } else {
        0.12 * t
    };
    let border_alpha = if filled { 0.08 } else { 0.10 * t };
    format!(
        "inset: {t:.2}px; background-color: rgba(255, 255, 255, {alpha:.3}); border: 1px solid rgba(255, 255, 255, {border_alpha:.3});"
    )
}

#[derive(Clone, Copy)]
enum SegmentWidth {
    Tab,
    Three,
    Four,
}

const fn segment_label_class(active: bool, width: SegmentWidth) -> &'static str {
    match (active, width) {
        (true, SegmentWidth::Tab) => {
            "relative z-10 w-[58px] h-6 rounded-[8px] bg-transparent text-zinc-100 border-0 text-[11px] font-medium leading-none inline-flex items-center justify-center whitespace-nowrap cursor-pointer"
        }
        (true, SegmentWidth::Three) => {
            "relative z-10 w-[48px] h-6 rounded-[8px] bg-transparent text-zinc-100 border-0 text-[11px] font-medium leading-none inline-flex items-center justify-center whitespace-nowrap cursor-pointer"
        }
        (true, SegmentWidth::Four) => {
            "relative z-10 w-[44px] h-6 rounded-[8px] bg-transparent text-zinc-100 border-0 text-[11px] font-medium leading-none inline-flex items-center justify-center whitespace-nowrap cursor-pointer"
        }
        (false, SegmentWidth::Tab) => {
            "relative z-10 w-[58px] h-6 rounded-[8px] bg-transparent text-zinc-400 hover:text-zinc-200 border-0 text-[11px] font-medium leading-none inline-flex items-center justify-center whitespace-nowrap cursor-pointer"
        }
        (false, SegmentWidth::Three) => {
            "relative z-10 w-[48px] h-6 rounded-[8px] bg-transparent text-zinc-400 hover:text-zinc-200 border-0 text-[11px] leading-none inline-flex items-center justify-center whitespace-nowrap cursor-pointer"
        }
        (false, SegmentWidth::Four) => {
            "relative z-10 w-[44px] h-6 rounded-[8px] bg-transparent text-zinc-400 hover:text-zinc-200 border-0 text-[11px] leading-none inline-flex items-center justify-center whitespace-nowrap cursor-pointer"
        }
    }
}

const fn agent_row_class(active: bool) -> &'static str {
    if active {
        "relative z-10 flex items-center justify-between w-full h-7 shrink-0 px-2 rounded-[9px] bg-white/[0.12] text-zinc-100 border-0 text-[12px] font-medium text-left cursor-pointer"
    } else {
        "relative z-10 flex items-center justify-between w-full h-7 shrink-0 px-2 rounded-[9px] bg-transparent text-zinc-200 border-0 text-[12px] text-left cursor-pointer"
    }
}

const fn action_row_class() -> &'static str {
    "relative z-10 flex items-center justify-start gap-2 w-full h-7 px-2 rounded-[9px] bg-transparent text-zinc-200 border-0 text-[12px] text-left cursor-pointer"
}
