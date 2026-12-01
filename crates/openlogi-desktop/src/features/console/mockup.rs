//! Realistic Loupedeck CT hardware mockup in native GPUI.
//!
//! Renders actual `faces/*.png` images on the 3×4 LCD touch grid, 6 side-strip knob tiles,
//! and circular Touch Wheel, plus metallic knobs, 8 RGB page buttons, and 12 round buttons.
//! Supports native GPUI drag-and-drop between touch cells and right-click context menus.

use std::path::PathBuf;

use gpui::{
    AppContext as _, BoxShadow, Context, Entity, Hsla, InteractiveElement as _, IntoElement,
    ObjectFit, ParentElement as _, Render, StatefulInteractiveElement as _, Styled,
    StyledImage as _, Window, div, img, point, prelude::FluentBuilder as _, px, rgb, rgba,
};
use gpui_kit::component::{
    ActiveTheme as _, h_flex,
    menu::{ContextMenuExt as _, PopupMenu, PopupMenuItem},
    v_flex,
};
use openlogi_console::profile::{ConsoleProfile, ConsoleStore, WorkspaceDef};
use openlogi_ipc::ConsoleInputEvent;

use crate::ui::theme::{self, FocusRingStyle as _, Palette};

use super::catalog::{LEFT_ROUND_BUTTONS, RIGHT_ROUND_BUTTONS};
use super::{ConsolePanel, SelectedControl};

/// Drag payload for swapping two touch cells on the 3×4 Loupedeck CT LCD grid.
#[derive(Clone)]
struct DragCell {
    index: usize,
    label: String,
    face_path: Option<PathBuf>,
    accent: Hsla,
}

impl Render for DragCell {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        let has_face = self.face_path.is_some();
        div()
            .size(px(74.))
            .rounded(px(7.))
            .overflow_hidden()
            .bg(rgb(0x0012_1620))
            .border_2()
            .border_color(self.accent)
            .opacity(0.88)
            .shadow_lg()
            .flex()
            .items_center()
            .justify_center()
            .when_some(self.face_path.clone(), |el, path| {
                el.child(img(path).size_full().object_fit(ObjectFit::Cover))
            })
            .when(!has_face, |el| {
                el.px_1().child(
                    div()
                        .text_xs()
                        .text_center()
                        .text_color(rgb(0x00e2_e8f5))
                        .child(self.label.clone()),
                )
            })
    }
}

/// Shared theme tokens resolved once per mockup render.
#[derive(Clone, Copy)]
struct MockupTheme {
    pal: Palette,
    accent: Hsla,
    accent_hover: Hsla,
    hit_color: Hsla,
    swap_color: Hsla,
    override_color: Hsla,
    is_light: bool,
}

impl MockupTheme {
    fn resolve(cx: &Context<ConsolePanel>) -> Self {
        let pal = theme::palette(cx);
        let t = cx.theme();
        Self {
            pal,
            accent: t.accent,
            accent_hover: pal.ring,
            hit_color: rgb(theme::STATUS_CONNECTED).into(),
            swap_color: rgb(theme::STATUS_CONNECTING).into(),
            override_color: t.info,
            is_light: pal.page.l > 0.5,
        }
    }
}

