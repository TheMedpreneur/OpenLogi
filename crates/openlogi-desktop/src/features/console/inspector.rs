//! Right-hand interactive Inspector & Face/Icon Designer for the Loupedeck CT Studio panel.

use std::path::PathBuf;
use std::sync::Arc;

use gpui::{
    App, AppContext as _, BorrowAppContext as _, Context, Entity, FocusHandle, Global, Image,
    ImageFormat, InteractiveElement as _, IntoElement, ObjectFit, ParentElement as _,
    PathPromptOptions, StatefulInteractiveElement as _, Styled, StyledImage as _, Subscription,
    Window, div, img, prelude::FluentBuilder as _, px, rgb,
};
use gpui_kit::component::{
    Icon, IconName, Selectable as _, Sizable as _, WindowExt as _,
    button::{Button, ButtonGroup, ButtonVariants as _},
    dialog::Cancel,
    h_flex,
    input::{InputEvent, InputState},
    scroll::ScrollableElement as _,
    v_flex,
};
use openlogi_console::face_render::{
    BUILTIN_ICONS, CellFaceSpec, icon_svg_body, render_cell_face, render_knob_face,
    render_wheel_face,
};
use openlogi_console::profile::{ConsoleProfile, ConsoleStep, ConsoleStore, WorkspaceDef};

use super::catalog::{
    ActionCategory, BG_SWATCHES, BRIDGE_ACTIONS, BRIDGE_APP_GROUPS, FG_SWATCHES,
    LEFT_ROUND_BUTTONS, OPENLOGI_ACTIONS, RIGHT_ROUND_BUTTONS, icon_display_label,
    icon_matches_query, summarize_step,
};
use super::{ConsolePanel, DialDirection, SelectedControl};
use crate::features::binding_editor::Recording;
use crate::ui::components::{PanelCard, control_button, control_input, save_cancel_footer};
use crate::ui::theme::{self, Palette, SelectableStyle as _, Typography as _};

/// Active keystroke-capture subscriptions for interactive shortcut recording.
struct ShortcutRecordingSession {
    _interceptor: Subscription,
    _focus_out: Subscription,
}

/// UI-only inspector state kept out of `ConsolePanel`'s persisted model.
struct InspectorUiState {
    action_tab: ActionCategory,
    record_focus: FocusHandle,
    recording: Option<ShortcutRecordingSession>,
    record_error: Option<&'static str>,
}

impl Global for InspectorUiState {}

fn ensure_ui_state(cx: &mut Context<ConsolePanel>) {
    if !cx.has_global::<InspectorUiState>() {
        let record_focus = cx.focus_handle();
        cx.set_global(InspectorUiState {
            action_tab: ActionCategory::Shortcut,
            record_focus,
            recording: None,
            record_error: None,
        });
    }
}

/// Live draft state for the native Face & Icon Designer modal dialog.
struct FaceDesignerDraft {
    selected: SelectedControl,
    label: String,
    bg_hex: String,
    fg_hex: String,
    icon: Option<String>,
    preview: Option<Arc<Image>>,
    _search_sub: Subscription,
}

impl FaceDesignerDraft {
    fn new(
        selected: SelectedControl,
        label: String,
        bg_hex: String,
        fg_hex: String,
        icon: Option<String>,
        search_sub: Subscription,
    ) -> Self {
        let mut draft = Self {
            selected,
            label,
            bg_hex,
            fg_hex,
            icon,
            preview: None,
            _search_sub: search_sub,
        };
        draft.refresh_preview();
        draft
    }

    fn refresh_preview(&mut self) {
        let icon_body = self.icon.as_deref().and_then(icon_svg_body);
        let rendered = match self.selected {
            SelectedControl::Cell(_) => render_cell_face(&CellFaceSpec {
                label: &self.label,
                bg_hex: &self.bg_hex,
                fg_hex: &self.fg_hex,
                icon_svg_body: icon_body,
            }),
            SelectedControl::Knob(_) => {
                render_knob_face(&self.label, &self.bg_hex, &self.fg_hex, "-", "+")
            }
            SelectedControl::Wheel => {
                render_wheel_face(&self.label, &self.bg_hex, &self.fg_hex, icon_body)
            }
            SelectedControl::Button(_) => return,
        };
        self.preview = rendered
            .ok()
            .map(|bytes| Arc::new(Image::from_bytes(ImageFormat::Png, bytes)));
    }
}

