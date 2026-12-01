//! Miniature Loupedeck CT hardware illustration for the OpenLogi Home gallery card.

use gpui::{BoxShadow, Hsla, ParentElement, Styled, div, point, px, rgb, rgba};
use gpui_kit::component::{h_flex, v_flex};

use crate::ui::theme::Palette;

/// Render a compact, recognizable Loupedeck CT hardware visual inside a Home gallery card.
pub(crate) fn gallery(online: bool, pal: Palette) -> gpui::Div {
    let is_light = pal.page.l > 0.5;
    let accent = pal.ring;

    // Dark brushed-aluminum chassis adapts its rim highlight and shadow so the
    // hardware silhouette stays crisp on both Light and Dark gallery cards.
    let chassis_border = if is_light {
        rgb(0x002c_323f)
    } else {
        rgb(0x0045_4e61)
    };
    let chassis_shadow = if is_light {
        rgba(0x0000_0028)
    } else {
        rgba(0x0000_0066)
    };

    div()
        .w(px(214.))
        .h(px(166.))
        .flex()
        .items_center()
        .justify_center()
        .opacity(if online { 1. } else { 0.62 })
        .child(
            v_flex()
                .w(px(202.))
                .h(px(154.))
                .p(px(10.))
                .gap(px(7.))
                .rounded(px(13.))
                .bg(rgb(0x001b_1e25))
                .border_1()
                .border_color(chassis_border)
                .shadow(vec![BoxShadow {
                    color: chassis_shadow.into(),
                    offset: point(px(0.), px(6.)),
                    blur_radius: px(14.),
                    spread_radius: px(0.),
                    inset: false,
                }])
                .child(
                    // Top half: 3 left knobs + side strip | recessed 3x4 LCD grid | side strip + 3 right knobs
                    h_flex()
                        .w_full()
                        .items_center()
                        .justify_between()
                        .gap(px(4.))
                        .child(
                            h_flex()
                                .items_center()
                                .gap(px(3.))
                                .child(v_flex().gap(px(5.)).children((0..3).map(|_| mini_knob())))
                                .child(mini_side_strip(online, accent)),
                        )
                        .child(
                            div()
                                .p(px(3.5))
                                .rounded(px(5.))
                                .bg(rgb(0x0005_0608))
                                .border_1()
                                .border_color(rgb(0x0028_2d38))
                                .child(mini_touch_grid(online)),
                        )
                        .child(
                            h_flex()
                                .items_center()
                                .gap(px(3.))
                                .child(mini_side_strip(online, accent))
                                .child(v_flex().gap(px(5.)).children((0..3).map(|_| mini_knob()))),
                        ),
                )
                .child(mini_page_leds(online, accent))
                .child(
                    // Bottom half: left round buttons | Touch Wheel | right round buttons
                    h_flex()
                        .w_full()
                        .items_center()
                        .justify_between()
                        .px(px(6.))
                        .child(mini_round_buttons())
                        .child(mini_wheel(online, accent))
                        .child(mini_round_buttons()),
                ),
        )
}

fn mini_knob() -> gpui::Div {
    div()
        .size(px(15.))
        .rounded_full()
        .bg(rgb(0x002a_303c))
        .border_1()
        .border_color(rgb(0x004e_586d))
        .flex()
        .items_center()
        .justify_center()
        .child(div().size(px(7.)).rounded_full().bg(rgb(0x0014_171e)))
}

fn mini_side_strip(lit: bool, accent: Hsla) -> gpui::Div {
    v_flex()
        .gap(px(2.))
        .p(px(2.))
        .rounded(px(3.))
        .bg(rgb(0x0005_0608))
        .border_1()
        .border_color(rgb(0x0026_2c38))
        .children((0..3u8).map(|_| {
            let fill: Hsla = if lit {
                accent.opacity(0.28)
            } else {
                rgb(0x0016_1a22).into()
            };
            div().w(px(6.)).h(px(15.)).rounded(px(1.5)).bg(fill)
        }))
}

fn mini_touch_grid(online: bool) -> gpui::Div {
    let tile_colors: [u32; 12] = [
        0x001d_3557,
        0x0026_4653,
        0x002a_9d8f,
        0x003a_506b,
        0x001f_2a44,
        0x0045_7b9d,
        0x002b_2d42,
        0x005c_4d7d,
        0x0022_333b,
        0x003d_405b,
        0x001d_3557,
        0x004a_4e69,
    ];

    v_flex().gap(px(2.)).children((0..3usize).map(|row| {
        h_flex().gap(px(2.)).children((0..4usize).map(|col| {
            let color = tile_colors[row * 4 + col];
            div()
                .size(px(17.))
                .rounded(px(3.))
                .bg(if online {
                    rgb(color)
                } else {
                    rgb(0x0018_1b22)
                })
                .border_1()
                .border_color(rgb(0x002e_3545))
        }))
    }))
}

fn mini_page_leds(online: bool, accent: Hsla) -> gpui::Div {
    h_flex()
        .gap(px(5.))
        .justify_center()
        .children((0..8u8).map(|i| {
            let fill: Hsla = if i == 0 && online {
                rgb(0x00f2_f6ff).into()
            } else if i < 4 && online {
                accent.opacity(0.85)
            } else {
                rgb(0x002b_303c).into()
            };
            div().size(px(6.5)).rounded_full().bg(fill)
        }))
}

fn mini_wheel(online: bool, accent: Hsla) -> gpui::Div {
    let wheel_ring: Hsla = if online {
        accent
    } else {
        rgb(0x002a_2f3a).into()
    };
    div()
        .size(px(46.))
        .rounded_full()
        .bg(rgb(0x002d_323e))
        .border_2()
        .border_color(rgb(0x004e_576b))
        .flex()
        .items_center()
        .justify_center()
        .child(
            div()
                .size(px(32.))
                .rounded_full()
                .bg(rgb(0x0009_0b10))
                .border_1()
                .border_color(wheel_ring),
        )
}

fn mini_round_buttons() -> gpui::Div {
    v_flex().gap(px(5.)).children((0..3u8).map(|_| {
        h_flex().gap(px(5.)).children((0..2u8).map(|_| {
            div()
                .size(px(11.))
                .rounded_full()
                .bg(rgb(0x001f_232c))
                .border_1()
                .border_color(rgb(0x003b_4252))
        }))
    }))
}
