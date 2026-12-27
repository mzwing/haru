//! Numbered `1`..`9` permission pills extruded beneath the perched companion.

#![expect(
    clippy::empty_enums,
    clippy::same_name_method,
    reason = "dioxus::Props derive macro generates module-level helper enums and builder methods"
)]

use std::sync::Arc;

use dioxus::prelude::*;

use crate::ui::view_model::{LocaleCopy, PermissionPromptVm};

/// Props for [`PermissionPills`].
#[expect(
    missing_debug_implementations,
    reason = "EventHandler callbacks do not implement Debug"
)]
#[derive(Props, Clone, PartialEq)]
pub struct PermissionPillsProps {
    /// Active permission request to display.
    pub prompt: PermissionPromptVm,
    /// Localized labels and keyboard hint.
    pub copy: LocaleCopy,
    /// Called with `(request_id, option_id)` when the user clicks a decision pill.
    #[props(default)]
    pub on_select: Option<EventHandler<(u64, String)>>,
}

/// Renders compact vertical permission pills matching the extruded liquid capsule silhouette.
#[component]
pub fn PermissionPills(props: PermissionPillsProps) -> Element {
    let on_select = props.on_select;
    let request_id = props.prompt.request_id;
    let selected = props.prompt.selected_option_id;

    rsx! {
        div {
            class: "flex flex-col items-start gap-1.5 w-[316px] max-w-full max-h-[316px] overflow-hidden",
            div {
                class: "inline-flex items-center max-w-full px-3.5 h-8 rounded-full bg-emerald-400 text-zinc-950 text-[13px] font-medium leading-none truncate",
                "{props.prompt.title}"
            }
            for (index, choice) in props.prompt.choices.iter().take(9).enumerate() {
                {
                    let option_id = Arc::clone(&choice.option_id);
                    let is_selected = selected.as_deref() == Some(choice.option_id.as_ref());
                    let pill_class = if is_selected {
                        "inline-flex items-center gap-2 h-8 px-3 rounded-full bg-zinc-100 text-zinc-950 dark:bg-zinc-100 dark:text-zinc-950 border border-zinc-950/15 text-[13px] font-medium leading-none whitespace-nowrap cursor-pointer"
                    } else if choice.is_allow {
                        "inline-flex items-center gap-2 h-8 px-3 rounded-full bg-zinc-900/95 hover:bg-zinc-800 text-zinc-100 border border-white/15 text-[13px] font-medium leading-none whitespace-nowrap cursor-pointer"
                    } else {
                        "inline-flex items-center gap-2 h-8 px-3 rounded-full bg-zinc-900/90 hover:bg-zinc-800 text-zinc-200 border border-white/10 text-[13px] font-medium leading-none whitespace-nowrap cursor-pointer"
                    };
                    let badge_class = if is_selected {
                        "inline-flex items-center justify-center w-[18px] h-[18px] rounded bg-zinc-950/10 text-zinc-950 font-mono text-[11px] font-semibold tabular-nums shrink-0"
                    } else {
                        "inline-flex items-center justify-center w-[18px] h-[18px] rounded bg-white/12 text-zinc-300 font-mono text-[11px] font-semibold tabular-nums shrink-0"
                    };
                    let key_number = index + 1;
                    let label = choice.label.as_ref();
                    rsx! {
                        button {
                            key: "{option_id}",
                            class: pill_class,
                            r#type: "button",
                            "data-selected": if is_selected { "true" } else { "false" },
                            onclick: move |_| {
                                if let Some(handler) = on_select {
                                    handler.call((request_id, option_id.as_ref().to_owned()));
                                }
                            },
                            span { class: badge_class, "{key_number}" }
                            span { {label} }
                        }
                    }
                }
            }
        }
    }
}