/// Render the scrollable right-hand inspector for the currently selected CT control.
pub(super) fn render_inspector(
    panel: &ConsolePanel,
    store: &ConsoleStore,
    profile: Option<&ConsoleProfile>,
    ws: &WorkspaceDef,
    pal: Palette,
    cx: &mut Context<ConsolePanel>,
) -> impl IntoElement {
    ensure_ui_state(cx);
    let (action_tab, record_focus, is_recording, record_error) = {
        let ui = cx.global::<InspectorUiState>();
        (
            ui.action_tab,
            ui.record_focus.clone(),
            ui.recording.is_some(),
            ui.record_error,
        )
    };

    let profile_id = profile.map(|p| p.id.as_str()).unwrap_or_default();
    let current_face =
        selected_face_name(panel.selected, ws).and_then(|f| store.face_path(profile_id, f));
    let steps = selected_steps(panel.selected, panel.dial_dir, profile, ws);
    let is_dial = matches!(
        panel.selected,
        SelectedControl::Knob(_) | SelectedControl::Wheel
    );
    let is_round_button = matches!(panel.selected, SelectedControl::Button(_));

    v_flex()
        .w(px(344.))
        .h_full()
        .flex_shrink_0()
        .border_l_1()
        .border_color(pal.border)
        .bg(pal.page)
        .overflow_y_scrollbar()
        .p_4()
        .gap_3()
        .child(render_label_card(panel, pal, cx))
        .when(!is_round_button, |el| {
            el.child(render_face_card(panel, current_face, pal, cx))
        })
        .when(is_dial, |el| {
            el.child(render_dial_switcher(panel.dial_dir, cx))
        })
        .child(render_steps_card(&steps, pal, cx))
        .child(render_add_action_card(
            panel,
            action_tab,
            &record_focus,
            is_recording,
            record_error,
            pal,
            cx,
        ))
}

fn render_label_card(
    panel: &ConsolePanel,
    pal: Palette,
    cx: &mut Context<ConsolePanel>,
) -> impl IntoElement {
    PanelCard::new(
        control_title(panel.selected),
        Icon::new(IconName::Settings),
        v_flex()
            .gap_2p5()
            .child(
                div()
                    .text_caption()
                    .text_color(pal.text_muted)
                    .child("Changes save immediately and push live to Loupedeck CT."),
            )
            .child(
                v_flex()
                    .gap_1()
                    .child(div().text_caption().text_color(pal.text_muted).child("Label"))
                    .child(
                        h_flex()
                            .gap_2()
                            .items_center()
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .child(control_input(&panel.label_input)),
                            )
                            .child(
                                control_button("ct-apply-label")
                                    .primary()
                                    .label("Save")
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.apply_label_from_input(window, cx);
                                    })),
                            ),
                    ),
            ),
    )
}