/// Render the full interactive Loupedeck CT hardware deck.
#[expect(
    clippy::too_many_arguments,
    reason = "mockup renders directly from the active profile, workspace, selection, and live hit state"
)]
pub(super) fn render_ct_mockup(
    store: &ConsoleStore,
    profile: Option<&ConsoleProfile>,
    ws: &WorkspaceDef,
    ws_idx: usize,
    ws_count: usize,
    selected: SelectedControl,
    swap_source_cell: Option<usize>,
    last_input: Option<&ConsoleInputEvent>,
    connected: bool,
    cx: &mut Context<ConsolePanel>,
) -> impl IntoElement {
    let mt = MockupTheme::resolve(cx);
    let view = cx.entity();
    let profile_id = profile.map_or("", |p| p.id.as_str());

    let left_knobs = render_knob_column(0..3, true, store, profile_id, ws, selected, last_input, &mt, cx);
    let right_knobs = render_knob_column(3..6, false, store, profile_id, ws, selected, last_input, &mt, cx);
    let touch_grid = render_touch_grid(store, profile_id, ws, selected, swap_source_cell, last_input, &mt, &view, cx);
    let page_row = render_page_row(ws_idx, ws_count, &mt, cx);
    let touch_wheel = render_touch_wheel(store, profile_id, ws, selected, last_input, &mt, cx);
    let (chassis_border, chassis_shadow) = chassis_chrome(mt.is_light, connected);

    // Full Loupedeck CT hardware deck chassis (dark brushed aluminum, responsive width)
    v_flex()
        .w_full()
        .max_w(px(690.))
        .p(px(16.))
        .gap(px(12.))
        .rounded(px(20.))
        .bg(rgb(0x001b_1e25))
        .border_1()
        .border_color(chassis_border)
        .shadow(vec![BoxShadow {
            color: chassis_shadow.into(),
            offset: point(px(0.), px(12.)),
            blur_radius: px(28.),
            spread_radius: px(0.),
            inset: false,
        }])
        .child(
            h_flex()
                .w_full()
                .items_center()
                .justify_between()
                .gap(px(10.))
                .child(left_knobs)
                .child(touch_grid)
                .child(right_knobs),
        )
        .child(page_row)
        .child(
            h_flex()
                .w_full()
                .items_center()
                .justify_between()
                .px(px(16.))
                .gap(px(12.))
                .child(render_round_cluster(LEFT_ROUND_BUTTONS, ws, selected, last_input, &mt, cx))
                .child(touch_wheel)
                .child(render_round_cluster(RIGHT_ROUND_BUTTONS, ws, selected, last_input, &mt, cx)),
        )
}

fn chassis_chrome(is_light: bool, connected: bool) -> (gpui::Rgba, gpui::Rgba) {
    let border = if connected {
        if is_light { rgb(0x0032_3949) } else { rgb(0x0041_4a5e) }
    } else if is_light {
        rgb(0x0028_2d39)
    } else {
        rgb(0x002f_3544)
    };
    let shadow = if is_light { rgba(0x0000_0030) } else { rgba(0x0000_0077) };
    (border, shadow)
}

#[expect(
    clippy::too_many_arguments,
    reason = "knob column helper borrows workspace, hit state, and mockup theme directly"
)]
fn render_knob_column(
    indices: std::ops::Range<usize>,
    knob_first: bool,
    store: &ConsoleStore,
    profile_id: &str,
    ws: &WorkspaceDef,
    selected: SelectedControl,
    last_input: Option<&ConsoleInputEvent>,
    mt: &MockupTheme,
    cx: &mut Context<ConsolePanel>,
) -> gpui::Div {
    let pal = mt.pal;
    v_flex().flex_none().gap(px(10.)).children(indices.map(|k| {
        let is_sel = selected == SelectedControl::Knob(k);
        let is_hit = last_input.is_some_and(|e| e.kind == "knob" && e.index == k);
        let knob_def = ws.knobs.get(k);
        let label = knob_def
            .map(|d| d.label.as_str())
            .filter(|s| !s.is_empty())
            .map_or_else(|| format!("Knob {}", k + 1), str::to_string);
        let face_path = knob_def
            .and_then(|d| d.face.as_deref())
            .and_then(|f| store.face_path(profile_id, f));

        let knob = metallic_knob(is_sel, is_hit, k + 1, mt.accent, mt.hit_color);
        let strip = strip_tile(face_path, &label, is_sel, is_hit, mt.accent, mt.hit_color);

        let row = h_flex()
            .id(("ct-knob-row", k))
            .items_center()
            .gap(px(8.))
            .rounded(px(8.))
            .cursor_pointer()
            .focus_visible(move |s| s.focus_ring(pal))
            .on_click(cx.listener(move |this, _, window, cx| {
                this.select_control(SelectedControl::Knob(k), window, cx);
            }));

        if knob_first {
            row.child(knob).child(strip)
        } else {
            row.child(strip).child(knob)
        }
    }))
}

