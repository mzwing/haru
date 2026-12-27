//! Single-line rim input bar rendered inside the morphed WGSL hood track.

#![expect(
    clippy::empty_enums,
    clippy::same_name_method,
    reason = "dioxus::Props derive macro generates module-level helper enums and builder methods"
)]

use dioxus::prelude::*;

use crate::ui::view_model::{ComposerVm, LocaleCopy, VisionMode};

const COMPOSER_MAX_TEXT_ADVANCE_PT: f64 = 252.0;

const fn estimated_char_advance_pt(ch: char) -> f64 {
    if ch.is_ascii() { 7.2 } else { 13.2 }
}

fn tail_within_advance(text: &str, max_advance_pt: f64) -> (&str, f64) {
    let mut advance = 0.0_f64;
    let mut start = text.len();
    for (idx, ch) in text.char_indices().rev() {
        let ch_adv = estimated_char_advance_pt(ch);
        if advance + ch_adv > max_advance_pt {
            break;
        }
        advance += ch_adv;
        start = idx;
    }
    (&text[start..], advance)
}

/// Returns the trailing `(draft, preedit, total_advance_pt)` slice that fits inside the composer track.
pub(crate) fn visible_composer_window<'a>(
    draft: &'a str,
    preedit: &'a str,
) -> (&'a str, &'a str, f64) {
    let (visible_preedit, preedit_adv) = tail_within_advance(preedit, COMPOSER_MAX_TEXT_ADVANCE_PT);
    let remaining = (COMPOSER_MAX_TEXT_ADVANCE_PT - preedit_adv).max(0.0);
    let (visible_draft, draft_adv) = tail_within_advance(draft, remaining);
    (visible_draft, visible_preedit, draft_adv + preedit_adv)
}

/// Props for [`ComposerBar`].
#[expect(
    missing_debug_implementations,
    reason = "EventHandler callbacks do not implement Debug"
)]
#[derive(Props, Clone, PartialEq)]
pub struct ComposerBarProps {
    /// Current composer view model.
    pub vm: ComposerVm,
    /// Localized labels and placeholders.
    pub copy: LocaleCopy,
    /// Whether the caret is visible (hidden immediately while retracting after `Esc`).
    #[props(default = true)]
    pub focused: bool,
    /// Called when the user cycles the `Auto` / `HD` / `Off` vision badge.
    #[props(default)]
    pub on_cycle_vision: Option<EventHandler<()>>,
}

/// Minimal single-line input pill embedded directly inside the morphed `300×24` hood track.
///
/// Visible text, IME pre-edit composition, placeholder, and caret render purely from
/// `BridgeState::draft` and `ime_preedit` via Tailwind DOM spans while `blitz-shell` keeps
/// native window IME enabled, avoiding split-brain state with Blitz's Latin-only `PlainEditor`.
#[component]
pub fn ComposerBar(props: ComposerBarProps) -> Element {
    let placeholder = if props.vm.is_working {
        props.copy.composer_steer_placeholder.as_str()
    } else {
        props.copy.composer_placeholder.as_str()
    };
    let vision_label = props.vm.vision_mode.label(&props.copy);
    let vision_class = match props.vm.vision_mode {
        VisionMode::Hd => {
            "shrink-0 px-1.5 h-[18px] inline-flex items-center justify-center rounded-full text-[10px] font-medium leading-none bg-amber-500/20 text-amber-700 dark:text-amber-300 border-0 cursor-pointer whitespace-nowrap"
        }
        VisionMode::Auto | VisionMode::Off => {
            "shrink-0 px-1.5 h-[18px] inline-flex items-center justify-center rounded-full text-[10px] font-normal leading-none bg-transparent text-zinc-500 hover:text-zinc-800 dark:text-zinc-400 dark:hover:text-zinc-200 border-0 cursor-pointer whitespace-nowrap"
        }
    };
    let on_cycle_vision = props.on_cycle_vision;
    let show_placeholder = props.vm.draft.is_empty() && props.vm.ime_preedit.is_empty();
    let (visible_draft, visible_preedit, _) =
        visible_composer_window(&props.vm.draft, &props.vm.ime_preedit);

    rsx! {
        div {
            class: "relative flex shrink-0 items-center w-[300px] h-[24px] px-2.5 gap-1.5",
            div {
                class: "relative flex-1 min-w-0 h-[24px] cursor-text",
                div {
                    class: "pointer-events-none flex flex-nowrap items-center h-[24px] leading-[24px] text-[13px] font-sans overflow-hidden whitespace-pre",
                    if show_placeholder {
                        if props.focused {
                            span {
                                class: "w-[1.5px] h-3.5 bg-rose-500 shrink-0 mr-px",
                            }
                        }
                        span {
                            class: "text-zinc-500 dark:text-zinc-400 truncate",
                            {placeholder}
                        }
                    } else {
                        if !visible_draft.is_empty() {
                            span {
                                class: "text-zinc-900 dark:text-zinc-100 whitespace-pre shrink-0",
                                {visible_draft}
                            }
                        }
                        if !visible_preedit.is_empty() {
                            span {
                                class: "text-zinc-900 dark:text-zinc-100 underline decoration-rose-400 whitespace-pre shrink-0",
                                {visible_preedit}
                            }
                        }
                        if props.focused {
                            span {
                                class: "w-[1.5px] h-3.5 bg-rose-500 shrink-0 ml-px",
                            }
                        }
                    }
                }
            }
            button {
                class: vision_class,
                r#type: "button",
                disabled: !props.focused,
                aria_label: vision_label,
                onclick: move |_| {
                    if props.focused
                        && let Some(handler) = on_cycle_vision
                    {
                        handler.call(());
                    }
                },
                {vision_label}
            }
        }
    }
}