fn render_face_card(
    panel: &ConsolePanel,
    current_face: Option<PathBuf>,
    pal: Palette,
    cx: &mut Context<ConsolePanel>,
) -> impl IntoElement {
    let has_face = current_face.is_some();
    let icon_summary = panel
        .face_icon
        .as_deref()
        .map_or_else(|| "None".to_string(), icon_display_label);
    let is_wheel = matches!(panel.selected, SelectedControl::Wheel);

    PanelCard::new(
        "Face & Icon",
        Icon::new(IconName::Palette),
        v_flex()
            .gap_2p5()
            .child(
                h_flex()
                    .gap_3()
                    .items_center()
                    .child(
                        div()
                            .size(px(56.))
                            .flex_shrink_0()
                            .rounded(if is_wheel { px(28.) } else { pal.control_radius })
                            .overflow_hidden()
                            .border_1()
                            .border_color(pal.border)
                            .bg(pal.muted)
                            .flex()
                            .items_center()
                            .justify_center()
                            .when_some(current_face, |box_el, path| {
                                box_el.child(img(path).size_full().object_fit(ObjectFit::Cover))
                            })
                            .when(!has_face, |box_el| {
                                box_el.child(
                                    div()
                                        .text_caption()
                                        .text_color(pal.text_muted)
                                        .child("None"),
                                )
                            }),
                    )
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .gap_1()
                            .child(
                                div()
                                    .text_body()
                                    .text_color(pal.text_primary)
                                    .truncate()
                                    .child(format!("Icon: {icon_summary}")),
                            )
                            .child(
                                div()
                                    .text_caption()
                                    .text_color(pal.text_muted)
                                    .truncate()
                                    .child(format!("{} · {}", panel.face_bg_hex, panel.face_fg_hex)),
                            ),
                    ),
            )
            .child(
                h_flex()
                    .flex_wrap()
                    .gap_1p5()
                    .child(
                        control_button("ct-open-face-designer")
                            .primary()
                            .label("Design Face…")
                            .on_click(cx.listener(|this, _, window, cx| {
                                open_face_designer_dialog(this, window, cx);
                            })),
                    )
                    .child(
                        control_button("ct-upload-face-png")
                            .outline()
                            .label("Upload PNG…")
                            .on_click(cx.listener(|_this, _, _window, cx| {
                                prompt_and_upload_face_png(cx.entity(), cx);
                            })),
                    )
                    .when(has_face, |row| {
                        row.child(
                            control_button("ct-clear-face")
                                .ghost()
                                .label("Clear")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.clear_selected_face(cx);
                                })),
                        )
                    }),
            ),
    )
}

fn render_dial_switcher(
    current: DialDirection,
    cx: &mut Context<ConsolePanel>,
) -> impl IntoElement {
    ButtonGroup::new("ct-dial-dir")
        .outline()
        .small()
        .children(
            [
                (DialDirection::Left, "Turn Left"),
                (DialDirection::Right, "Turn Right"),
                (DialDirection::Press, "Press / Tap"),
            ]
            .into_iter()
            .enumerate()
            .map(|(i, (dir, lbl))| {
                let active = current == dir;
                Button::new(("ct-dial-dir-seg", i))
                    .label(lbl)
                    .selected(active)
                    .selected_segment(active, cx)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.dial_dir = dir;
                        cx.notify();
                    }))
            }),
        )
}

fn render_steps_card(
    steps: &[ConsoleStep],
    pal: Palette,
    cx: &mut Context<ConsolePanel>,
) -> impl IntoElement {
    PanelCard::new(
        format!("Actions ({})", steps.len()),
        Icon::new(IconName::LayoutDashboard),
        v_flex()
            .gap_2()
            .when(steps.is_empty(), |col| {
                col.child(
                    div()
                        .p_2p5()
                        .rounded(pal.control_radius)
                        .border_1()
                        .border_color(pal.border)
                        .bg(pal.page)
                        .text_caption()
                        .text_color(pal.text_muted)
                        .child(
                            "No actions assigned yet. Add a shortcut, OpenLogi command, or bridge action below.",
                        ),
                )
            })
            .children(steps.iter().enumerate().map(|(idx, step)| {
                h_flex()
                    .id(("ct-step-row", idx))
                    .px_2p5()
                    .py_1p5()
                    .gap_2()
                    .items_center()
                    .justify_between()
                    .rounded(pal.control_radius)
                    .border_1()
                    .border_color(pal.border)
                    .bg(pal.page)
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_caption()
                            .text_color(pal.text_primary)
                            .child(format!("{}. {}", idx + 1, summarize_step(step))),
                    )
                    .child(
                        Button::new(("ct-step-del", idx))
                            .xsmall()
                            .ghost()
                            .icon(IconName::Close)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.remove_step(idx, cx);
                            })),
                    )
            }))
            .when(!steps.is_empty(), |col| {
                col.child(
                    h_flex().justify_end().child(
                        control_button("ct-clear-steps")
                            .ghost()
                            .label("Clear All")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.clear_selected_steps(cx);
                            })),
                    ),
                )
            }),
    )
}