#[expect(
    clippy::too_many_arguments,
    reason = "touch grid helper borrows workspace, hit state, drag/drop context, and mockup theme"
)]
fn render_touch_grid(
    store: &ConsoleStore,
    profile_id: &str,
    ws: &WorkspaceDef,
    selected: SelectedControl,
    swap_source_cell: Option<usize>,
    last_input: Option<&ConsoleInputEvent>,
    mt: &MockupTheme,
    view: &Entity<ConsolePanel>,
    cx: &mut Context<ConsolePanel>,
) -> gpui::Div {
    div()
        .flex_1()
        .min_w_0()
        .p(px(8.))
        .rounded(px(10.))
        .bg(rgb(0x0005_0608))
        .border_2()
        .border_color(rgb(0x0023_2732))
        .child(v_flex().w_full().gap(px(6.)).children((0..3usize).map(|row| {
            h_flex().w_full().gap(px(6.)).children((0..4usize).map(|col| {
                let idx = row * 4 + col;
                render_touch_cell(
                    idx,
                    store,
                    profile_id,
                    ws,
                    selected,
                    swap_source_cell,
                    last_input,
                    mt,
                    view,
                    cx,
                )
            }))
        })))
}

#[expect(
    clippy::too_many_arguments,
    reason = "touch cell renders selection, drag-and-drop swap, and right-click context menu"
)]
fn render_touch_cell(
    idx: usize,
    store: &ConsoleStore,
    profile_id: &str,
    ws: &WorkspaceDef,
    selected: SelectedControl,
    swap_source_cell: Option<usize>,
    last_input: Option<&ConsoleInputEvent>,
    mt: &MockupTheme,
    view: &Entity<ConsolePanel>,
    cx: &mut Context<ConsolePanel>,
) -> gpui::Div {
    let pal = mt.pal;
    let accent = mt.accent;
    let accent_hover = mt.accent_hover;
    let cell = ws.cells.get(idx);
    let is_sel = selected == SelectedControl::Cell(idx);
    let is_swap = swap_source_cell == Some(idx);
    let is_hit = last_input.is_some_and(|e| e.kind == "cell" && e.index == idx);
    let label = cell
        .map(|c| c.label.as_str())
        .filter(|s| !s.is_empty())
        .map_or_else(|| format!("Cell {}", idx + 1), str::to_string);
    let face_path = cell
        .and_then(|c| c.face.as_deref())
        .and_then(|f| store.face_path(profile_id, f));
    let has_face = face_path.is_some();
    let drag_payload = DragCell {
        index: idx,
        label: label.clone(),
        face_path: face_path.clone(),
        accent,
    };
    let cell_border: Hsla = if is_swap {
        mt.swap_color
    } else if is_hit {
        mt.hit_color
    } else if is_sel {
        accent
    } else {
        rgb(0x0025_2b38).into()
    };

    let cell_tile = div()
        .id(("ct-cell", idx))
        .size_full()
        .rounded(px(7.))
        .overflow_hidden()
        .cursor_pointer()
        .bg(rgb(0x0012_1620))
        .border_2()
        .border_color(cell_border)
        .hover(move |s| s.border_color(accent_hover))
        .focus_visible(move |s| s.focus_ring(pal))
        .flex()
        .items_center()
        .justify_center()
        .on_click(cx.listener(move |this, _, window, cx| {
            this.on_cell_clicked(idx, window, cx);
        }))
        .on_drag(drag_payload, |dragged, _, _, cx| {
            cx.new(|_| dragged.clone())
        })
        .drag_over::<DragCell>(move |style, _, _, _| {
            style.border_color(accent).bg(accent.opacity(0.22))
        })
        .on_drop(cx.listener(move |this, dragged: &DragCell, _, cx| {
            if dragged.index != idx {
                this.swap_cells(dragged.index, idx, cx);
            }
        }))
        .when_some(face_path, |el, path| {
            el.child(img(path).size_full().object_fit(ObjectFit::Cover))
        })
        .when(!has_face, |el| {
            el.px_1().child(
                div()
                    .text_xs()
                    .text_center()
                    .text_color(rgb(0x00c8_d2e6))
                    .child(label),
            )
        })
        .context_menu(cell_context_menu(idx, view.clone()));

    div()
        .flex_1()
        .min_w(px(52.))
        .h(px(76.))
        .child(cell_tile)
}

