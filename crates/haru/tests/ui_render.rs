//! Headless offscreen `DioxusDocument` + `anyrender_vello_cpu` layout and pixel tests.

#![expect(
    clippy::empty_enums,
    clippy::same_name_method,
    reason = "dioxus::Props derive macro generates module-level helper enums and builder methods"
)]

use std::env;
use std::fs::{self, File};
use std::io::BufWriter;
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock, PoisonError};

use anyrender::ImageRenderer;
use anyrender_vello_cpu::VelloCpuImageRenderer;
use blitz_dom::BaseDocument;
use blitz_traits::shell::{ColorScheme, Viewport};
use dioxus::prelude::*;
use dioxus_native::{DioxusDocument, DocumentConfig};
use haru::physics::{PerchUiState, StageMode};
use haru::renderer::{CatPaintParams, paint_cat_scene};
use haru::ui::{
    AgentOptionVm, CacheTelemetryVm, ComposerBar, ComposerVm, HaruApp, HaruViewModel, LocaleCopy,
    LocalePrefVm, MotionPrefVm, NotchPopoverTab, PanelAnimVm, PermissionChoiceVm, PermissionPills,
    PermissionPromptVm, ReplyCard, ReplyCardVm, SettingsPanel, SettingsVm, StatusMenu,
    StatusMenuVm, ThemeMode, UiLocale, VisionMode, WindowRole, build_system_font_context,
    list_row_offset_y,
};

struct RenderOutcome {
    width: u32,
    height: u32,
    rgba: Vec<u8>,
    non_transparent_pixels: usize,
    max_right_edge: f32,
    layout_nodes: usize,
}

// `blitz-paint` 0.2.1 stores clip layer depth in process-global atomics reset on each paint call.
static PAINT_LOCK: Mutex<()> = Mutex::new(());
static SYSTEM_FONT_CTX: OnceLock<blitz_dom::FontContext> = OnceLock::new();

fn shared_font_context() -> blitz_dom::FontContext {
    SYSTEM_FONT_CTX
        .get_or_init(|| build_system_font_context(haru_platform::default_backend().as_ref()))
        .clone()
}

fn build_resolved_doc(
    vdom: VirtualDom,
    width: u32,
    height: u32,
    scale: u32,
    theme: ThemeMode,
) -> DioxusDocument {
    let color_scheme = match theme {
        ThemeMode::Light => ColorScheme::Light,
        ThemeMode::Dark => ColorScheme::Dark,
    };
    let px_w = width * scale;
    let px_h = height * scale;
    #[expect(
        clippy::cast_precision_loss,
        reason = "small integer DPR scale factor fits exactly in f32"
    )]
    let scale_f32 = scale as f32;
    let mut doc = DioxusDocument::new(
        vdom,
        DocumentConfig {
            font_ctx: Some(shared_font_context()),
            viewport: Some(Viewport::new(px_w, px_h, scale_f32, color_scheme)),
            ..Default::default()
        },
    );
    doc.initial_build();
    doc.resolve(0.0);
    doc
}

fn render_vdom(
    vdom: VirtualDom,
    width: u32,
    height: u32,
    scale: u32,
    theme: ThemeMode,
) -> RenderOutcome {
    let px_w = width * scale;
    let px_h = height * scale;
    let doc = build_resolved_doc(vdom, width, height, scale, theme);

    let (max_right_edge, layout_nodes) = inspect_layout(&doc.inner);
    let mut buffer = vec![0_u8; (px_w * px_h * 4) as usize];
    let mut renderer = VelloCpuImageRenderer::new(px_w, px_h);
    let paint_guard = PAINT_LOCK.lock().unwrap_or_else(PoisonError::into_inner);
    renderer.render(
        |scene| {
            blitz_paint::paint_scene(scene, &doc.inner, f64::from(scale), px_w, px_h);
        },
        &mut buffer,
    );
    drop(paint_guard);

    let non_transparent_pixels = buffer
        .as_chunks::<4>()
        .0
        .iter()
        .filter(|px| px[3] > 8)
        .count();

    RenderOutcome {
        width: px_w,
        height: px_h,
        rgba: buffer,
        non_transparent_pixels,
        max_right_edge,
        layout_nodes,
    }
}

fn inspect_layout(doc: &BaseDocument) -> (f32, usize) {
    let mut max_right = 0.0_f32;
    let mut non_zero_nodes = 0_usize;
    let mut stack = vec![(doc.root_node().id, 0.0_f32, f32::INFINITY)];
    while let Some((node_id, parent_x, clip_right)) = stack.pop() {
        let Some(node) = doc.get_node(node_id) else {
            continue;
        };
        let x = parent_x + node.final_layout.location.x;
        let width = node.final_layout.size.width;
        let height = node.final_layout.size.height;
        if width > 0.0 && height > 0.0 {
            non_zero_nodes += 1;
            max_right = max_right.max((x + width).min(clip_right));
        }
        let child_clip_right = if format!("{:?}", node.style.overflow.x) == "Visible" {
            clip_right
        } else {
            clip_right.min(x + width)
        };
        for child_id in &node.children {
            stack.push((*child_id, x, child_clip_right));
        }
    }
    (max_right, non_zero_nodes)
}

fn maybe_save_png(name: &str, outcome: &RenderOutcome) {
    let Some(dir) = env::var_os("HARU_RENDER_OUT_DIR") else {
        return;
    };
    let out_dir = PathBuf::from(dir);
    fs::create_dir_all(&out_dir).expect("render output directory should be created");
    let path = out_dir.join(format!("{name}.png"));
    let file = File::create(&path).expect("PNG file should be created");
    let mut encoder = png::Encoder::new(BufWriter::new(file), outcome.width, outcome.height);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder.write_header().expect("PNG header should write");
    writer
        .write_image_data(&outcome.rgba)
        .expect("PNG pixels should write");
}

fn sample_composer_props(locale: UiLocale, is_working: bool) -> (ComposerVm, LocaleCopy) {
    let copy = LocaleCopy::for_locale(locale);
    let target_label = match locale {
        UiLocale::En => "Xcode · Face.swift — haru",
        UiLocale::Zh => "Xcode · 界面.swift — haru",
        UiLocale::Ja => "Xcode · 画面.swift — haru",
    };
    let draft = if is_working {
        match locale {
            UiLocale::En => "Focus on the spring settling curve",
            UiLocale::Zh => "优先检查弹簧阻尼曲线",
            UiLocale::Ja => "スプリングの減衰を確認して",
        }
    } else {
        ""
    };
    (
        ComposerVm {
            draft: draft.into(),
            ime_preedit: "".into(),
            target_label: target_label.into(),
            vision_mode: if is_working {
                VisionMode::Hd
            } else {
                VisionMode::Auto
            },
            is_working,
            submit_disabled: draft.is_empty(),
            inline_notice: None,
        },
        copy,
    )
}

#[derive(Props, Clone, PartialEq)]
struct FrameProps {
    theme: ThemeMode,
    width: u32,
    height: u32,
    child: Element,
}

fn themed_frame(props: FrameProps) -> Element {
    let css = include_str!("../assets/tailwind.css");
    let root_class = props.theme.root_class();
    let backdrop = match props.theme {
        ThemeMode::Light => "#e9edf2",
        ThemeMode::Dark => "#0f1115",
    };
    let style = format!(
        "width: {}px; height: {}px; background-color: {backdrop}; padding: 16px; display: flex; align-items: flex-start; justify-content: center; box-sizing: border-box;",
        props.width, props.height
    );
    rsx! {
        style { {css} }
        div {
            class: root_class,
            style,
            {props.child}
        }
    }
}

fn avg_rgb(outcome: &RenderOutcome, x0: u32, y0: u32, x1: u32, y1: u32) -> f64 {
    let mut sum = 0.0_f64;
    let mut count = 0_u32;
    for y in y0..y1 {
        for x in x0..x1 {
            let idx = ((y * outcome.width + x) * 4) as usize;
            sum += f64::from(outcome.rgba[idx])
                + f64::from(outcome.rgba[idx + 1])
                + f64::from(outcome.rgba[idx + 2]);
            count += 3;
        }
    }
    if count == 0 {
        0.0
    } else {
        sum / f64::from(count)
    }
}

fn max_channel(outcome: &RenderOutcome, x0: u32, y0: u32, x1: u32, y1: u32) -> u8 {
    let mut peak = 0_u8;
    for y in y0..y1 {
        for x in x0..x1 {
            let idx = ((y * outcome.width + x) * 4) as usize;
            peak = peak
                .max(outcome.rgba[idx])
                .max(outcome.rgba[idx + 1])
                .max(outcome.rgba[idx + 2]);
        }
    }
    peak
}