fn render_add_action_card(
    panel: &ConsolePanel,
    action_tab: ActionCategory,
    record_focus: &FocusHandle,
    is_recording: bool,
    record_error: Option<&'static str>,
    pal: Palette,
    cx: &mut Context<ConsolePanel>,
) -> impl IntoElement {
    let body = match action_tab {
        ActionCategory::Shortcut => {
            render_shortcut_tab(panel, record_focus, is_recording, record_error, pal, cx)
                .into_any_element()
        }
        ActionCategory::OpenLogi => render_openlogi_tab(cx).into_any_element(),
        ActionCategory::Bridges => render_bridges_tab(pal, cx).into_any_element(),
    };

    PanelCard::new(
        "Add Action",
        Icon::new(IconName::Plus),
        v_flex()
            .gap_3()
            .child(
                ButtonGroup::new("ct-action-category")
                    .outline()
                    .small()
                    .children(ActionCategory::ALL.into_iter().enumerate().map(|(i, tab)| {
                        let active = action_tab == tab;
                        Button::new(("ct-action-tab", i))
                            .label(tab.label())
                            .selected(active)
                            .selected_segment(active, cx)
                            .on_click(cx.listener(move |_this, _, _, cx| {
                                cx.update_global::<InspectorUiState, _>(|ui, _| {
                                    ui.action_tab = tab;
                                });
                                cx.notify();
                            }))
                    })),
            )
            .child(body),
    )
}

fn render_shortcut_tab(
    panel: &ConsolePanel,
    record_focus: &FocusHandle,
    is_recording: bool,
    record_error: Option<&'static str>,
    pal: Palette,
    cx: &mut Context<ConsolePanel>,
) -> impl IntoElement {
    v_flex()
        .gap_2()
        .child(
            h_flex()
                .gap_1p5()
                .items_center()
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(control_input(&panel.shortcut_input).cleanable(true)),
                )
                .child(
                    div().track_focus(record_focus).child(
                        control_button("ct-record-shortcut")
                            .outline()
                            .selected(is_recording)
                            .when(is_recording, |btn| {
                                btn.selected_border(true, pal).selected_fill(true)
                            })
                            .label(if is_recording { "Cancel" } else { "Record" })
                            .on_click(cx.listener(|_this, _, window, cx| {
                                toggle_shortcut_recording(window, cx);
                            })),
                    ),
                )
                .child(
                    control_button("ct-add-key-step")
                        .primary()
                        .label("+ Key")
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.add_shortcut_step_from_input(window, cx);
                        })),
                ),
        )
        .when(is_recording, |col| {
            col.child(
                div()
                    .text_caption()
                    .text_color(theme::accent())
                    .child("Press any shortcut combination… (Esc to cancel)"),
            )
        })
        .when_some(record_error, |col, msg| {
            col.child(div().text_caption().text_color(pal.text_danger).child(msg))
        })
        .child(
            h_flex()
                .flex_wrap()
                .gap_1p5()
                .child(
                    control_button("ct-add-text-step")
                        .outline()
                        .label("+ Type Text")
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.add_text_step_from_input(window, cx);
                        })),
                )
                .child(
                    control_button("ct-add-launch-step")
                        .outline()
                        .label("+ Launch Path/URL")
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.add_launch_step_from_input(window, cx);
                        })),
                )
                .child(
                    control_button("ct-add-delay-step")
                        .outline()
                        .label("+ 150ms Delay")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.append_step(ConsoleStep::Delay { ms: 150 }, cx);
                        })),
                ),
        )
}

fn render_openlogi_tab(cx: &mut Context<ConsolePanel>) -> impl IntoElement {
    h_flex().flex_wrap().gap_1p5().children(
        OPENLOGI_ACTIONS.iter().enumerate().map(|(i, (id, label))| {
            let action_id = (*id).to_string();
            control_button(("ct-openlogi-act", i))
                .outline()
                .label(*label)
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.append_step(
                        ConsoleStep::OpenLogi {
                            action: action_id.clone(),
                            param: None,
                        },
                        cx,
                    );
                }))
        }),
    )
}