fn cell_context_menu(
    idx: usize,
    view: Entity<ConsolePanel>,
) -> impl Fn(PopupMenu, &mut Window, &mut Context<PopupMenu>) -> PopupMenu + 'static {
    move |menu, _window, _cx| {
        let view_face = view.clone();
        let view_actions = view.clone();
        let view_dup = view.clone();
        menu.item(
            PopupMenuItem::new("Clear Face").on_click(move |_, _window, cx| {
                view_face.update(cx, |this, cx| this.clear_cell(idx, true, false, cx));
            }),
        )
        .item(
            PopupMenuItem::new("Clear Actions").on_click(move |_, _window, cx| {
                view_actions.update(cx, |this, cx| this.clear_cell(idx, false, true, cx));
            }),
        )
        .item(PopupMenuItem::separator())
        .item(
            PopupMenuItem::new("Duplicate to Next Empty Cell").on_click(move |_, _window, cx| {
                view_dup.update(cx, |this, cx| this.duplicate_cell_to_next_empty(idx, cx));
            }),
        )
    }
}

fn render_page_row(
    ws_idx: usize,
    ws_count: usize,
    mt: &MockupTheme,
    cx: &mut Context<ConsolePanel>,
) -> gpui::Div {
    let pal = mt.pal;
    let accent_hover = mt.accent_hover;
    h_flex()
        .w_full()
        .max_w(px(460.))
        .mx_auto()
        .justify_between()
        .px(px(6.))
        .py(px(4.))
        .children((0..8usize).map(|p| {
            let is_active = p == ws_idx;
            let has_ws = p < ws_count;
            let border: Hsla = if is_active {
                rgb(0x00ff_ffff).into()
            } else if has_ws {
                mt.accent
            } else {
                rgb(0x0030_3644).into()
            };
            div()
                .id(("ct-page-btn", p))
                .size(px(28.))
                .rounded_full()
                .cursor_pointer()
                .flex()
                .items_center()
                .justify_center()
                .text_xs()
                .bg(if is_active {
                    rgb(0x00e9_eefc)
                } else {
                    rgb(0x0018_1b22)
                })
                .border_2()
                .border_color(border)
                .hover(move |s| s.border_color(accent_hover))
                .focus_visible(move |s| s.focus_ring(pal))
                .text_color(if is_active {
                    rgb(0x000d_1017)
                } else if has_ws {
                    rgb(0x00b8_c8e8)
                } else {
                    rgb(0x005d_6577)
                })
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.select_workspace(p, window, cx);
                }))
                .child(format!("{}", p + 1))
        }))
}

fn render_round_cluster(
    buttons: &'static [(u8, &'static str, &'static str)],
    ws: &WorkspaceDef,
    selected: SelectedControl,
    last_input: Option<&ConsoleInputEvent>,
    mt: &MockupTheme,
    cx: &mut Context<ConsolePanel>,
) -> gpui::Div {
    let pal = mt.pal;
    let accent_hover = mt.accent_hover;
    v_flex()
        .flex_none()
        .gap(px(8.))
        .children((0..3usize).map(|row| {
            h_flex().gap(px(8.)).children((0..2usize).map(|col| {
                let (code, glyph, _name) = buttons[row * 2 + col];
                let is_sel = selected == SelectedControl::Button(code);
                let is_hit = last_input
                    .is_some_and(|e| e.kind == "button" && e.index == usize::from(code));
                let key_id = code.to_string();
                let is_ws_override = ws.buttons.contains_key(&key_id);
                let border: Hsla = if is_hit {
                    mt.hit_color
                } else if is_sel {
                    mt.accent
                } else if is_ws_override {
                    mt.override_color
                } else {
                    rgb(0x0034_3a47).into()
                };
                div()
                    .id(("ct-round-btn", usize::from(code)))
                    .size(px(38.))
                    .rounded_full()
                    .cursor_pointer()
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_xs()
                    .bg(rgb(0x001a_1e26))
                    .border_2()
                    .border_color(border)
                    .hover(move |s| s.border_color(accent_hover))
                    .focus_visible(move |s| s.focus_ring(pal))
                    .text_color(rgb(0x00d8_e0f0))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.select_control(SelectedControl::Button(code), window, cx);
                    }))
                    .child(glyph)
            }))
        }))
}

