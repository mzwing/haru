//! Compact Tailwind CSS v4 right-click status, agent switcher, and cache telemetry menu.

#![expect(
    clippy::empty_enums,
    clippy::same_name_method,
    reason = "dioxus::Props derive macro generates module-level helper enums and builder methods"
)]

use std::sync::Arc;

use dioxus::prelude::*;

use crate::ui::view_model::{LocaleCopy, StatusMenuVm, VisionMode};

/// Props for [`StatusMenu`].
#[expect(
    missing_debug_implementations,
    reason = "EventHandler callbacks do not implement Debug"
)]
#[derive(Props, Clone, PartialEq)]
pub struct StatusMenuProps {
    /// Menu view model including mood, pats, agents, and cache telemetry.
    pub vm: StatusMenuVm,
    /// Active vision mode displayed as a quick toggle row.
    #[props(default)]
    pub vision_mode: VisionMode,
    /// Localized labels.
    pub copy: LocaleCopy,
    /// Called when the user selects an agent profile by ID.
    #[props(default)]
    pub on_select_agent: Option<EventHandler<String>>,
    /// Called when the user cycles vision mode (`Auto` / `HD` / `Off`).
    #[props(default)]
    pub on_cycle_vision: Option<EventHandler<()>>,
    /// Called when the user feeds Haru a treat.
    #[props(default)]
    pub on_feed: Option<EventHandler<()>>,
    /// Called when the user returns Haru to the notch.
    #[props(default)]
    pub on_return_notch: Option<EventHandler<()>>,
    /// Called when the user resets the current workspace session.
    #[props(default)]
    pub on_reset_session: Option<EventHandler<()>>,
    /// Called when the user opens the Notch Host Settings tab.
    #[props(default)]
    pub on_open_settings: Option<EventHandler<()>>,
    /// Called when the user quits Haru.
    #[props(default)]
    pub on_quit: Option<EventHandler<()>>,
}

#[derive(Clone, Copy)]
enum StatusMenuAction {
    Vision,
    Feed,
    ReturnNotch,
    ResetSession,
    OpenSettings,
    Quit,
}

impl StatusMenuAction {
    const fn key(self) -> &'static str {
        match self {
            Self::Vision => "vision",
            Self::Feed => "feed",
            Self::ReturnNotch => "return-notch",
            Self::ResetSession => "reset-session",
            Self::OpenSettings => "open-settings",
            Self::Quit => "quit",
        }
    }
}