fn render_bridges_tab(pal: Palette, cx: &mut Context<ConsolePanel>) -> impl IntoElement {
    v_flex()
        .gap_3()
        .children(
            BRIDGE_APP_GROUPS
                .iter()
                .enumerate()
                .map(|(group_idx, (app_id, app_label))| {
                    let actions: Vec<_> = BRIDGE_ACTIONS
                        .iter()
                        .enumerate()
                        .filter(|(_, (app, _, _))| app == app_id)
                        .collect();
                    v_flex()
                        .id(("ct-bridge-group", group_idx))
                        .gap_1p5()
                        .child(
                            div()
                                .text_caption()
                                .text_color(pal.text_muted)
                                .child(*app_label),
                        )
                        .child(h_flex().flex_wrap().gap_1p5().children(
                            actions.into_iter().map(|(i, (app, op, label))| {
                                let app_s = (*app).to_string();
                                let op_s = (*op).to_string();
                                control_button(("ct-bridge-act", i))
                                    .outline()
                                    .label(*label)
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.append_step(
                                            ConsoleStep::Bridge {
                                                app: app_s.clone(),
                                                op: op_s.clone(),
                                                args: serde_json::json!({}),
                                                fallback: Vec::new(),
                                            },
                                            cx,
                                        );
                                    }))
                            }),
                        ))
                }),
        )
}

/// Toggle real interactive keyboard shortcut recording via GPUI's keystroke interceptor.
fn toggle_shortcut_recording(window: &mut Window, cx: &mut Context<ConsolePanel>) {
    ensure_ui_state(cx);
    let already_recording = cx.global::<InspectorUiState>().recording.is_some();
    if already_recording {
        cx.update_global::<InspectorUiState, _>(|ui, _| {
            ui.recording = None;
            ui.record_error = None;
        });
        cx.notify();
        return;
    }

    let focus = cx.global::<InspectorUiState>().record_focus.clone();
    window.focus(&focus, cx);

    let target = window.window_handle();
    let panel = cx.weak_entity();
    let area = focus.clone();

    let interceptor = cx.intercept_keystrokes(move |event, window, cx| {
        if window.window_handle() != target {
            return;
        }
        let recording = if area.contains_focused(window, cx) {
            cx.stop_propagation();
            Recording::from_press(&event.keystroke, window.modifiers())
        } else {
            Recording::Cancelled
        };

        let keystroke = event.keystroke.clone();
        cx.update_global::<InspectorUiState, _>(|ui, _| {
            ui.recording = None;
            ui.record_error = match recording {
                Recording::Chord(_) | Recording::Cancelled => None,
                Recording::ShiftedSymbol => {
                    Some("Shifted symbol cannot be recorded; type it manually.")
                }
                Recording::Unsupported => Some("That key is not supported as a shortcut."),
            };
        });

        if let Recording::Chord(combo) = recording {
            let mods = keystroke.modifiers;
            let rendered = combo.rendered_label();
            let key_label = rendered
                .rsplit('+')
                .next()
                .unwrap_or(&keystroke.key)
                .to_string();
            let _ = panel.update(cx, |this, cx| {
                this.record_shortcut_step(
                    mods.control,
                    mods.alt,
                    mods.shift,
                    mods.platform,
                    key_label,
                    cx,
                );
            });
        } else {
            let _ = panel.update(cx, |_this, cx| cx.notify());
        }
    });

    let focus_out = cx.on_focus_out(&focus, window, |_this, _, _window, cx| {
        cx.update_global::<InspectorUiState, _>(|ui, _| {
            ui.recording = None;
        });
        cx.notify();
    });

    cx.update_global::<InspectorUiState, _>(|ui, _| {
        ui.record_error = None;
        ui.recording = Some(ShortcutRecordingSession {
            _interceptor: interceptor,
            _focus_out: focus_out,
        });
    });
    cx.notify();
}

/// Prompt the user for a local PNG file and apply it to the selected CT control.
fn prompt_and_upload_face_png(panel: Entity<ConsolePanel>, cx: &mut App) {
    let receiver = cx.prompt_for_paths(PathPromptOptions {
        files: true,
        directories: false,
        multiple: false,
        prompt: Some("Select Face PNG".into()),
    });
    cx.spawn(async move |cx| {
        if let Ok(Ok(Some(mut paths))) = receiver.await
            && let Some(path) = paths.pop()
        {
            panel.update(cx, |this, cx| {
                this.upload_face_png(path, cx);
            });
        }
    })
    .detach();
}

