//! Compact border-only reply bubble shown only when non-empty reply text or errors arrive.

#![expect(
    clippy::empty_enums,
    clippy::same_name_method,
    reason = "dioxus::Props derive macro generates module-level helper enums and builder methods"
)]

use dioxus::prelude::*;

use crate::ui::view_model::{LocaleCopy, ReplyCardVm};

/// Props for [`ReplyCard`].
#[expect(
    missing_debug_implementations,
    reason = "EventHandler callbacks do not implement Debug"
)]
#[derive(Props, Clone, PartialEq)]
pub struct ReplyCardProps {
    /// Reply text and tool activity state.
    pub reply: ReplyCardVm,
    /// Localized status labels.
    pub copy: LocaleCopy,
    /// Called when the user clicks the compact dismiss button.
    #[props(default)]
    pub on_dismiss: Option<EventHandler<()>>,
}

/// Renders streamed assistant prose cleanly with zero `box-shadow` halo.
#[component]
pub fn ReplyCard(props: ReplyCardProps) -> Element {
    let on_dismiss = props.on_dismiss;
    let status_text = if props.reply.was_cancelled {
        Some(props.copy.status_cancelled.as_str())
    } else {
        None
    };
    let tool_line = props.reply.tool_line.as_deref().filter(|s| !s.is_empty());
    let text_class = if tool_line.is_some() {
        "m-0 mt-1 text-[13px] leading-snug text-zinc-900 dark:text-zinc-100 whitespace-pre-wrap break-words select-text"
    } else {
        "m-0 text-[13px] leading-snug text-zinc-900 dark:text-zinc-100 whitespace-pre-wrap break-words select-text"
    };

    rsx! {
        div {
            class: "relative w-[320px] max-w-full rounded-2xl bg-zinc-50/95 dark:bg-zinc-900/95 border border-black/10 dark:border-white/12 px-3 py-2 flex flex-col max-h-[180px] overflow-hidden text-zinc-900 dark:text-zinc-100",
            div {
                class: "flex items-start justify-between gap-2",
                div {
                    class: "min-w-0 flex-1 flex flex-col",
                    if let Some(tool) = tool_line {
                        div {
                            class: "font-mono text-[11px] leading-tight text-zinc-500 dark:text-zinc-400 truncate",
                            {tool}
                        }
                    }
                    if !props.reply.text.is_empty() {
                        p {
                            class: text_class,
                            "{props.reply.text}"
                        }
                    }
                }
                button {
                    class: "shrink-0 inline-flex items-center justify-center w-5 h-5 rounded-full bg-transparent hover:bg-black/5 dark:hover:bg-white/10 text-zinc-400 hover:text-zinc-700 dark:hover:text-zinc-200 border-0 text-[13px] leading-none cursor-pointer",
                    r#type: "button",
                    aria_label: "{props.copy.close_label}",
                    onclick: move |_| {
                        if let Some(handler) = on_dismiss {
                            handler.call(());
                        }
                    },
                    "×"
                }
            }
            if let Some(status) = status_text {
                div {
                    class: "mt-1 pt-1 text-[11px] leading-tight text-zinc-500 dark:text-zinc-400 border-t border-black/5 dark:border-white/10",
                    {status}
                }
            }
        }
    }
}