/// Renders the compact `w-56` right-click popover with `tabular-nums` cache telemetry.
#[component]
pub fn StatusMenu(props: StatusMenuProps) -> Element {
    let cache_pct = props.vm.cache.formatted_percent();
    let cache_class = if props.vm.cache.below_target {
        "inline-flex items-center gap-1 px-1.5 py-0.5 rounded-full bg-amber-500/20 text-amber-300 text-[11px] font-medium tabular-nums whitespace-nowrap shrink-0"
    } else {
        "inline-flex items-center gap-1 px-1.5 py-0.5 rounded-full bg-white/[0.10] text-zinc-300 text-[11px] font-medium tabular-nums whitespace-nowrap shrink-0"
    };
    let vision_label = props.vision_mode.label(&props.copy);
    let on_select_agent = props.on_select_agent;
    let on_cycle_vision = props.on_cycle_vision;
    let on_feed = props.on_feed;
    let on_return_notch = props.on_return_notch;
    let on_reset_session = props.on_reset_session;
    let on_open_settings = props.on_open_settings;
    let on_quit = props.on_quit;

    let actions = [
        Some(StatusMenuAction::Vision),
        Some(StatusMenuAction::Feed),
        props.vm.is_perched.then_some(StatusMenuAction::ReturnNotch),
        Some(StatusMenuAction::ResetSession),
        Some(StatusMenuAction::OpenSettings),
        Some(StatusMenuAction::Quit),
    ];

    rsx! {
        div {
            class: "w-56 max-w-full rounded-2xl bg-black border border-white/14 p-2 flex flex-col gap-0.5 text-zinc-100",
            div {
                class: "flex flex-col",
                div {
                    class: "flex items-center justify-between gap-2 px-2 py-1",
                    div {
                        class: "flex flex-col min-w-0",
                        span {
                            class: "text-[12px] font-medium leading-tight truncate text-zinc-100",
                            "{props.vm.mood_label}"
                        }
                        span {
                            class: "text-[10px] leading-tight text-zinc-400 tabular-nums whitespace-nowrap",
                            "{props.vm.pats_today} {props.copy.pats_label} · {props.vm.feeds_today} {props.copy.feeds_label}"
                        }
                    }
                    span {
                        class: cache_class,
                        span { "{props.copy.cache_label}" }
                        span { {cache_pct} }
                    }
                }
                if let Some(line) = props.vm.reaction_line.as_deref() {
                    div {
                        class: "mt-0.5 text-[11px] leading-snug text-zinc-300 px-2 pb-0.5 truncate",
                        {line}
                    }
                }
                if props.vm.cache.below_target {
                    div {
                        class: "mt-0.5 text-[10px] leading-tight text-amber-300 px-2 pb-1",
                        "{props.copy.cache_low_hint}"
                    }
                }
            }
            div { class: "h-px w-full bg-white/10 my-0.5" }
            div {
                class: "text-[10px] font-medium text-zinc-400 px-2 pt-0.5",
                "{props.copy.menu_agents_heading}"
            }
            if props.vm.agents.is_empty() {
                div {
                    class: "text-[12px] text-zinc-400 px-2 py-1",
                    "{props.copy.no_agent_configured}"
                }
            } else {
                div {
                    class: "flex flex-col gap-0.5 max-h-28 overflow-y-auto",
                    for agent in props.vm.agents.iter() {
                        {
                            let agent_id = Arc::clone(&agent.id);
                            let row_class = if agent.active {
                                "flex items-center justify-between w-full h-7 shrink-0 px-2 rounded-[9px] bg-white/[0.12] text-zinc-100 border-0 text-[12px] font-medium text-left cursor-pointer"
                            } else {
                                "flex items-center justify-between w-full h-7 shrink-0 px-2 rounded-[9px] bg-transparent hover:bg-white/[0.08] text-zinc-200 border-0 text-[12px] text-left cursor-pointer"
                            };
                            let name = agent.name.as_ref();
                            let active = agent.active;
                            rsx! {
                                button {
                                    key: "{agent_id}",
                                    class: row_class,
                                    r#type: "button",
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
                    }
                }
            }
            div { class: "h-px w-full bg-white/10 my-0.5" }
            div {
                class: "flex flex-col gap-0.5",
                for action in actions.into_iter().flatten() {
                    {
                        let row_key = action.key();
                        match action {
                            StatusMenuAction::Vision => rsx! {
                                button {
                                    key: "{row_key}",
                                    class: "flex items-center justify-between gap-2 w-full h-7 px-2 rounded-[9px] bg-transparent hover:bg-white/[0.08] text-zinc-200 border-0 text-[12px] text-left cursor-pointer",
                                    r#type: "button",
                                    onclick: move |_| {
                                        if let Some(handler) = on_cycle_vision {
                                            handler.call(());
                                        }
                                    },
                                    span { "{props.copy.settings_vision_label}" }
                                    span { class: "text-[11px] text-zinc-400", {vision_label} }
                                }
                            },
                            StatusMenuAction::Feed => rsx! {
                                button {
                                    key: "{row_key}",
                                    class: "flex items-center justify-start gap-2 w-full h-7 px-2 rounded-[9px] bg-transparent hover:bg-white/[0.08] text-zinc-200 border-0 text-[12px] text-left cursor-pointer",
                                    r#type: "button",
                                    onclick: move |_| {
                                        if let Some(handler) = on_feed {
                                            handler.call(());
                                        }
                                    },
                                    span { "{props.copy.menu_feed}" }
                                }
                            },
                            StatusMenuAction::ReturnNotch => rsx! {
                                button {
                                    key: "{row_key}",
                                    class: "flex items-center justify-start gap-2 w-full h-7 px-2 rounded-[9px] bg-transparent hover:bg-white/[0.08] text-zinc-200 border-0 text-[12px] text-left cursor-pointer",
                                    r#type: "button",
                                    onclick: move |_| {
                                        if let Some(handler) = on_return_notch {
                                            handler.call(());
                                        }
                                    },
                                    span { "{props.copy.menu_return_notch}" }
                                }
                            },
                            StatusMenuAction::ResetSession => rsx! {
                                button {
                                    key: "{row_key}",
                                    class: "flex items-center justify-start gap-2 w-full h-7 px-2 rounded-[9px] bg-transparent hover:bg-white/[0.08] text-zinc-200 border-0 text-[12px] text-left cursor-pointer",
                                    r#type: "button",
                                    onclick: move |_| {
                                        if let Some(handler) = on_reset_session {
                                            handler.call(());
                                        }
                                    },
                                    span { "{props.copy.menu_reset_session}" }
                                }
                            },
                            StatusMenuAction::OpenSettings => rsx! {
                                button {
                                    key: "{row_key}",
                                    class: "flex items-center justify-start gap-2 w-full h-7 px-2 rounded-[9px] bg-transparent hover:bg-white/[0.08] text-zinc-200 border-0 text-[12px] text-left cursor-pointer",
                                    r#type: "button",
                                    onclick: move |_| {
                                        if let Some(handler) = on_open_settings {
                                            handler.call(());
                                        }
                                    },
                                    span { "{props.copy.menu_open_settings}" }
                                }
                            },
                            StatusMenuAction::Quit => rsx! {
                                button {
                                    key: "{row_key}",
                                    class: "flex items-center justify-start gap-2 w-full h-7 px-2 rounded-[9px] bg-transparent hover:bg-white/[0.08] text-rose-400 border-0 text-[12px] text-left cursor-pointer",
                                    r#type: "button",
                                    onclick: move |_| {
                                        if let Some(handler) = on_quit {
                                            handler.call(());
                                        }
                                    },
                                    span { "{props.copy.menu_quit}" }
                                }
                            },
                        }
                    }
                }
            }
        }
    }
}