/// Open the native modal Face & Icon Designer dialog with live preview, searchable Lucide icons,
/// color swatches, and PNG upload.
fn open_face_designer_dialog(
    panel: &ConsolePanel,
    window: &mut Window,
    cx: &mut Context<ConsolePanel>,
) {
    let panel_entity = cx.entity();
    let label = panel.label_input.read(cx).value().trim().to_string();
    let selected = panel.selected;
    let search_input =
        cx.new(|cx| InputState::new(window, cx).placeholder("Search Lucide icons…"));
    let search_sub = cx.subscribe_in(
        &search_input,
        window,
        |_, _, event: &InputEvent, window, _cx| {
            if matches!(event, InputEvent::Change) {
                window.refresh();
            }
        },
    );
    let draft = cx.new(|_| {
        FaceDesignerDraft::new(
            selected,
            label,
            panel.face_bg_hex.clone(),
            panel.face_fg_hex.clone(),
            panel.face_icon.clone(),
            search_sub,
        )
    });

    window.open_dialog(cx, move |dialog, _window, cx| {
        let pal = theme::palette(cx);
        let query = search_input.read(cx).value().to_string();
        let draft_for_ok = draft.clone();
        let panel_for_ok = panel_entity.clone();

        dialog
            .w(px(520.))
            .title("Face & Icon Designer")
            .child(
                v_flex()
                    .gap_4()
                    .child(render_designer_preview(&draft, &panel_entity, pal, cx))
                    .child(render_designer_swatches(&draft, pal, cx))
                    .child(render_designer_icon_grid(&draft, &search_input, &query, pal, cx)),
            )
            .footer(save_cancel_footer())
            .on_ok(move |_, window, cx| {
                let (background, foreground, icon) = {
                    let d = draft_for_ok.read(cx);
                    (d.bg_hex.clone(), d.fg_hex.clone(), d.icon.clone())
                };
                panel_for_ok.update(cx, |this, cx| {
                    this.face_bg_hex = background;
                    this.face_fg_hex = foreground;
                    this.face_icon = icon;
                    this.render_and_apply_face(window, cx);
                });
                true
            })
    });
}

fn render_designer_preview(
    draft: &Entity<FaceDesignerDraft>,
    panel_entity: &Entity<ConsolePanel>,
    pal: Palette,
    cx: &App,
) -> impl IntoElement {
    let d = draft.read(cx);
    let (preview_w, preview_h, preview_radius) = match d.selected {
        SelectedControl::Knob(_) => (px(64.), px(96.), pal.control_radius),
        SelectedControl::Wheel => (px(96.), px(96.), px(48.)),
        SelectedControl::Cell(_) | SelectedControl::Button(_) => {
            (px(84.), px(84.), pal.control_radius)
        }
    };
    let icon_name = d
        .icon
        .as_deref()
        .map_or_else(|| "None".to_string(), icon_display_label);
    let summary = format!("Icon: {icon_name} · {} / {}", d.bg_hex, d.fg_hex);
    let title = if d.label.is_empty() {
        "Live Tile Preview".to_string()
    } else {
        d.label.clone()
    };
    let preview = d.preview.clone();
    let panel_for_upload = panel_entity.clone();

    h_flex()
        .gap_4()
        .items_center()
        .p_3()
        .rounded(pal.card_radius)
        .border_1()
        .border_color(pal.border)
        .bg(pal.panel)
        .child(
            div()
                .w(preview_w)
                .h(preview_h)
                .flex_shrink_0()
                .rounded(preview_radius)
                .overflow_hidden()
                .border_1()
                .border_color(pal.border)
                .bg(pal.muted)
                .flex()
                .items_center()
                .justify_center()
                .when_some(preview, |box_el, image| {
                    box_el.child(img(image).size_full().object_fit(ObjectFit::Cover))
                }),
        )
        .child(
            v_flex()
                .flex_1()
                .min_w_0()
                .gap_1p5()
                .child(
                    div()
                        .text_subheading()
                        .text_color(pal.text_primary)
                        .truncate()
                        .child(title),
                )
                .child(div().text_caption().text_color(pal.text_muted).child(summary))
                .child(
                    h_flex().pt_1().child(
                        control_button("ct-dialog-upload-png")
                            .outline()
                            .label("Upload PNG…")
                            .on_click(move |_, window, cx| {
                                prompt_and_upload_face_png(panel_for_upload.clone(), cx);
                                window.dispatch_action(Box::new(Cancel), cx);
                            }),
                    ),
                ),
        )
}