fn render_touch_wheel(
    store: &ConsoleStore,
    profile_id: &str,
    ws: &WorkspaceDef,
    selected: SelectedControl,
    last_input: Option<&ConsoleInputEvent>,
    mt: &MockupTheme,
    cx: &mut Context<ConsolePanel>,
) -> impl IntoElement + use<> {
    let pal = mt.pal;
    let accent_hover = mt.accent_hover;
    let wheel_sel = selected == SelectedControl::Wheel;
    let wheel_hit = last_input.is_some_and(|e| e.kind == "wheel");
    let wheel_face = ws
        .wheel
        .face
        .as_deref()
        .and_then(|f| store.face_path(profile_id, f));
    let wheel_label = if ws.wheel.label.trim().is_empty() {
        "Wheel".to_string()
    } else {
        ws.wheel.label.clone()
    };
    let wheel_border: Hsla = if wheel_hit {
        mt.hit_color
    } else if wheel_sel {
        mt.accent
    } else {
        rgb(0x004a_5264).into()
    };

    div()
        .id("ct-touch-wheel")
        .flex_none()
        .size(px(140.))
        .rounded_full()
        .cursor_pointer()
        .bg(rgb(0x0028_2d38))
        .border_2()
        .border_color(wheel_border)
        .hover(move |s| s.border_color(accent_hover))
        .focus_visible(move |s| s.focus_ring(pal))
        .shadow(vec![BoxShadow {
            color: rgba(0x0000_0066).into(),
            offset: point(px(0.), px(6.)),
            blur_radius: px(14.),
            spread_radius: px(0.),
            inset: false,
        }])
        .flex()
        .items_center()
        .justify_center()
        .on_click(cx.listener(|this, _, window, cx| {
            this.select_control(SelectedControl::Wheel, window, cx);
        }))
        .child(
            div()
                .size(px(108.))
                .rounded_full()
                .overflow_hidden()
                .bg(rgb(0x0009_0b10))
                .border_2()
                .border_color(rgb(0x0017_1b24))
                .flex()
                .items_center()
                .justify_center()
                .when_some(wheel_face.clone(), |el, path| {
                    el.child(img(path).size_full().object_fit(ObjectFit::Cover))
                })
                .when(wheel_face.is_none(), |el| {
                    el.child(
                        div()
                            .text_sm()
                            .text_color(rgb(0x00d4_ddf2))
                            .child(wheel_label),
                    )
                }),
        )
}

fn metallic_knob(
    selected: bool,
    hit: bool,
    number: usize,
    accent: Hsla,
    hit_color: Hsla,
) -> gpui::Div {
    let border: Hsla = if hit {
        hit_color
    } else if selected {
        accent
    } else {
        rgb(0x004b_5366).into()
    };
    div()
        .size(px(42.))
        .rounded_full()
        .bg(rgb(0x002a_2f3a))
        .border_2()
        .border_color(border)
        .flex()
        .items_center()
        .justify_center()
        .child(
            div()
                .size(px(26.))
                .rounded_full()
                .bg(rgb(0x0016_1920))
                .border_1()
                .border_color(rgb(0x003a_4152))
                .flex()
                .items_center()
                .justify_center()
                .text_xs()
                .text_color(rgb(0x009a_a6bf))
                .child(format!("K{number}")),
        )
}

fn strip_tile(
    face_path: Option<PathBuf>,
    label: &str,
    selected: bool,
    hit: bool,
    accent: Hsla,
    hit_color: Hsla,
) -> gpui::Div {
    let has_face = face_path.is_some();
    let border: Hsla = if hit {
        hit_color
    } else if selected {
        accent
    } else {
        rgb(0x0023_2834).into()
    };
    div()
        .w(px(54.))
        .h(px(76.))
        .rounded(px(6.))
        .overflow_hidden()
        .bg(rgb(0x000c_0f16))
        .border_2()
        .border_color(border)
        .flex()
        .items_center()
        .justify_center()
        .when_some(face_path, |el, path| {
            el.child(img(path).size_full().object_fit(ObjectFit::Cover))
        })
        .when(!has_face, |el| {
            el.px_1().child(
                div()
                    .text_xs()
                    .text_center()
                    .text_color(rgb(0x00a8_b5cf))
                    .child(label.to_string()),
            )
        })
}