fn has_pure_black_pixel(outcome: &RenderOutcome) -> bool {
    outcome
        .rgba
        .as_chunks::<4>()
        .0
        .iter()
        .any(|px| px[0] == 0 && px[1] == 0 && px[2] == 0 && px[3] > 240)
}

fn sample_settings_status(locale: UiLocale) -> StatusMenuVm {
    StatusMenuVm {
        mood_label: match locale {
            UiLocale::Zh => "平静".into(),
            UiLocale::En => "Calm".into(),
            UiLocale::Ja => "穏やか".into(),
        },
        pats_today: 4,
        feeds_today: 2,
        reaction_line: Some("purr.".into()),
        agents: vec![
            AgentOptionVm {
                id: "omp".into(),
                name: "OMP".into(),
                active: true,
            },
            AgentOptionVm {
                id: "codex-acp".into(),
                name: "Codex".into(),
                active: false,
            },
        ]
        .into(),
        cache: CacheTelemetryVm {
            hit_rate: Some(0.954),
            below_target: false,
        },
        is_perched: true,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn composer_renders_light_and_dark_across_locales_without_overflow() {
        for (locale, tag) in [
            (UiLocale::En, "en"),
            (UiLocale::Zh, "zh"),
            (UiLocale::Ja, "ja"),
        ] {
            for (theme, theme_tag) in [(ThemeMode::Light, "light"), (ThemeMode::Dark, "dark")] {
                let (vm, copy) = sample_composer_props(locale, theme == ThemeMode::Dark);
                let vdom = VirtualDom::new_with_props(
                    move |()| {
                        rsx! {
                            themed_frame {
                                theme,
                                width: 432,
                                height: 160,
                                child: rsx! {
                                    ComposerBar { vm: vm.clone(), copy: copy.clone() }
                                },
                            }
                        }
                    },
                    (),
                );
                let outcome = render_vdom(vdom, 432, 160, 2, theme);
                assert!(
                    outcome.layout_nodes > 4,
                    "composer must produce layout nodes"
                );
                assert!(
                    outcome.max_right_edge <= 432.5,
                    "composer overflowed horizontally ({}) for {tag}/{theme_tag}",
                    outcome.max_right_edge
                );
                assert!(
                    outcome.non_transparent_pixels > 1_000,
                    "composer should render visible pixels for {tag}/{theme_tag}"
                );
                maybe_save_png(&format!("composer-{tag}-{theme_tag}"), &outcome);
            }
        }
    }

    #[test]
    fn permission_pills_render_numbered_choices_and_selection_hold() {
        for (theme, theme_tag) in [(ThemeMode::Light, "light"), (ThemeMode::Dark, "dark")] {
            let copy = LocaleCopy::for_locale(UiLocale::En);
            let prompt = PermissionPromptVm {
                request_id: 7,
                title: "Run cargo test -p haru-acp?".into(),
                choices: vec![
                    PermissionChoiceVm {
                        option_id: "allow_once".into(),
                        label: "Allow once".into(),
                        is_allow: true,
                    },
                    PermissionChoiceVm {
                        option_id: "allow_always".into(),
                        label: "Always allow".into(),
                        is_allow: true,
                    },
                    PermissionChoiceVm {
                        option_id: "reject".into(),
                        label: "Reject".into(),
                        is_allow: false,
                    },
                ]
                .into(),
                selected_option_id: Some("allow_once".into()),
            };
            let vdom = VirtualDom::new_with_props(
                move |()| {
                    rsx! {
                        themed_frame {
                            theme,
                            width: 432,
                            height: 200,
                            child: rsx! {
                                PermissionPills { prompt: prompt.clone(), copy: copy.clone() }
                            },
                        }
                    }
                },
                (),
            );
            let outcome = render_vdom(vdom, 432, 200, 2, theme);
            assert!(outcome.layout_nodes > 6);
            assert!(outcome.max_right_edge <= 432.5);
            assert!(outcome.non_transparent_pixels > 10_000);
            maybe_save_png(&format!("permission-pills-{theme_tag}"), &outcome);
        }
    }

    #[test]
    fn reply_card_renders_streaming_prose_and_single_line_tool_activity() {
        for (locale, tag) in [(UiLocale::En, "en"), (UiLocale::Zh, "zh")] {
            let copy = LocaleCopy::for_locale(locale);
            let reply = ReplyCardVm {
                text: match locale {
                    UiLocale::En => "The spring solver is now closed-form and unconditionally stable across clamped 50ms steps. Resting frames sleep at zero CPU.".into(),
                    UiLocale::Zh => "弹簧解算器已改为闭式解析解，在 50ms 限幅步长下保持稳定。静止时进入零 CPU 等待。".into(),
                    UiLocale::Ja => "".into(),
                },
                tool_line: Some("Reading crates/haru/src/physics/spring.rs".into()),
                is_streaming: true,
                was_cancelled: false,
            };
            let vdom = VirtualDom::new_with_props(
                move |()| {
                    rsx! {
                        themed_frame {
                            theme: ThemeMode::Light,
                            width: 432,
                            height: 200,
                            child: rsx! {
                                ReplyCard { reply: reply.clone(), copy: copy.clone() }
                            },
                        }
                    }
                },
                (),
            );
            let outcome = render_vdom(vdom, 432, 200, 2, ThemeMode::Light);
            assert!(outcome.layout_nodes > 3);
            assert!(outcome.max_right_edge <= 432.5);
            assert!(outcome.non_transparent_pixels > 10_000);
            maybe_save_png(&format!("reply-card-{tag}-light"), &outcome);
        }
    }

    #[test]
    fn status_menu_renders_healthy_and_low_cache_badges() {
        let cases = [
            (
                "status-menu-en-light",
                UiLocale::En,
                ThemeMode::Light,
                CacheTelemetryVm {
                    hit_rate: Some(0.942),
                    below_target: false,
                },
            ),
            (
                "status-menu-ja-dark-low-cache",
                UiLocale::Ja,
                ThemeMode::Dark,
                CacheTelemetryVm {
                    hit_rate: Some(0.785),
                    below_target: true,
                },
            ),
        ];

        for (name, locale, theme, cache) in cases {
            let copy = LocaleCopy::for_locale(locale);
            let vm = StatusMenuVm {
                mood_label: match locale {
                    UiLocale::En => "Content".into(),
                    UiLocale::Zh => "满足".into(),
                    UiLocale::Ja => "ごきげん".into(),
                },
                pats_today: 12,
                feeds_today: 3,
                reaction_line: None,
                agents: vec![
                    AgentOptionVm {
                        id: "claude".into(),
                        name: "Claude Code".into(),
                        active: true,
                    },
                    AgentOptionVm {
                        id: "codex".into(),
                        name: "Codex".into(),
                        active: false,
                    },
                ]
                .into(),
                cache,
                is_perched: true,
            };
            let vdom = VirtualDom::new_with_props(
                move |()| {
                    rsx! {
                        themed_frame {
                            theme,
                            width: 300,
                            height: 460,
                            child: rsx! {
                                StatusMenu { vm: vm.clone(), copy: copy.clone() }
                            },
                        }
                    }
                },
                (),
            );
            let outcome = render_vdom(vdom, 300, 460, 2, theme);
            assert!(outcome.layout_nodes > 8);
            assert!(outcome.max_right_edge <= 300.5);
            assert!(outcome.non_transparent_pixels > 10_000);
            assert!(
                has_pure_black_pixel(&outcome),
                "status menu should render a pure-black surface for {name}"
            );
            maybe_save_png(name, &outcome);
        }
    }

    #[test]
    fn haru_app_perched_showcase_renders_without_gpu_context() {
        let mut vm = HaruViewModel {
            role: WindowRole::Avatar,
            theme: ThemeMode::Dark,
            copy: LocaleCopy::for_locale(UiLocale::En),
            stage_mode: StageMode::WindowPerch,
            perch_ui: PerchUiState::ComposerOpen,
            composer_open: true,
            bar_morph: 1.0,
            cat_center_x: 220.0,
            bar_center_x: 220.0,
            bar_center_y: 31.0,
            rim_y: 48.0,
            above_rim: true,
            turn_in_flight: true,
            ..HaruViewModel::default()
        };
        vm.composer = sample_composer_props(UiLocale::En, true).0;
        vm.reply = Some(ReplyCardVm {
            text: "Reusing workspace session /repo/haru. Ready for mid-turn steering.".into(),
            tool_line: Some("Inspecting crates/haru/src/ui/composer.rs".into()),
            is_streaming: true,
            was_cancelled: false,
        });
        let vdom = VirtualDom::new_with_props(
            move |()| {
                rsx! {
                    HaruApp {
                        vm: vm.clone(),
                    }
                }
            },
            (),
        );
        let outcome = render_vdom(vdom, 440, 430, 2, ThemeMode::Dark);
        assert!(outcome.layout_nodes > 6);
        assert!(outcome.max_right_edge <= 440.5);
        assert!(outcome.non_transparent_pixels > 10_000);
        maybe_save_png("haru-app-perched-dark", &outcome);
    }

    #[test]
    fn settings_panel_renders_zh_dark_and_en_light_without_overflow() {
        let cases = [
            (
                "settings-panel-zh-dark",
                UiLocale::Zh,
                ThemeMode::Dark,
                NotchPopoverTab::Settings,
                LocalePrefVm::Zh,
            ),
            (
                "settings-panel-en-light",
                UiLocale::En,
                ThemeMode::Light,
                NotchPopoverTab::Status,
                LocalePrefVm::En,
            ),
        ];

        for (name, locale, theme, tab, locale_pref) in cases {
            let copy = LocaleCopy::for_locale(locale);
            let status = sample_settings_status(locale);
            let anim = PanelAnimVm {
                locale_slide: match locale_pref {
                    LocalePrefVm::System => 0.0,
                    LocalePrefVm::Zh => 1.0,
                    LocalePrefVm::En => 2.0,
                    LocalePrefVm::Ja => 3.0,
                },
                ..PanelAnimVm::settled(tab)
            };
            let settings = SettingsVm {
                tab,
                vision_mode: VisionMode::Auto,
                detach_distance_pt: 96.0,
                motion_pref: MotionPrefVm::System,
                locale_pref,
                active_agent_command: Some("omp --mode=acp".into()),
                notice: None,
                avatar_visible: true,
                avatar_perched: true,
                anim,
            };
            let vdom = VirtualDom::new_with_props(
                move |()| {
                    rsx! {
                        themed_frame {
                            theme,
                            width: 360,
                            height: 490,
                            child: rsx! {
                                SettingsPanel {
                                    status: status.clone(),
                                    settings: settings.clone(),
                                    copy: copy.clone(),
                                }
                            },
                        }
                    }
                },
                (),
            );
            let outcome = render_vdom(vdom, 360, 490, 2, theme);
            assert_settings_panel_visuals(&outcome, name, tab);
            maybe_save_png(name, &outcome);
        }
    }

    fn render_settings_transition_frame(anim: PanelAnimVm) -> RenderOutcome {
        let copy = LocaleCopy::for_locale(UiLocale::En);
        let status = sample_settings_status(UiLocale::En);
        let settings = SettingsVm {
            tab: NotchPopoverTab::Settings,
            vision_mode: VisionMode::Auto,
            detach_distance_pt: 96.0,
            motion_pref: MotionPrefVm::System,
            locale_pref: LocalePrefVm::En,
            active_agent_command: Some("omp --mode=acp".into()),
            notice: None,
            avatar_visible: true,
            avatar_perched: true,
            anim,
        };
        let vdom = VirtualDom::new_with_props(
            move |()| {
                rsx! {
                    themed_frame {
                        theme: ThemeMode::Dark,
                        width: 360,
                        height: 490,
                        child: rsx! {
                            SettingsPanel {
                                status: status.clone(),
                                settings: settings.clone(),
                                copy: copy.clone(),
                            }
                        },
                    }
                }
            },
            (),
        );
        render_vdom(vdom, 360, 490, 2, ThemeMode::Dark)
    }

    #[test]
    fn settings_panel_tab_transition_dissolves_outgoing_and_prevents_frame0_flash() {
        let status_body_h = 260.0_f32;
        let settings_body_h = 307.0_f32;

        // Frame 0: destination tab flipped while slide and alphas still sit on Status.
        let frame0 = render_settings_transition_frame(PanelAnimVm {
            tab_slide: 0.0,
            tab_pane_slide: 0.0,
            status_tab_alpha: 1.0,
            settings_tab_alpha: 0.0,
            tab_body_height_px: status_body_h,
            ..PanelAnimVm::settled(NotchPopoverTab::Status)
        });
        assert!(frame0.max_right_edge <= 360.5);
        assert!(has_pure_black_pixel(&frame0));
        let frame0_peak = max_channel(&frame0, 70, 180, 650, 650);
        let frame0_below_card = max_channel(&frame0, 70, 710, 650, 760);
        assert!(
            frame0_peak > 210,
            "frame 0 must keep outgoing Status fully bright (peak={frame0_peak})"
        );
        assert!(
            frame0_below_card < 40,
            "frame 0 must not flash the taller Settings pane (below={frame0_below_card})"
        );

        // Mid-dissolve: both panes softly attenuated and clipped strictly inside the 316px card.
        let mid_slide = 0.35_f32;
        let mid = render_settings_transition_frame(PanelAnimVm {
            tab_slide: 0.55,
            tab_pane_slide: mid_slide,
            status_tab_alpha: 0.22,
            settings_tab_alpha: 0.36,
            tab_body_height_px: mid_slide.mul_add(settings_body_h - status_body_h, status_body_h),
            ..PanelAnimVm::settled(NotchPopoverTab::Settings)
        });
        assert!(mid.max_right_edge <= 360.5);
        let mid_body_peak = max_channel(&mid, 70, 180, 650, 640);
        assert!(
            (45..=175).contains(&mid_body_peak),
            "mid-dissolve glyphs should be visibly attenuated by Vello layer opacity (peak={mid_body_peak})"
        );
        let outside_left_peak = max_channel(&mid, 0, 150, 42, 760);
        let outside_right_peak = max_channel(&mid, 678, 150, 720, 760);
        assert!(
            outside_left_peak < 40 && outside_right_peak < 40,
            "overflow-hidden must clip gliding panes inside the card (left={outside_left_peak}, right={outside_right_peak})"
        );
        maybe_save_png("settings-tab-dissolve-mid", &mid);

        // Late arrival: Settings settles crisp and full-bright near rest.
        let late_slide = 0.88_f32;
        let late = render_settings_transition_frame(PanelAnimVm {
            tab_slide: 0.96,
            tab_pane_slide: late_slide,
            status_tab_alpha: 0.0,
            settings_tab_alpha: 0.94,
            tab_body_height_px: late_slide.mul_add(settings_body_h - status_body_h, status_body_h),
            ..PanelAnimVm::settled(NotchPopoverTab::Settings)
        });
        assert!(late.max_right_edge <= 360.5);
        let late_peak = max_channel(&late, 70, 180, 650, 720);
        assert!(
            late_peak > 190,
            "late arrival Settings glyphs should be bright near rest (peak={late_peak})"
        );
    }

    fn settings_pane_pointer_events(tab: NotchPopoverTab, anim: PanelAnimVm) -> Vec<(f32, bool)> {
        let copy = LocaleCopy::for_locale(UiLocale::En);
        let status = sample_settings_status(UiLocale::En);
        let settings = SettingsVm {
            tab,
            vision_mode: VisionMode::Auto,
            detach_distance_pt: 96.0,
            motion_pref: MotionPrefVm::System,
            locale_pref: LocalePrefVm::En,
            active_agent_command: Some("omp --mode=acp".into()),
            notice: None,
            avatar_visible: true,
            avatar_perched: true,
            anim,
        };
        let doc = build_resolved_doc(
            VirtualDom::new_with_props(
                move |()| {
                    rsx! {
                        themed_frame {
                            theme: ThemeMode::Dark,
                            width: 360,
                            height: 490,
                            child: rsx! {
                                SettingsPanel {
                                    status: status.clone(),
                                    settings: settings.clone(),
                                    copy: copy.clone(),
                                }
                            },
                        }
                    }
                },
                (),
            ),
            360,
            490,
            2,
            ThemeMode::Dark,
        );
        let card_id = find_card_node_id(&doc.inner, 316.0);
        let body_id = doc.inner.get_node(card_id).expect("card").children[2];
        let body = doc.inner.get_node(body_id).expect("body");
        body.children
            .iter()
            .filter_map(|child_id| {
                let child = doc.inner.get_node(*child_id)?;
                let el = child.element_data()?;
                if el.name.local != *"div" {
                    return None;
                }
                let blocked = el
                    .attrs
                    .iter()
                    .find(|a| a.name.local == *"class")
                    .is_some_and(|a| a.value.contains("pointer-events-none"));
                Some((child.final_layout.location.x, blocked))
            })
            .collect()
    }

    #[test]
    fn settings_panel_blocks_ambiguous_clicks_and_clips_reverse_slide() {
        let ambiguous = settings_pane_pointer_events(
            NotchPopoverTab::Settings,
            PanelAnimVm {
                tab_slide: 0.35,
                tab_pane_slide: 0.20,
                status_tab_alpha: 0.30,
                settings_tab_alpha: 0.40,
                tab_body_height_px: 270.0,
                ..PanelAnimVm::settled(NotchPopoverTab::Settings)
            },
        );
        assert_eq!(ambiguous.len(), 2);
        assert!(
            ambiguous.iter().all(|(_, blocked)| *blocked),
            "both panes must ignore pointer events during ambiguous dissolve: {ambiguous:?}"
        );

        let late = settings_pane_pointer_events(
            NotchPopoverTab::Settings,
            PanelAnimVm {
                tab_slide: 0.96,
                tab_pane_slide: 0.88,
                status_tab_alpha: 0.0,
                settings_tab_alpha: 0.94,
                tab_body_height_px: 301.0,
                ..PanelAnimVm::settled(NotchPopoverTab::Settings)
            },
        );
        assert_eq!(late.len(), 1);
        assert!(
            !late[0].1,
            "incoming active pane should accept pointer events once outgoing fades out"
        );

        let copy = LocaleCopy::for_locale(UiLocale::En);
        let status = sample_settings_status(UiLocale::En);
        let settings = SettingsVm {
            tab: NotchPopoverTab::Status,
            vision_mode: VisionMode::Auto,
            detach_distance_pt: 96.0,
            motion_pref: MotionPrefVm::System,
            locale_pref: LocalePrefVm::En,
            active_agent_command: Some("omp --mode=acp".into()),
            notice: None,
            avatar_visible: true,
            avatar_perched: true,
            anim: PanelAnimVm {
                tab_slide: 0.45,
                tab_pane_slide: 0.40,
                status_tab_alpha: 0.38,
                settings_tab_alpha: 0.18,
                tab_body_height_px: 279.0,
                ..PanelAnimVm::settled(NotchPopoverTab::Status)
            },
        };
        let reverse = render_vdom(
            VirtualDom::new_with_props(
                move |()| {
                    rsx! {
                        themed_frame {
                            theme: ThemeMode::Dark,
                            width: 360,
                            height: 490,
                            child: rsx! {
                                SettingsPanel {
                                    status: status.clone(),
                                    settings: settings.clone(),
                                    copy: copy.clone(),
                                }
                            },
                        }
                    }
                },
                (),
            ),
            360,
            490,
            2,
            ThemeMode::Dark,
        );
        assert!(reverse.max_right_edge <= 360.5);
        let outside_left_peak = max_channel(&reverse, 0, 150, 42, 760);
        let outside_right_peak = max_channel(&reverse, 678, 150, 720, 760);
        assert!(
            outside_left_peak < 40 && outside_right_peak < 40,
            "reverse glide must clip strictly inside the card (left={outside_left_peak}, right={outside_right_peak})"
        );
    }

    fn assert_settings_panel_visuals(outcome: &RenderOutcome, name: &str, tab: NotchPopoverTab) {
        assert!(outcome.layout_nodes > 12);
        assert!(
            outcome.max_right_edge <= 360.5,
            "settings panel overflowed horizontally ({}) for {name}",
            outcome.max_right_edge
        );
        assert!(outcome.non_transparent_pixels > 20_000);
        assert!(
            has_pure_black_pixel(outcome),
            "settings panel should render a pure-black surface for {name}"
        );
        // Verify the sliding tab indicator renders inside the active slot (not stuck at slot 0).
        let slot0 = avg_rgb(outcome, 82, 70, 92, 82);
        let slot1 = avg_rgb(outcome, 198, 70, 208, 82);
        if tab == NotchPopoverTab::Settings {
            assert!(
                slot1 > slot0 + 12.0,
                "Settings tab pill should sit on slot 1 (slot0={slot0:.1}, slot1={slot1:.1})"
            );
            assert!(
                max_channel(outcome, 196, 64, 296, 104) > 180,
                "Settings tab CJK label should render bright glyphs for {name}"
            );
        } else {
            assert!(
                slot0 > slot1 + 12.0,
                "Status tab pill should sit on slot 0 (slot0={slot0:.1}, slot1={slot1:.1})"
            );
            assert!(
                max_channel(outcome, 80, 64, 180, 104) > 180,
                "Status tab label should render bright glyphs for {name}"
            );
            assert!(
                max_channel(outcome, 76, 450, 260, 560) > 180,
                "Status tab action labels should align on the left for {name}"
            );
        }
        assert!(
            max_channel(outcome, 76, 180, 260, 320) > 180,
            "panel body --font-sans text should render bright glyphs for {name}"
        );
    }

    fn sample_cat_poses() -> [CatPaintParams; 4] {
        [
            // Notch rest with happy crescent eyes and floating coral heart.
            CatPaintParams {
                cat_center: [90.0, 29.0],
                bridge_anchor: Some([90.0, 20.0]),
                gaze: [0.25, 0.1],
                happy_morph: 0.85,
                heart_progress: 0.45,
                ..CatPaintParams::default()
            },
            // Ferrofluid meniscus bridge pull with strained > < eyes and coral droplet.
            CatPaintParams {
                cat_center: [240.0, 76.0],
                bridge_anchor: Some([240.0, 20.0]),
                gaze: [0.0, 0.5],
                stretch_ratio: 0.65,
                ..CatPaintParams::default()
            },
            // Perched cat hood with ears, white eyes, and orbiting working dot.
            // `cat_center.y` matches `CompanionMachine::collapsed_perch_center_y` (`rim_y - 12.0`).
            CatPaintParams {
                cat_center: [390.0, 46.0],
                bridge_anchor: None,
                gaze: [-0.2, 0.0],
                ear_tilt_rad: 0.1,
                ear_emergence: 1.0,
                rim_y: 58.0,
                above_rim: true,
                perched: true,
                working: true,
                arc_phase: 0.85,
                ..CatPaintParams::default()
            },
            // Morphed 316x34 single-line bar hood.
            CatPaintParams {
                cat_center: [240.0, 148.0],
                bridge_anchor: None,
                bar_morph: 1.0,
                ear_emergence: 1.0,
                rim_y: 165.0,
                above_rim: true,
                perched: true,
                ..CatPaintParams::default()
            },
        ]
    }

    #[test]
    fn vello_cat_scene_renders_all_four_poses() {
        let width = 480_u32;
        let height = 190_u32;
        let scale = 2_u32;
        let px_w = width * scale;
        let px_h = height * scale;

        let mut buffer = vec![0_u8; (px_w * px_h * 4) as usize];
        let mut renderer = VelloCpuImageRenderer::new(px_w, px_h);
        renderer.render(
            |scene| {
                for params in sample_cat_poses() {
                    paint_cat_scene(scene, params, f64::from(scale));
                }
            },
            &mut buffer,
        );

        let non_transparent_pixels = buffer
            .as_chunks::<4>()
            .0
            .iter()
            .filter(|px| px[3] > 8)
            .count();
        let outcome = RenderOutcome {
            width: px_w,
            height: px_h,
            rgba: buffer,
            non_transparent_pixels,
            max_right_edge: 0.0,
            layout_nodes: 0,
        };

        assert_eq!(outcome.rgba[3], 0, "corner pixel must stay transparent");
        assert!(outcome.non_transparent_pixels > 20_000);
        assert!(
            has_matching_pixel(&outcome, 110, 40, 250, 82, |px| {
                px[0] <= 12 && px[1] <= 12 && px[2] <= 15 && px[3] > 240
            }),
            "notch rest pose should contain notch-black pixels"
        );
        assert!(
            has_matching_pixel(&outcome, 440, 110, 520, 190, |px| {
                px[0] > 220 && px[1] < 120 && px[2] < 140 && px[3] > 240
            }),
            "ferrofluid pull pose should contain coral droplet pixels"
        );
        assert!(
            has_matching_pixel(&outcome, 150, 45, 220, 80, |px| {
                px[0] > 235 && px[1] > 235 && px[2] > 235 && px[3] > 240
            }),
            "notch rest pose should contain white eye pixels"
        );
        assert!(
            has_matching_pixel(&outcome, 455, 130, 505, 180, |px| {
                px[0] > 235 && px[1] > 235 && px[2] > 235 && px[3] > 240
            }),
            "ferrofluid droplet should contain white eye pixels"
        );
        assert!(
            has_matching_pixel(&outcome, 750, 70, 810, 108, |px| {
                px[0] > 235 && px[1] > 235 && px[2] > 235 && px[3] > 240
            }),
            "perched cat should contain white eye pixels"
        );
        assert!(
            !has_matching_pixel(&outcome, 760, 62, 790, 64, |px| px[3] > 0),
            "perched hood hairline must stay clipped inside the opaque hood fill"
        );
        assert!(
            has_matching_pixel(&outcome, 180, 270, 230, 320, |px| {
                (18..=28).contains(&px[0])
                    && (19..=29).contains(&px[1])
                    && (23..=33).contains(&px[2])
                    && px[3] > 240
            }),
            "morphed 316x34 bar should span across the left side of the hood"
        );
        maybe_save_png("vello-cat-poses", &outcome);
    }

    #[test]
    fn preserve_scene_keeps_cat_behind_dom_paint() {
        let vdom = VirtualDom::new_with_props(
            |()| {
                rsx! {
                    div {
                        style: "position: relative; width: 320px; height: 160px; background: transparent;",
                        div {
                            style: "position: absolute; left: 20px; top: 96px; width: 280px; height: 48px; background: #1e293b; border-radius: 12px;",
                        }
                    }
                }
            },
            (),
        );
        let width_pt = 320_u32;
        let height_pt = 160_u32;
        let px_w = width_pt * 2;
        let px_h = height_pt * 2;
        let scale = 2.0_f64;
        let mut doc = DioxusDocument::new(
            vdom,
            DocumentConfig {
                font_ctx: Some(shared_font_context()),
                viewport: Some(Viewport::new(px_w, px_h, 2.0_f32, ColorScheme::Dark)),
                ..Default::default()
            },
        );
        doc.initial_build();
        doc.resolve(0.0);

        let params = CatPaintParams {
            cat_center: [160.0, 32.0],
            bridge_anchor: Some([160.0, 32.0]),
            ..CatPaintParams::default()
        };
        let mut rgba = vec![0_u8; (px_w * px_h * 4) as usize];
        let mut renderer = VelloCpuImageRenderer::new(px_w, px_h);
        let paint_guard = PAINT_LOCK.lock().unwrap_or_else(PoisonError::into_inner);
        renderer.render(
            |scene| {
                paint_cat_scene(scene, params, scale);
                let mut wrapped = haru::renderer::PreserveScene(scene);
                blitz_paint::paint_scene(&mut wrapped, &doc.inner, scale, px_w, px_h);
            },
            &mut rgba,
        );
        drop(paint_guard);
        let non_transparent_pixels = rgba
            .as_chunks::<4>()
            .0
            .iter()
            .filter(|px| px[3] > 0)
            .count();
        let outcome = RenderOutcome {
            width: px_w,
            height: px_h,
            rgba,
            non_transparent_pixels,
            max_right_edge: 0.0,
            layout_nodes: 0,
        };
        assert!(
            has_matching_pixel(&outcome, 240, 20, 400, 90, |px| {
                px[0] <= 12 && px[1] <= 12 && px[2] <= 15 && px[3] > 240
            }),
            "notch cat lip must survive blitz_paint::paint_scene via PreserveScene"
        );
        assert!(
            has_matching_pixel(&outcome, 120, 210, 520, 270, |px| {
                (20..=45).contains(&px[0])
                    && (30..=55).contains(&px[1])
                    && (48..=75).contains(&px[2])
                    && px[3] > 240
            }),
            "DOM layer must paint on top after PreserveScene"
        );
    }

    #[test]
    fn vello_docking_morph_and_oblique_pull_render_cleanly() {
        let width = 480_u32;
        let height = 160_u32;
        let scale = 2_u32;
        let px_w = width * scale;
        let px_h = height * scale;

        let poses = [
            // Oblique downward-cone pull staying inside the notch lip root.
            CatPaintParams {
                cat_center: [108.0, 82.0],
                bridge_anchor: Some([90.0, 20.0]),
                gaze: [0.3, 0.6],
                stretch_ratio: 0.72,
                ..CatPaintParams::default()
            },
            // Docking morph start: pure detached coral cat with no hood extruded yet.
            CatPaintParams {
                cat_center: [215.0, 82.0],
                bridge_anchor: None,
                ear_emergence: 1.0,
                rim_y: 112.0,
                above_rim: true,
                perched: true,
                perch_morph: 0.0,
                ..CatPaintParams::default()
            },
            // Docking morph mid-way: hood emerging behind the landing cat.
            CatPaintParams {
                cat_center: [315.0, 96.0],
                bridge_anchor: None,
                ear_emergence: 1.0,
                rim_y: 112.0,
                above_rim: true,
                perched: true,
                perch_morph: 0.5,
                ..CatPaintParams::default()
            },
            // Docking morph settled: full opaque hood above window rim.
            CatPaintParams {
                cat_center: [415.0, 100.0],
                bridge_anchor: None,
                ear_emergence: 1.0,
                rim_y: 112.0,
                above_rim: true,
                perched: true,
                perch_morph: 1.0,
                ..CatPaintParams::default()
            },
        ];

        let mut buffer = vec![0_u8; (px_w * px_h * 4) as usize];
        let mut renderer = VelloCpuImageRenderer::new(px_w, px_h);
        renderer.render(
            |scene| {
                for params in poses {
                    paint_cat_scene(scene, params, f64::from(scale));
                }
            },
            &mut buffer,
        );
        let non_transparent_pixels = buffer
            .as_chunks::<4>()
            .0
            .iter()
            .filter(|px| px[3] > 8)
            .count();
        let outcome = RenderOutcome {
            width: px_w,
            height: px_h,
            rgba: buffer,
            non_transparent_pixels,
            max_right_edge: 0.0,
            layout_nodes: 0,
        };

        assert!(
            has_matching_pixel(&outcome, 195, 145, 240, 190, |px| {
                px[0] > 220 && px[1] < 120 && px[2] < 140 && px[3] > 240
            }),
            "oblique downward pull should draw coral droplet below notch lip"
        );
        assert!(
            !has_matching_pixel(&outcome, 380, 196, 402, 222, |px| px[3] > 0),
            "perch_morph=0.0 must not render the dark hood before landing starts"
        );
        assert!(
            has_matching_pixel(&outcome, 588, 200, 610, 220, |px| {
                (18..=28).contains(&px[0])
                    && (19..=29).contains(&px[1])
                    && (23..=33).contains(&px[2])
                    && px[3] > 240
            }),
            "perch_morph=0.5 should extrude a rising hood behind the landing cat"
        );
        assert!(
            has_matching_pixel(&outcome, 782, 190, 800, 220, |px| {
                (18..=28).contains(&px[0])
                    && (19..=29).contains(&px[1])
                    && (23..=33).contains(&px[2])
                    && px[3] > 240
            }),
            "perch_morph=1.0 should render the full opaque dark hood"
        );
        maybe_save_png("vello-docking-and-oblique", &outcome);
    }

    fn sample_pull_angle_poses() -> [CatPaintParams; 4] {
        [
            // Straight-down pull.
            CatPaintParams {
                cat_center: [70.0, 82.0],
                bridge_anchor: Some([70.0, 20.0]),
                gaze: [0.0, 0.7],
                stretch_ratio: 0.72,
                ..CatPaintParams::default()
            },
            // Pure-right sideways pull.
            CatPaintParams {
                cat_center: [252.0, 32.0],
                bridge_anchor: Some([190.0, 20.0]),
                gaze: [0.7, 0.0],
                stretch_ratio: 0.68,
                ..CatPaintParams::default()
            },
            // Upper-right pull rising above anchor.y beside the notch.
            CatPaintParams {
                cat_center: [402.0, 14.0],
                bridge_anchor: Some([335.0, 20.0]),
                gaze: [0.7, -0.3],
                stretch_ratio: 0.78,
                ..CatPaintParams::default()
            },
            // Diagonal down-left pull.
            CatPaintParams {
                cat_center: [462.0, 74.0],
                bridge_anchor: Some([505.0, 20.0]),
                gaze: [-0.5, 0.6],
                stretch_ratio: 0.72,
                ..CatPaintParams::default()
            },
        ]
    }

    #[test]
    fn vello_2d_pull_angles_keep_notch_black_and_track_cursor() {
        let width = 560_u32;
        let height = 140_u32;
        let scale = 2_u32;
        let px_w = width * scale;
        let px_h = height * scale;

        let poses = sample_pull_angle_poses();

        let mut buffer = vec![0_u8; (px_w * px_h * 4) as usize];
        let mut renderer = VelloCpuImageRenderer::new(px_w, px_h);
        renderer.render(
            |scene| {
                for params in poses {
                    paint_cat_scene(scene, params, f64::from(scale));
                }
            },
            &mut buffer,
        );
        let non_transparent_pixels = buffer
            .as_chunks::<4>()
            .0
            .iter()
            .filter(|px| px[3] > 8)
            .count();
        let outcome = RenderOutcome {
            width: px_w,
            height: px_h,
            rgba: buffer,
            non_transparent_pixels,
            max_right_edge: 0.0,
            layout_nodes: 0,
        };

        let is_coral = |px: &[u8; 4]| px[0] > 180 && px[1] < 130 && px[2] < 150 && px[3] > 200;
        let is_white_eye = |px: &[u8; 4]| px[0] > 235 && px[1] > 235 && px[2] > 235 && px[3] > 220;
        for params in poses {
            let anchor = params.bridge_anchor.expect("notch host anchor");
            #[expect(
                clippy::cast_possible_truncation,
                clippy::cast_sign_loss,
                reason = "fixture coordinates stay strictly positive inside canvas"
            )]
            let (ax0, ay0, ax1, ay1) = (
                ((anchor[0] - 16.0) * 2.0) as u32,
                ((anchor[1] + 2.0) * 2.0) as u32,
                ((anchor[0] + 16.0) * 2.0) as u32,
                ((anchor[1] + 14.0) * 2.0) as u32,
            );
            assert!(
                !has_matching_pixel(&outcome, ax0, ay0, ax1, ay1, is_coral),
                "notch core must stay clean black without coral bleed for center {:?}",
                params.cat_center
            );
            #[expect(
                clippy::cast_possible_truncation,
                clippy::cast_sign_loss,
                reason = "fixture coordinates stay strictly positive inside canvas"
            )]
            let (cx0, cy0, cx1, cy1) = (
                ((params.cat_center[0] - 10.0) * 2.0) as u32,
                ((params.cat_center[1] - 8.0) * 2.0) as u32,
                ((params.cat_center[0] + 10.0) * 2.0) as u32,
                ((params.cat_center[1] + 8.0) * 2.0) as u32,
            );
            assert!(
                has_matching_pixel(&outcome, cx0, cy0, cx1, cy1, is_coral),
                "pulled head must render coral at cursor side {:?}",
                params.cat_center
            );
            assert!(
                has_matching_pixel(&outcome, cx0, cy0, cx1, cy1, is_white_eye),
                "pulled head must show emerging white eyes at cursor side {:?}",
                params.cat_center
            );
        }
        // Upper-right head above anchor.y=20 (40px) must remain unclipped.
        assert!(
            has_matching_pixel(&outcome, 784, 18, 824, 38, is_coral),
            "upper-right droplet must not be guillotined at anchor.y"
        );
        maybe_save_png("vello-2d-pull-angles", &outcome);
    }

    fn find_card_node_id(doc: &BaseDocument, target_width: f32) -> usize {
        let mut stack = vec![doc.root_node().id];
        while let Some(node_id) = stack.pop() {
            let Some(node) = doc.get_node(node_id) else {
                continue;
            };
            if (node.final_layout.size.width - target_width).abs() < 0.5
                && node.final_layout.size.height > 20.0
                && node
                    .element_data()
                    .is_some_and(|el| el.name.local == *"div")
            {
                return node_id;
            }
            for child_id in node.children.iter().rev() {
                stack.push(*child_id);
            }
        }
        panic!("card node with width {target_width}px not found");
    }

    fn direct_button_ys(doc: &BaseDocument, container_id: usize) -> Vec<f32> {
        let container = doc.get_node(container_id).expect("container node");
        container
            .children
            .iter()
            .filter_map(|child_id| {
                let child = doc.get_node(*child_id)?;
                child
                    .element_data()
                    .filter(|el| el.name.local == *"button")
                    .map(|_| child.final_layout.location.y)
            })
            .collect()
    }

    fn find_button_container_with_text(doc: &BaseDocument, needle: &str) -> usize {
        let mut stack = vec![doc.root_node().id];
        while let Some(node_id) = stack.pop() {
            let Some(node) = doc.get_node(node_id) else {
                continue;
            };
            if node
                .element_data()
                .is_some_and(|el| el.name.local == *"div")
            {
                let has_direct_matching_button = node.children.iter().any(|child_id| {
                    doc.get_node(*child_id).is_some_and(|child| {
                        child
                            .element_data()
                            .is_some_and(|el| el.name.local == *"button")
                            && child.text_content().contains(needle)
                    })
                });
                if has_direct_matching_button {
                    return node_id;
                }
            }
            for child_id in &node.children {
                stack.push(*child_id);
            }
        }
        panic!("button container with label {needle:?} not found");
    }

    fn find_attr_value(doc: &BaseDocument, tag: &str, attr_name: &str) -> Option<String> {
        let mut stack = vec![doc.root_node().id];
        while let Some(node_id) = stack.pop() {
            let node = doc.get_node(node_id)?;
            if let Some(el) = node.element_data()
                && el.name.local == *tag
                && let Some(val) = el.attrs.iter().find(|a| a.name.local == *attr_name)
            {
                return Some(val.value.clone());
            }
            for child_id in &node.children {
                stack.push(*child_id);
            }
        }
        None
    }

    #[derive(Clone, Copy)]
    struct PanelCase {
        tag: &'static str,
        tab: NotchPopoverTab,
        avatar_visible: bool,
        reaction_line: Option<&'static str>,
        below_target: bool,
        active_agent_command: Option<&'static str>,
        notice: Option<&'static str>,
        expected_body_h: f32,
    }

    impl PanelCase {
        const fn new(tag: &'static str, tab: NotchPopoverTab, expected_body_h: f32) -> Self {
            Self {
                tag,
                tab,
                avatar_visible: true,
                reaction_line: None,
                below_target: false,
                active_agent_command: Some("omp --mode=acp"),
                notice: None,
                expected_body_h,
            }
        }
    }

    fn assert_action_rows_aligned(action_ys: &[f32], expected_count: usize, context: &str) {
        assert_eq!(
            action_ys.len(),
            expected_count,
            "unexpected action row count ({context})"
        );
        for (idx, y) in action_ys.iter().enumerate() {
            #[expect(
                clippy::cast_possible_truncation,
                reason = "small row offset values fit exactly in f32"
            )]
            let expected = list_row_offset_y(idx) as f32;
            assert!(
                (*y - expected).abs() < 0.01,
                "action row {idx} drifted ({context}, y={y}, expected={expected})"
            );
        }
    }

    fn measure_panel_heights(case: PanelCase) -> (f32, f32, Vec<f32>) {
        let copy = LocaleCopy::for_locale(UiLocale::Zh);
        let mut status = sample_settings_status(UiLocale::Zh);
        status.reaction_line = case.reaction_line.map(Into::into);
        status.cache.below_target = case.below_target;
        let settings = SettingsVm {
            tab: case.tab,
            vision_mode: VisionMode::Auto,
            detach_distance_pt: 96.0,
            motion_pref: MotionPrefVm::System,
            locale_pref: LocalePrefVm::Zh,
            active_agent_command: case.active_agent_command.map(Into::into),
            notice: case.notice.map(Into::into),
            avatar_visible: case.avatar_visible,
            avatar_perched: case.avatar_visible,
            anim: PanelAnimVm::settled(case.tab),
        };
        let quit_label = copy.menu_quit.clone();
        let vdom = VirtualDom::new_with_props(
            move |()| {
                rsx! {
                    themed_frame {
                        theme: ThemeMode::Dark,
                        width: 360,
                        height: 600,
                        child: rsx! {
                            SettingsPanel {
                                status: status.clone(),
                                settings: settings.clone(),
                                copy: copy.clone(),
                            }
                        },
                    }
                }
            },
            (),
        );
        let doc = build_resolved_doc(vdom, 360, 600, 2, ThemeMode::Dark);
        let card_id = find_card_node_id(&doc.inner, 316.0);
        let card = doc.inner.get_node(card_id).expect("panel card");
        let card_h = card.final_layout.size.height;
        let body_id = card.children[2];
        let body_h = doc
            .inner
            .get_node(body_id)
            .expect("panel body")
            .final_layout
            .size
            .height;
        let action_ys = if case.tab == NotchPopoverTab::Status {
            let actions_id = find_button_container_with_text(&doc.inner, &quit_label);
            direct_button_ys(&doc.inner, actions_id)
        } else {
            Vec::new()
        };
        (card_h, body_h, action_ys)
    }

    fn measure_menu_height(
        agent_count: usize,
        is_perched: bool,
        below_target: bool,
        has_reaction: bool,
    ) -> (f32, Vec<f32>) {
        let copy = LocaleCopy::for_locale(UiLocale::Zh);
        let agents: Vec<_> = (0..agent_count)
            .map(|i| AgentOptionVm {
                id: format!("agent-{i}").into(),
                name: format!("Agent {i}").into(),
                active: i == 0,
            })
            .collect();
        let vm = StatusMenuVm {
            mood_label: "平静".into(),
            pats_today: 4,
            feeds_today: 2,
            reaction_line: has_reaction.then(|| "呼噜。".into()),
            agents: agents.into(),
            cache: CacheTelemetryVm {
                hit_rate: Some(if below_target { 0.72 } else { 0.96 }),
                below_target,
            },
            is_perched,
        };
        let quit_label = copy.menu_quit.clone();
        let vdom = VirtualDom::new_with_props(
            move |()| {
                rsx! {
                    themed_frame {
                        theme: ThemeMode::Dark,
                        width: 300,
                        height: 600,
                        child: rsx! {
                            StatusMenu { vm: vm.clone(), copy: copy.clone() }
                        },
                    }
                }
            },
            (),
        );
        let doc = build_resolved_doc(vdom, 300, 600, 2, ThemeMode::Dark);
        let card_id = find_card_node_id(&doc.inner, 224.0);
        let card_h = doc
            .inner
            .get_node(card_id)
            .expect("menu card")
            .final_layout
            .size
            .height;
        if agent_count > 0 {
            let agents_id = find_button_container_with_text(&doc.inner, "Agent 0");
            assert_agent_rows_uncompressed(&doc.inner, agents_id, agent_count, "StatusMenu");
        }
        let actions_id = find_button_container_with_text(&doc.inner, &quit_label);
        let action_ys = direct_button_ys(&doc.inner, actions_id);
        (card_h, action_ys)
    }

    fn assert_agent_rows_uncompressed(
        doc: &BaseDocument,
        container_id: usize,
        expected_count: usize,
        context: &str,
    ) {
        let container = doc.get_node(container_id).expect("agent container");
        let rows: Vec<_> = container
            .children
            .iter()
            .filter_map(|child_id| {
                let child = doc.get_node(*child_id)?;
                child
                    .element_data()
                    .filter(|el| el.name.local == *"button")
                    .map(|_| {
                        (
                            child.final_layout.location.y,
                            child.final_layout.size.height,
                        )
                    })
            })
            .collect();
        assert_eq!(rows.len(), expected_count, "agent row count ({context})");
        for (idx, (y, h)) in rows.iter().enumerate() {
            #[expect(
                clippy::cast_possible_truncation,
                reason = "small row offset values fit exactly in f32"
            )]
            let expected_y = list_row_offset_y(idx) as f32;
            assert!(
                (*h - 28.0).abs() < 0.01 && (*y - expected_y).abs() < 0.01,
                "agent row {idx} compressed or drifted ({context}, y={y}, h={h}, expected_y={expected_y})"
            );
        }
    }

    #[test]
    fn scrollable_agent_rows_keep_28px_height_and_offset() {
        let copy = LocaleCopy::for_locale(UiLocale::Zh);
        let five_agents: Vec<_> = (0..5)
            .map(|i| AgentOptionVm {
                id: format!("agent-{i}").into(),
                name: format!("Agent {i}").into(),
                active: i == 0,
            })
            .collect();
        for tab in [NotchPopoverTab::Status, NotchPopoverTab::Settings] {
            let mut status = sample_settings_status(UiLocale::Zh);
            status.agents = five_agents.clone().into();
            let settings = SettingsVm {
                tab,
                vision_mode: VisionMode::Auto,
                detach_distance_pt: 96.0,
                motion_pref: MotionPrefVm::System,
                locale_pref: LocalePrefVm::Zh,
                active_agent_command: Some("omp --mode=acp".into()),
                notice: None,
                avatar_visible: true,
                avatar_perched: true,
                anim: PanelAnimVm::settled(tab),
            };
            let tab_copy = copy.clone();
            let doc = build_resolved_doc(
                VirtualDom::new_with_props(
                    move |()| {
                        rsx! {
                            themed_frame {
                                theme: ThemeMode::Dark,
                                width: 360,
                                height: 600,
                                child: rsx! {
                                    SettingsPanel {
                                        status: status.clone(),
                                        settings: settings.clone(),
                                        copy: tab_copy.clone(),
                                    }
                                },
                            }
                        }
                    },
                    (),
                ),
                360,
                600,
                2,
                ThemeMode::Dark,
            );
            let agents_id = find_button_container_with_text(&doc.inner, "Agent 0");
            assert_agent_rows_uncompressed(&doc.inner, agents_id, 5, "SettingsPanel");
        }
    }

    #[test]
    fn catalog_empty_agent_states_fit_menu_estimate() {
        for (tag, ui_locale) in [
            ("en", UiLocale::En),
            ("zh", UiLocale::Zh),
            ("ja", UiLocale::Ja),
        ] {
            let catalog = haru_core::lang::Catalog::resolve([tag]);
            let mut loc_copy = LocaleCopy::for_locale(ui_locale);
            loc_copy
                .fields_mut()
                .no_agent_configured
                .clone_from(&catalog.messages.no_agent_configured);
            let vm = StatusMenuVm {
                mood_label: "Calm".into(),
                pats_today: 0,
                feeds_today: 0,
                reaction_line: None,
                agents: Vec::new().into(),
                cache: CacheTelemetryVm {
                    hit_rate: None,
                    below_target: false,
                },
                is_perched: true,
            };
            let doc_menu = build_resolved_doc(
                VirtualDom::new_with_props(
                    move |()| {
                        rsx! {
                            themed_frame {
                                theme: ThemeMode::Dark,
                                width: 300,
                                height: 600,
                                child: rsx! {
                                    StatusMenu { vm: vm.clone(), copy: loc_copy.clone() }
                                },
                            }
                        }
                    },
                    (),
                ),
                300,
                600,
                2,
                ThemeMode::Dark,
            );
            let card_h = doc_menu
                .inner
                .get_node(find_card_node_id(&doc_menu.inner, 224.0))
                .expect("menu card")
                .final_layout
                .size
                .height;
            assert!(
                card_h <= 345.0,
                "wrapped empty-agent menu height should stay within catalog bound ({tag}, card_h={card_h})"
            );
        }
    }

    #[test]
    fn wide_and_mixed_cjk_reply_cards_cap_within_hit_height() {
        let copy = LocaleCopy::for_locale(UiLocale::Zh);
        let texts = [
            "WWWWWWWWWWWWWWWWWWWWWWWWWWWWWW WWWWWWWWWWWWWWWWWWWWWWWWWWWWWW WWWWWWWWWWWWWWWWWWWWWWWWWWWWWW",
            "这是一段包含 WideAsciiIdentifierName 与中文混合换行的较长回复文本，用于校验 ReplyCard 高度上限。",
        ];
        for text in texts {
            let reply = ReplyCardVm {
                text: text.into(),
                tool_line: Some("Reading crates/haru/src/bridge.rs".into()),
                is_streaming: false,
                was_cancelled: true,
            };
            let copy_case = copy.clone();
            let doc = build_resolved_doc(
                VirtualDom::new_with_props(
                    move |()| {
                        rsx! {
                            themed_frame {
                                theme: ThemeMode::Dark,
                                width: 400,
                                height: 300,
                                child: rsx! {
                                    ReplyCard { reply: reply.clone(), copy: copy_case.clone() }
                                },
                            }
                        }
                    },
                    (),
                ),
                400,
                300,
                2,
                ThemeMode::Dark,
            );
            let card_h = doc
                .inner
                .get_node(find_card_node_id(&doc.inner, 320.0))
                .expect("reply card")
                .final_layout
                .size
                .height;
            assert!(
                card_h <= 180.5,
                "ReplyCard must respect max-h-[180px] (card_h={card_h})"
            );
        }
    }

    #[test]
    fn settings_panel_rows_and_heights_have_no_phantom_gaps() {
        let cases = [
            PanelCase {
                avatar_visible: false,
                reaction_line: Some("呼噜。"),
                ..PanelCase::new("status_hidden", NotchPopoverTab::Status, 230.0)
            },
            PanelCase {
                reaction_line: Some("呼噜。"),
                ..PanelCase::new("status_visible", NotchPopoverTab::Status, 260.0)
            },
            PanelCase::new("status_base", NotchPopoverTab::Status, 241.0),
            PanelCase {
                below_target: true,
                ..PanelCase::new("status_cache", NotchPopoverTab::Status, 259.0)
            },
            PanelCase {
                reaction_line: Some("呼噜。"),
                below_target: true,
                ..PanelCase::new("status_both", NotchPopoverTab::Status, 278.0)
            },
            PanelCase {
                active_agent_command: None,
                ..PanelCase::new("settings_nocmd", NotchPopoverTab::Settings, 276.0)
            },
            PanelCase::new("settings_cmd", NotchPopoverTab::Settings, 307.0),
            PanelCase {
                notice: Some("配置已重新加载"),
                ..PanelCase::new("settings_notice", NotchPopoverTab::Settings, 328.0)
            },
        ];
        for case in cases {
            let (card_h, body_h, action_ys) = measure_panel_heights(case);
            if case.tab == NotchPopoverTab::Status {
                let expected_count = 3 + usize::from(case.avatar_visible);
                assert_action_rows_aligned(&action_ys, expected_count, case.tag);
            }
            assert!(
                (body_h - case.expected_body_h).abs() < 0.5,
                "panel {} body height mismatch (got={body_h}, expected={})",
                case.tag,
                case.expected_body_h
            );
            assert!(
                ((card_h - body_h) - 73.0).abs() < 0.5,
                "panel {} chrome height mismatch (got={}, expected=73.0)",
                case.tag,
                card_h - body_h
            );
        }
    }

    #[test]
    fn status_menu_rows_and_heights_have_no_phantom_gaps() {
        for (tag, agent_count, is_perched, below_target, has_reaction, expected_card_h) in [
            ("empty_notch", 0, false, false, false, 263.0_f32),
            ("two_notch", 2, false, false, false, 295.0_f32),
            ("two_perch", 2, true, false, false, 325.0_f32),
            ("two_perch_react", 2, true, false, true, 344.0_f32),
            ("two_perch_cache", 2, true, true, false, 343.0_f32),
            ("two_perch_both", 2, true, true, true, 362.0_f32),
            ("five_perch", 5, true, false, false, 379.0_f32),
        ] {
            let (card_h, action_ys) =
                measure_menu_height(agent_count, is_perched, below_target, has_reaction);
            assert_action_rows_aligned(&action_ys, 5 + usize::from(is_perched), tag);
            assert!(
                (card_h - expected_card_h).abs() < 0.5,
                "menu {tag} card height mismatch (got={card_h}, expected={expected_card_h})"
            );
        }
    }

    #[test]
    fn reply_card_localizes_dismiss_and_avoids_phantom_gaps() {
        let copy = LocaleCopy::for_locale(UiLocale::Zh);
        let reply_plain = ReplyCardVm {
            text: "你好".into(),
            tool_line: None,
            is_streaming: false,
            was_cancelled: false,
        };
        let reply_full = ReplyCardVm {
            text: "你好".into(),
            tool_line: Some("read foo.rs".into()),
            is_streaming: false,
            was_cancelled: true,
        };
        let copy_plain = copy.clone();
        let doc_plain = build_resolved_doc(
            VirtualDom::new_with_props(
                move |()| {
                    rsx! {
                        themed_frame {
                            theme: ThemeMode::Dark,
                            width: 400,
                            height: 200,
                            child: rsx! {
                                ReplyCard { reply: reply_plain.clone(), copy: copy_plain.clone() }
                            },
                        }
                    }
                },
                (),
            ),
            400,
            200,
            2,
            ThemeMode::Dark,
        );
        let aria_label =
            find_attr_value(&doc_plain.inner, "button", "aria-label").expect("dismiss");
        assert_eq!(aria_label, copy.close_label.as_ref());
        let plain_h = doc_plain
            .inner
            .get_node(find_card_node_id(&doc_plain.inner, 320.0))
            .expect("plain reply card")
            .final_layout
            .size
            .height;

        let copy_full = copy;
        let doc_full = build_resolved_doc(
            VirtualDom::new_with_props(
                move |()| {
                    rsx! {
                        themed_frame {
                            theme: ThemeMode::Dark,
                            width: 400,
                            height: 200,
                            child: rsx! {
                                ReplyCard { reply: reply_full.clone(), copy: copy_full.clone() }
                            },
                        }
                    }
                },
                (),
            ),
            400,
            200,
            2,
            ThemeMode::Dark,
        );
        let full_h = doc_full
            .inner
            .get_node(find_card_node_id(&doc_full.inner, 320.0))
            .expect("full reply card")
            .final_layout
            .size
            .height;
        assert!(
            plain_h < 42.0,
            "plain ReplyCard should have no phantom tool/status gaps (plain_h={plain_h:.2})"
        );
        assert!(
            full_h > plain_h + 24.0,
            "ReplyCard with tool line and cancelled footer should grow cleanly (plain={plain_h:.2}, full={full_h:.2})"
        );
    }

    #[test]
    fn status_menu_localizes_vision_and_aligns_below_popover_top() {
        let copy = LocaleCopy::for_locale(UiLocale::Zh);
        let menu_vm = StatusMenuVm {
            mood_label: "平静".into(),
            pats_today: 1,
            feeds_today: 0,
            reaction_line: None,
            agents: Vec::new().into(),
            cache: CacheTelemetryVm {
                hit_rate: None,
                below_target: false,
            },
            is_perched: true,
        };
        let copy_menu = copy.clone();
        let doc_menu = build_resolved_doc(
            VirtualDom::new_with_props(
                move |()| {
                    rsx! {
                        themed_frame {
                            theme: ThemeMode::Dark,
                            width: 300,
                            height: 460,
                            child: rsx! {
                                StatusMenu { vm: menu_vm.clone(), copy: copy_menu.clone() }
                            },
                        }
                    }
                },
                (),
            ),
            300,
            460,
            2,
            ThemeMode::Dark,
        );
        let actions_id = find_button_container_with_text(&doc_menu.inner, &copy.menu_quit);
        let first_action_text = doc_menu
            .inner
            .get_node(actions_id)
            .expect("actions container")
            .children
            .iter()
            .find_map(|id| {
                let node = doc_menu.inner.get_node(*id)?;
                node.element_data()
                    .filter(|el| el.name.local == *"button")
                    .map(|_| node.text_content())
            })
            .expect("vision row");
        assert!(
            first_action_text.contains(copy.settings_vision_label.as_str()),
            "StatusMenu vision row must be localized ({first_action_text:?})"
        );

        let mut app_vm = HaruViewModel {
            role: WindowRole::Avatar,
            theme: ThemeMode::Dark,
            copy: LocaleCopy::for_locale(UiLocale::Zh),
            stage_mode: StageMode::WindowPerch,
            perch_ui: PerchUiState::MenuOpen,
            menu_open: true,
            menu_reveal: 1.0,
            bar_center_x: 172.0,
            bar_center_y: 31.0,
            rim_y: 48.0,
            popover_top_px: Some(56.0),
            above_rim: true,
            ..HaruViewModel::default()
        };
        app_vm.status_menu = sample_settings_status(UiLocale::Zh);
        let doc_app = build_resolved_doc(
            VirtualDom::new_with_props(
                move |()| {
                    rsx! {
                        HaruApp { vm: app_vm.clone() }
                    }
                },
                (),
            ),
            344,
            420,
            2,
            ThemeMode::Dark,
        );
        let menu_card_id = find_card_node_id(&doc_app.inner, 224.0);
        let mut abs_y = 0.0_f32;
        let mut cur = Some(menu_card_id);
        while let Some(id) = cur {
            let node = doc_app.inner.get_node(id).expect("ancestor");
            abs_y += node.final_layout.location.y;
            cur = node.parent;
        }
        assert!(
            (abs_y - 57.0).abs() < 0.5,
            "HaruApp StatusMenu should start at popover_top_px + 1px border wrapper (abs_y={abs_y:.2})"
        );
    }

    fn has_matching_pixel(
        outcome: &RenderOutcome,
        x0: u32,
        y0: u32,
        x1: u32,
        y1: u32,
        predicate: impl Fn(&[u8; 4]) -> bool,
    ) -> bool {
        for y in y0..y1 {
            for x in x0..x1 {
                let idx = ((y * outcome.width + x) * 4) as usize;
                let px = [
                    outcome.rgba[idx],
                    outcome.rgba[idx + 1],
                    outcome.rgba[idx + 2],
                    outcome.rgba[idx + 3],
                ];
                if predicate(&px) {
                    return true;
                }
            }
        }
        false
    }
}