fn render_designer_swatches(
    draft: &Entity<FaceDesignerDraft>,
    pal: Palette,
    cx: &App,
) -> impl IntoElement {
    let accent_color = theme::accent();
    let (selected_background, selected_foreground) = {
        let d = draft.read(cx);
        (d.bg_hex.clone(), d.fg_hex.clone())
    };
    let bg_draft = draft.clone();
    let fg_draft = draft.clone();

    h_flex()
        .gap_4()
        .items_start()
        .child(
            v_flex()
                .flex_1()
                .gap_1p5()
                .child(
                    div()
                        .text_caption()
                        .text_color(pal.text_muted)
                        .child("Background Color"),
                )
                .child(h_flex().flex_wrap().gap_1p5().children(
                    BG_SWATCHES.iter().enumerate().map(|(i, (hex, color_u32))| {
                        let active = selected_background == *hex;
                        let hex_owned = (*hex).to_string();
                        let target_draft = bg_draft.clone();
                        div()
                            .id(("ct-dlg-bg-swatch", i))
                            .size(px(24.))
                            .rounded(px(6.))
                            .cursor_pointer()
                            .bg(rgb(*color_u32))
                            .border_2()
                            .border_color(if active { accent_color } else { pal.border })
                            .on_click(move |_, window, cx| {
                                target_draft.update(cx, |d, cx| {
                                    d.bg_hex.clone_from(&hex_owned);
                                    d.refresh_preview();
                                    cx.notify();
                                });
                                window.refresh();
                            })
                    }),
                )),
        )
        .child(
            v_flex()
                .flex_1()
                .gap_1p5()
                .child(
                    div()
                        .text_caption()
                        .text_color(pal.text_muted)
                        .child("Icon & Text Color"),
                )
                .child(h_flex().flex_wrap().gap_1p5().children(
                    FG_SWATCHES.iter().enumerate().map(|(i, (hex, color_u32))| {
                        let active = selected_foreground == *hex;
                        let hex_owned = (*hex).to_string();
                        let target_draft = fg_draft.clone();
                        div()
                            .id(("ct-dlg-fg-swatch", i))
                            .size(px(24.))
                            .rounded(px(6.))
                            .cursor_pointer()
                            .bg(rgb(*color_u32))
                            .border_2()
                            .border_color(if active { accent_color } else { pal.border })
                            .on_click(move |_, window, cx| {
                                target_draft.update(cx, |d, cx| {
                                    d.fg_hex.clone_from(&hex_owned);
                                    d.refresh_preview();
                                    cx.notify();
                                });
                                window.refresh();
                            })
                    }),
                )),
        )
}

fn render_designer_icon_grid(
    draft: &Entity<FaceDesignerDraft>,
    search_input: &Entity<InputState>,
    query: &str,
    pal: Palette,
    cx: &App,
) -> impl IntoElement {
    let active_icon = draft.read(cx).icon.clone();
    let filtered_icons: Vec<(usize, &'static str)> = BUILTIN_ICONS
        .iter()
        .enumerate()
        .filter(|(_, (name, _))| icon_matches_query(name, query))
        .map(|(i, (name, _))| (i, *name))
        .collect();
    let draft_for_none = draft.clone();
    let draft_for_icons = draft.clone();

    v_flex()
        .gap_2()
        .child(
            h_flex()
                .items_center()
                .justify_between()
                .child(
                    div()
                        .text_caption()
                        .text_color(pal.text_muted)
                        .child(format!("Lucide Icons ({})", filtered_icons.len())),
                )
                .child(
                    Button::new("ct-dlg-icon-none")
                        .xsmall()
                        .ghost()
                        .selected(active_icon.is_none())
                        .label("No Icon")
                        .on_click(move |_, window, cx| {
                            draft_for_none.update(cx, |d, cx| {
                                d.icon = None;
                                d.refresh_preview();
                                cx.notify();
                            });
                            window.refresh();
                        }),
                ),
        )
        .child(control_input(search_input).cleanable(true))
        .child(
            div()
                .h(px(210.))
                .rounded(pal.control_radius)
                .border_1()
                .border_color(pal.border)
                .bg(pal.page)
                .p_2()
                .overflow_y_scrollbar()
                .child(
                    h_flex()
                        .flex_wrap()
                        .gap_1p5()
                        .when(filtered_icons.is_empty(), |row| {
                            row.child(
                                div()
                                    .p_2()
                                    .text_caption()
                                    .text_color(pal.text_muted)
                                    .child("No matching icons."),
                            )
                        })
                        .children(filtered_icons.into_iter().map(|(i, name)| {
                            let selected = active_icon.as_deref() == Some(name);
                            let name_owned = name.to_string();
                            let target_draft = draft_for_icons.clone();
                            control_button(("ct-dlg-icon", i))
                                .outline()
                                .selected(selected)
                                .when(selected, |btn| {
                                    btn.selected_border(true, pal).selected_fill(true)
                                })
                                .label(icon_display_label(name))
                                .on_click(move |_, window, cx| {
                                    target_draft.update(cx, |d, cx| {
                                        d.icon = Some(name_owned.clone());
                                        d.refresh_preview();
                                        cx.notify();
                                    });
                                    window.refresh();
                                })
                        })),
                ),
        )
}

fn control_title(sel: SelectedControl) -> String {
    match sel {
        SelectedControl::Cell(i) => format!("Touch Cell #{}", i + 1),
        SelectedControl::Knob(i) => format!("Rotary Knob #{}", i + 1),
        SelectedControl::Wheel => "Circular Touch Wheel".to_string(),
        SelectedControl::Button(code) => {
            let name = LEFT_ROUND_BUTTONS
                .iter()
                .chain(RIGHT_ROUND_BUTTONS.iter())
                .find(|(c, _, _)| *c == code)
                .map_or("Button", |(_, _, n)| *n);
            format!("Round Button: {name} (0x{code:02X})")
        }
    }
}

fn selected_face_name(sel: SelectedControl, ws: &WorkspaceDef) -> Option<&str> {
    match sel {
        SelectedControl::Cell(i) => ws.cells.get(i).and_then(|c| c.face.as_deref()),
        SelectedControl::Knob(i) => ws.knobs.get(i).and_then(|k| k.face.as_deref()),
        SelectedControl::Wheel => ws.wheel.face.as_deref(),
        SelectedControl::Button(_) => None,
    }
}

fn selected_steps<'a>(
    sel: SelectedControl,
    dir: DialDirection,
    profile: Option<&'a ConsoleProfile>,
    ws: &'a WorkspaceDef,
) -> Vec<ConsoleStep> {
    match sel {
        SelectedControl::Cell(i) => ws.cells.get(i).map(|c| c.steps.clone()).unwrap_or_default(),
        SelectedControl::Knob(i) => ws
            .knobs
            .get(i)
            .map(|k| match dir {
                DialDirection::Left => k.left.clone(),
                DialDirection::Right => k.right.clone(),
                DialDirection::Press => k.press.clone(),
            })
            .unwrap_or_default(),
        SelectedControl::Wheel => match dir {
            DialDirection::Left => ws.wheel.left.clone(),
            DialDirection::Right => ws.wheel.right.clone(),
            DialDirection::Press => ws.wheel.press.clone(),
        },
        SelectedControl::Button(code) => {
            let key = code.to_string();
            ws.buttons
                .get(&key)
                .or_else(|| profile.and_then(|p| p.buttons.get(&key)))
                .map(|b| b.steps.clone())
                .unwrap_or_default()
        }
    }
}
