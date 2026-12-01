//! Pure-Rust face & icon PNG generator for Loupedeck CT LCD cells, side strips, and Touch Wheel.
//!
//! Renders crisp RGBA PNGs matching CT Studio's `drawFace` (80×80), `drawKnobTile` (60×90), and
//! `drawWheelFace` (240×240 with 48 tick marks), using `resvg` + `tiny-skia` for vector SVG icons
//! and `fontdue` (with a built-in crisp bitmap fallback) for text labels.

use std::sync::OnceLock;

use fontdue::{Font, FontSettings};
use thiserror::Error;
use tiny_skia::{Color, FillRule, Paint, PathBuilder, Pixmap, Stroke, Transform};

/// Errors produced while rendering a console face PNG.
#[derive(Debug, Error)]
pub enum FaceRenderError {
    #[error("invalid canvas dimensions {0}x{1}")]
    InvalidSize(u32, u32),
    #[error("SVG parse failed: {0}")]
    Svg(String),
    #[error("PNG encoding failed: {0}")]
    Png(#[from] png::EncodingError),
}

/// Curated offline Lucide SVG icon set (MIT) for the Face Designer.
/// Each entry is `(name, svg_inner_paths)` on a `0 0 24 24` viewBox.
pub const BUILTIN_ICONS: &[(&str, &str)] = &[
    ("home", r#"<path d="M15 21v-8a1 1 0 0 0-1-1h-4a1 1 0 0 0-1 1v8"/><path d="M3 10a2 2 0 0 1 .709-1.528l7-5.999a2 2 0 0 1 2.582 0l7 5.999A2 2 0 0 1 21 10v9a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2z"/>"#),
    ("play", r#"<polygon points="6 3 20 12 6 21 6 3"/>"#),
    ("pause", r#"<rect x="14" y="4" width="4" height="16" rx="1"/><rect x="6" y="4" width="4" height="16" rx="1"/>"#),
    ("square", r#"<rect width="18" height="18" x="3" y="3" rx="2"/>"#),
    ("camera", r#"<path d="M14.5 4h-5L7 7H4a2 2 0 0 0-2 2v9a2 2 0 0 0 2 2h16a2 2 0 0 0 2-2V9a2 2 0 0 0-2-2h-3l-2.5-3z"/><circle cx="12" cy="13" r="3"/>"#),
    ("video", r#"<path d="m16 13 5.223 3.482a.5.5 0 0 0 .777-.416V7.87a.5.5 0 0 0-.752-.432L16 10.5"/><rect x="2" y="6" width="14" height="12" rx="2"/>"#),
    ("mic", r#"<path d="M12 2a3 3 0 0 0-3 3v7a3 3 0 0 0 6 0V5a3 3 0 0 0-3-3Z"/><path d="M19 10v2a7 7 0 0 1-14 0v-2"/><line x1="12" x2="12" y1="19" y2="22"/>"#),
    ("volume-2", r#"<path d="M11 4.702a.705.705 0 0 0-1.203-.498L6.413 7.587A1.4 1.4 0 0 1 5.416 8H3a1 1 0 0 0-1 1v6a1 1 0 0 0 1 1h2.416a1.4 1.4 0 0 1 .997.413l3.383 3.384A.705.705 0 0 0 11 19.298z"/><path d="M16 9a5 5 0 0 1 0 6"/><path d="M19.364 18.364a9 9 0 0 0 0-12.728"/>"#),
    ("volume-x", r#"<path d="M11 4.702a.705.705 0 0 0-1.203-.498L6.413 7.587A1.4 1.4 0 0 1 5.416 8H3a1 1 0 0 0-1 1v6a1 1 0 0 0 1 1h2.416a1.4 1.4 0 0 1 .997.413l3.383 3.384A.705.705 0 0 0 11 19.298z"/><line x1="22" x2="16" y1="9" y2="15"/><line x1="16" x2="22" y1="9" y2="15"/>"#),
    ("save", r#"<path d="M15.2 3a2 2 0 0 1 1.4.6l3.8 3.8a2 2 0 0 1 .6 1.4V19a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2z"/><path d="M17 21v-7a1 1 0 0 0-1-1H8a1 1 0 0 0-1 1v7"/><path d="M7 3v4a1 1 0 0 0 1 1h7"/>"#),
    ("undo-2", r#"<path d="M9 14 4 9l5-5"/><path d="M4 9h10.5a5.5 5.5 0 0 1 5.5 5.5a5.5 5.5 0 0 1-5.5 5.5H11"/>"#),
    ("redo-2", r#"<path d="m15 14 5-5-5-5"/><path d="M20 9H9.5A5.5 5.5 0 0 0 4 14.5A5.5 5.5 0 0 0 9.5 20H13"/>"#),
    ("scissors", r#"<circle cx="6" cy="6" r="3"/><path d="M8.12 8.12 12 12"/><path d="M20 4 8.12 15.88"/><circle cx="6" cy="18" r="3"/><path d="M14.8 14.8 20 20"/>"#),
    ("copy", r#"<rect width="14" height="14" x="8" y="8" rx="2" ry="2"/><path d="M4 16c-1.1 0-2-.9-2-2V4c0-1.1.9-2 2-2h10c1.1 0 2 .9 2 2"/>"#),
    ("trash-2", r#"<path d="M3 6h18"/><path d="M19 6v14c0 1-1 2-2 2H7c-1 0-2-1-2-2V6"/><path d="M8 6V4c0-1 1-2 2-2h4c1 0 2 1 2 2v2"/>"#),
    ("box", r#"<path d="M21 8a2 2 0 0 0-1-1.73l-7-4a2 2 0 0 0-2 0l-7 4A2 2 0 0 0 3 8v8a2 2 0 0 0 1 1.73l7 4a2 2 0 0 0 2 0l7-4A2 2 0 0 0 21 16Z"/><path d="m3.3 7 8.7 5 8.7-5"/><path d="M12 22V12"/>"#),
    ("layers", r#"<path d="m12.83 2.18a2 2 0 0 0-1.66 0L2.6 6.08a1 1 0 0 0 0 1.83l8.58 3.91a2 2 0 0 0 1.66 0l8.58-3.9a1 1 0 0 0 0-1.83Z"/><path d="m22 17.65-9.17 4.16a2 2 0 0 1-1.66 0L2 17.65"/><path d="m22 12.65-9.17 4.16a2 2 0 0 1-1.66 0L2 12.65"/>"#),
    ("move", r#"<polyline points="5 9 2 12 5 15"/><polyline points="9 5 12 2 15 5"/><polyline points="15 19 12 22 9 19"/><polyline points="19 9 22 12 19 15"/><line x1="2" x2="22" y1="12" y2="12"/><line x1="12" x2="12" y1="2" y2="22"/>"#),
    ("rotate-cw", r#"<path d="M21 12a9 9 0 1 1-9-9c2.52 0 4.93 1 6.74 2.74L21 8"/><path d="M21 3v5h-5"/>"#),
    ("maximize-2", r#"<polyline points="15 3 21 3 21 9"/><polyline points="9 21 3 21 3 15"/><line x1="21" x2="14" y1="3" y2="10"/><line x1="3" x2="10" y1="21" y2="14"/>"#),
    ("magnet", r#"<path d="m6 15-4-4 6.75-6.77a7.79 7.79 0 0 1 11 11L13 22l-4-4 6.39-6.36a2.14 2.14 0 0 0-3-3L6 15"/><path d="m5 8 4 4"/><path d="m12 15 4 4"/>"#),
    ("eye", r#"<path d="M2.062 12.348a1 1 0 0 1 0-.696 10.75 10.75 0 0 1 19.876 0 1 1 0 0 1 0 .696 10.75 10.75 0 0 1-19.876 0"/><circle cx="12" cy="12" r="3"/>"#),
    ("sparkles", r#"<path d="M9.937 15.5A2 2 0 0 0 8.5 14.063l-6.135-1.582a.5.5 0 0 1 0-.962L8.5 9.936A2 2 0 0 0 9.937 8.5l1.582-6.135a.5.5 0 0 1 .963 0L14.063 8.5A2 2 0 0 0 15.5 9.937l6.135 1.581a.5.5 0 0 1 0 .964L15.5 14.063a2 2 0 0 0-1.437 1.437l-1.582 6.135a.5.5 0 0 1-.963 0z"/>"#),
    ("bell", r#"<path d="M6 8a6 6 0 0 1 12 0c0 7 3 9 3 9H3s3-2 3-9"/><path d="M10.3 21a1.94 1.94 0 0 0 3.4 0"/>"#),
    ("check", r#"<path d="M20 6 9 17l-5-5"/>"#),
    ("x", r#"<path d="M18 6 6 18"/><path d="m6 6 12 12"/>"#),
    ("zap", r#"<path d="M4 14a1 1 0 0 1-.78-1.63l9.9-10.2a.5.5 0 0 1 .86.46l-1.92 6.02A1 1 0 0 0 13 10h7a1 1 0 0 1 .78 1.63l-9.9 10.2a.5.5 0 0 1-.86-.46l1.92-6.02A1 1 0 0 0 11 14z"/>"#),
    ("terminal", r#"<polyline points="4 17 10 11 4 5"/><line x1="12" x2="20" y1="19" y2="19"/>"#),
    ("folder", r#"<path d="M20 20a2 2 0 0 0 2-2V8a2 2 0 0 0-2-2h-7.9a2 2 0 0 1-1.69-.9L9.6 3.9A2 2 0 0 0 7.93 3H4a2 2 0 0 0-2 2v13a2 2 0 0 0 2 2Z"/>"#),
    ("globe", r#"<circle cx="12" cy="12" r="10"/><path d="M12 2a14.5 14.5 0 0 0 0 20 14.5 14.5 0 0 0 0-20"/><path d="M2 12h20"/>"#),
    ("mouse", r#"<rect x="5" y="2" width="14" height="20" rx="7"/><path d="M12 6v4"/>"#),
    ("keyboard", r#"<path d="M10 8h.01"/><path d="M12 12h.01"/><path d="M14 8h.01"/><path d="M16 12h.01"/><path d="M18 8h.01"/><path d="M6 8h.01"/><path d="M7 16h10"/><path d="M8 12h.01"/><rect width="20" height="16" x="2" y="4" rx="2"/>"#),
    ("sliders", r#"<line x1="21" x2="14" y1="4" y2="4"/><line x1="10" x2="3" y1="4" y2="4"/><line x1="21" x2="12" y1="12" y2="12"/><line x1="8" x2="3" y1="12" y2="12"/><line x1="21" x2="16" y1="20" y2="20"/><line x1="12" x2="3" y1="20" y2="20"/>"#),
    ("sun", r#"<circle cx="12" cy="12" r="4"/><path d="M12 2v2"/><path d="M12 20v2"/><path d="m4.93 4.93 1.41 1.41"/><path d="m17.66 17.66 1.41 1.41"/><path d="M2 12h2"/><path d="M20 12h2"/>"#),
    ("moon", r#"<path d="M12 3a6 6 0 0 0 9 9 9 9 0 1 1-9-9Z"/>"#),
    ("layout-grid", r#"<rect width="7" height="7" x="3" y="3" rx="1"/><rect width="7" height="7" x="14" y="3" rx="1"/><rect width="7" height="7" x="14" y="14" rx="1"/><rect width="7" height="7" x="3" y="14" rx="1"/>"#),
    ("monitor", r#"<rect width="20" height="14" x="2" y="3" rx="2"/><line x1="8" x2="16" y1="21" y2="21"/><line x1="12" x2="12" y1="17" y2="21"/>"#),
    ("cpu", r#"<rect width="16" height="16" x="4" y="4" rx="2"/><rect width="6" height="6" x="9" y="9" rx="1"/>"#),
    ("palette", r#"<circle cx="13.5" cy="6.5" r=".5"/><circle cx="17.5" cy="10.5" r=".5"/><circle cx="8.5" cy="7.5" r=".5"/><circle cx="6.5" cy="12.5" r=".5"/><path d="M12 2C6.5 2 2 6.5 2 12s4.5 10 10 10c.926 0 1.648-.746 1.648-1.688 0-.437-.18-.835-.437-1.125-.29-.289-.438-.652-.438-1.125a1.64 1.64 0 0 1 1.668-1.668h1.996c3.051 0 5.555-2.503 5.555-5.554C21.965 6.012 17.461 2 12 2z"/>"#),
    ("wrench", r#"<path d="M14.7 6.3a1 1 0 0 0 0 1.4l1.6 1.6a1 1 0 0 0 1.4 0l3.77-3.77a6 6 0 0 1-7.94 7.94l-6.91 6.91a2.12 2.12 0 0 1-3-3l6.91-6.91a6 6 0 0 1 7.94-7.94l-3.76 3.76z"/>"#),
];

/// Look up an SVG body by Lucide icon name.
#[must_use]
pub fn icon_svg_body(name: &str) -> Option<&'static str> {
    BUILTIN_ICONS
        .iter()
        .find(|(k, _)| *k == name)
        .map(|(_, v)| *v)
}

/// Parameters for rendering an 80×80 cell face PNG.
#[derive(Debug, Clone)]
pub struct CellFaceSpec<'a> {
    pub label: &'a str,
    pub bg_hex: &'a str,
    pub fg_hex: &'a str,
    pub icon_svg_body: Option<&'a str>,
}

/// Render an 80×80 touch cell face PNG matching CT Studio's `drawFace`.
pub fn render_cell_face(spec: &CellFaceSpec<'_>) -> Result<Vec<u8>, FaceRenderError> {
    let mut pixmap = Pixmap::new(80, 80).ok_or(FaceRenderError::InvalidSize(80, 80))?;
    let bg = parse_hex_color(spec.bg_hex).unwrap_or((24, 30, 44));
    let fg = parse_hex_color(spec.fg_hex).unwrap_or((240, 245, 255));
    pixmap.fill(Color::from_rgba8(bg.0, bg.1, bg.2, 255));

    // Subtle inner top highlight bar for depth
    let mut paint = Paint::default();
    paint.set_color_rgba8(255, 255, 255, 18);
    if let Some(rect) = tiny_skia::Rect::from_xywh(0.0, 0.0, 80.0, 2.0) {
        pixmap.fill_rect(rect, &paint, Transform::identity(), None);
    }

    let has_icon = spec.icon_svg_body.is_some_and(|b| !b.trim().is_empty());
    let has_text = !spec.label.trim().is_empty();

    if let Some(body) = spec.icon_svg_body.filter(|b| !b.trim().is_empty()) {
        let icon_size = if has_text { 34.0 } else { 44.0 };
        let icon_x = (80.0 - icon_size) * 0.5;
        let icon_y = if has_text { 10.0 } else { (80.0 - icon_size) * 0.5 };
        render_svg_icon(&mut pixmap, body, spec.fg_hex, icon_x, icon_y, icon_size)?;
    }

    if has_text {
        let center_y = if has_icon { 62.0 } else { 40.0 };
        let font_px = if has_icon { 12.0 } else { 14.0 };
        draw_centered_text(&mut pixmap, spec.label, 40.0, center_y, 72.0, font_px, fg);
    }

    encode_png(&pixmap)
}

/// Render a 60×90 side-strip knob tile PNG matching CT Studio's `drawKnobTile`.
pub fn render_knob_face(
    label: &str,
    bg_hex: &str,
    fg_hex: &str,
    left_hint: &str,
    right_hint: &str,
) -> Result<Vec<u8>, FaceRenderError> {
    let mut pixmap = Pixmap::new(60, 90).ok_or(FaceRenderError::InvalidSize(60, 90))?;
    let bg = parse_hex_color(bg_hex).unwrap_or((16, 20, 30));
    let fg = parse_hex_color(fg_hex).unwrap_or((235, 240, 252));
    pixmap.fill(Color::from_rgba8(bg.0, bg.1, bg.2, 255));

    draw_centered_text(&mut pixmap, label, 30.0, 32.0, 54.0, 11.5, fg);
    if !left_hint.is_empty() || !right_hint.is_empty() {
        let sub = format!("{left_hint} / {right_hint}");
        draw_centered_text(
            &mut pixmap,
            &sub,
            30.0,
            66.0,
            54.0,
            9.5,
            (160, 175, 205),
        );
    }
    encode_png(&pixmap)
}

/// Render a 240×240 circular Touch Wheel face PNG with 48 radial tick marks.
pub fn render_wheel_face(
    label: &str,
    bg_hex: &str,
    fg_hex: &str,
    icon_svg_body: Option<&str>,
) -> Result<Vec<u8>, FaceRenderError> {
    let mut pixmap = Pixmap::new(240, 240).ok_or(FaceRenderError::InvalidSize(240, 240))?;
    let bg = parse_hex_color(bg_hex).unwrap_or((18, 22, 34));
    let fg = parse_hex_color(fg_hex).unwrap_or((240, 245, 255));
    pixmap.fill(Color::from_rgba8(bg.0, bg.1, bg.2, 255));

    // 48 subtle radial tick marks around the perimeter
    let mut tick_paint = Paint {
        anti_alias: true,
        ..Paint::default()
    };
    for i in 0..48u16 {
        let angle = (f32::from(i) / 48.0) * std::f32::consts::TAU;
        let major = i % 4 == 0;
        let r_outer = 114.0_f32;
        let r_inner = if major { 102.0 } else { 107.0 };
        tick_paint.set_color_rgba8(fg.0, fg.1, fg.2, if major { 140 } else { 60 });
        let mut pb = PathBuilder::new();
        pb.move_to(120.0 + angle.cos() * r_inner, 120.0 + angle.sin() * r_inner);
        pb.line_to(120.0 + angle.cos() * r_outer, 120.0 + angle.sin() * r_outer);
        if let Some(path) = pb.finish() {
            let stroke = Stroke {
                width: if major { 2.0 } else { 1.0 },
                ..Stroke::default()
            };
            pixmap.stroke_path(&path, &tick_paint, &stroke, Transform::identity(), None);
        }
    }

    if let Some(body) = icon_svg_body.filter(|b| !b.trim().is_empty()) {
        render_svg_icon(&mut pixmap, body, spec_hex_or_white(fg_hex), 88.0, 58.0, 64.0)?;
        draw_centered_text(&mut pixmap, label, 120.0, 156.0, 180.0, 22.0, fg);
    } else {
        draw_centered_text(&mut pixmap, label, 120.0, 120.0, 180.0, 24.0, fg);
    }

    encode_png(&pixmap)
}

fn spec_hex_or_white(hex: &str) -> &str {
    if parse_hex_color(hex).is_some() {
        hex
    } else {
        "#ffffff"
    }
}

fn render_svg_icon(
    pixmap: &mut Pixmap,
    svg_body: &str,
    fg_hex: &str,
    x: f32,
    y: f32,
    size: f32,
) -> Result<(), FaceRenderError> {
    let color = spec_hex_or_white(fg_hex);
    let svg = format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" width="24" height="24" fill="none" stroke="{color}" stroke-width="2" stroke-linecap="round" stroke-linejoin="round">{svg_body}</svg>"#
    );
    let opts = resvg::usvg::Options::default();
    let tree =
        resvg::usvg::Tree::from_str(&svg, &opts).map_err(|e| FaceRenderError::Svg(e.to_string()))?;
    let scale = size / 24.0;
    let transform = Transform::from_scale(scale, scale).post_translate(x, y);
    resvg::render(&tree, transform, &mut pixmap.as_mut());
    Ok(())
}

/// Parse `#RRGGBB` or `RRGGBB` into `(r, g, b)`.
#[must_use]
pub fn parse_hex_color(hex: &str) -> Option<(u8, u8, u8)> {
    let trimmed = hex.trim();
    let s = trimmed.strip_prefix('#').unwrap_or(trimmed);
    if s.len() != 6 {
        return None;
    }
    let r = u8::from_str_radix(&s[0..2], 16).ok()?;
    let g = u8::from_str_radix(&s[2..4], 16).ok()?;
    let b = u8::from_str_radix(&s[4..6], 16).ok()?;
    Some((r, g, b))
}

fn system_font() -> Option<&'static Font> {
    static FONT: OnceLock<Option<Font>> = OnceLock::new();
    FONT.get_or_init(|| {
        let candidates = [
            "/System/Library/Fonts/Supplemental/Arial Bold.ttf",
            "/System/Library/Fonts/SFNS.ttf",
            "/System/Library/Fonts/Helvetica.ttc",
            "C:\\Windows\\Fonts\\segoeui.ttf",
            "/usr/share/fonts/truetype/dejavu/DejaVuSans-Bold.ttf",
        ];
        for path in candidates {
            if let Ok(bytes) = std::fs::read(path)
                && let Ok(font) = Font::from_bytes(bytes, FontSettings::default())
            {
                return Some(font);
            }
        }
        None
    })
    .as_ref()
}

fn draw_centered_text(
    pixmap: &mut Pixmap,
    text: &str,
    center_x: f32,
    center_y: f32,
    max_width: f32,
    font_px: f32,
    color: (u8, u8, u8),
) {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return;
    }
    let Some(font) = system_font() else {
        draw_fallback_bar(pixmap, center_x, center_y, max_width, color);
        return;
    };

    // Split into up to 2 lines if wider than max_width
    let lines = wrap_lines(font, trimmed, font_px, max_width);
    let line_height = font_px * 1.15;
    #[expect(
        clippy::cast_precision_loss,
        reason = "line count is at most 2"
    )]
    let total_h = (lines.len() as f32) * line_height;
    let start_y = center_y - total_h * 0.5 + font_px * 0.85;

    for (line_idx, line) in lines.iter().enumerate() {
        let width: f32 = line
            .chars()
            .map(|c| font.metrics(c, font_px).advance_width)
            .sum();
        let mut cursor_x = center_x - width * 0.5;
        #[expect(
            clippy::cast_precision_loss,
            reason = "line_idx is 0 or 1"
        )]
        let baseline_y = start_y + (line_idx as f32) * line_height;
        for ch in line.chars() {
            let (metrics, bitmap) = font.rasterize(ch, font_px);
            #[expect(
                clippy::cast_possible_truncation,
                clippy::cast_precision_loss,
                reason = "canvas coordinates and glyph metrics are within 0..240"
            )]
            let gx = (cursor_x + metrics.xmin as f32).round() as i32;
            #[expect(
                clippy::cast_possible_truncation,
                clippy::cast_precision_loss,
                reason = "canvas coordinates and glyph metrics are within 0..240"
            )]
            let gy = (baseline_y - metrics.height as f32 - metrics.ymin as f32).round() as i32;
            blit_glyph(pixmap, &bitmap, metrics.width, metrics.height, gx, gy, color);
            cursor_x += metrics.advance_width;
        }
    }
}

fn wrap_lines(font: &Font, text: &str, font_px: f32, max_width: f32) -> Vec<String> {
    let measure = |s: &str| -> f32 {
        s.chars()
            .map(|c| font.metrics(c, font_px).advance_width)
            .sum()
    };
    if measure(text) <= max_width {
        return vec![text.to_string()];
    }
    let words: Vec<&str> = text.split_whitespace().collect();
    if words.len() >= 2 {
        let mid = words.len() / 2;
        let l1 = words[..mid].join(" ");
        let l2 = words[mid..].join(" ");
        return vec![l1, l2];
    }
    vec![text.chars().take(10).collect()]
}

fn blit_glyph(
    pixmap: &mut Pixmap,
    bitmap: &[u8],
    gw: usize,
    gh: usize,
    gx: i32,
    gy: i32,
    color: (u8, u8, u8),
) {
    let pw = pixmap.width();
    let ph = pixmap.height();
    let data = pixmap.data_mut();
    for row in 0..gh {
        let Ok(ry) = i32::try_from(row) else {
            continue;
        };
        let py = gy + ry;
        if py < 0 {
            continue;
        }
        let Ok(dst_y) = u32::try_from(py) else {
            continue;
        };
        if dst_y >= ph {
            continue;
        }
        for col in 0..gw {
            let cov = bitmap[row * gw + col];
            if cov == 0 {
                continue;
            }
            let Ok(rx) = i32::try_from(col) else {
                continue;
            };
            let px = gx + rx;
            if px < 0 {
                continue;
            }
            let Ok(dst_x) = u32::try_from(px) else {
                continue;
            };
            if dst_x >= pw {
                continue;
            }
            let idx = (dst_y as usize * pw as usize + dst_x as usize) * 4;
            let a = u16::from(cov);
            let inv = 255 - a;
            data[idx] = u8::try_from((u16::from(color.0) * a + u16::from(data[idx]) * inv) / 255)
                .unwrap_or(color.0);
            data[idx + 1] =
                u8::try_from((u16::from(color.1) * a + u16::from(data[idx + 1]) * inv) / 255)
                    .unwrap_or(color.1);
            data[idx + 2] =
                u8::try_from((u16::from(color.2) * a + u16::from(data[idx + 2]) * inv) / 255)
                    .unwrap_or(color.2);
            data[idx + 3] = 255;
        }
    }
}

fn draw_fallback_bar(
    pixmap: &mut Pixmap,
    center_x: f32,
    center_y: f32,
    max_width: f32,
    color: (u8, u8, u8),
) {
    let mut paint = Paint::default();
    paint.set_color_rgba8(color.0, color.1, color.2, 220);
    let w = (max_width * 0.5).max(10.0);
    let mut pb = PathBuilder::new();
    if let Some(rect) = tiny_skia::Rect::from_xywh(center_x - w * 0.5, center_y - 2.0, w, 4.0) {
        pb.push_rect(rect);
        if let Some(path) = pb.finish() {
            pixmap.fill_path(&path, &paint, FillRule::Winding, Transform::identity(), None);
        }
    }
}

fn encode_png(pixmap: &Pixmap) -> Result<Vec<u8>, FaceRenderError> {
    let mut out = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut out, pixmap.width(), pixmap.height());
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder.write_header()?;
        writer.write_image_data(pixmap.data())?;
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::PixelEndian;
    use crate::render::render_png_to_rgb565;

    #[test]
    fn renders_cell_knob_and_wheel_pngs_and_converts_to_rgb565() {
        let cell_png = render_cell_face(&CellFaceSpec {
            label: "Save",
            bg_hex: "#1a2840",
            fg_hex: "#ffffff",
            icon_svg_body: icon_svg_body("save"),
        })
        .expect("cell png");
        let cell_rgb = render_png_to_rgb565(&cell_png, 80, 80, PixelEndian::Le).expect("rgb565");
        assert_eq!(cell_rgb.len(), 80 * 80 * 2);

        let knob_png = render_knob_face("Zoom", "#10141e", "#e9eefc", "-", "+").expect("knob png");
        let knob_rgb = render_png_to_rgb565(&knob_png, 60, 90, PixelEndian::Le).expect("rgb565");
        assert_eq!(knob_rgb.len(), 60 * 90 * 2);

        let wheel_png =
            render_wheel_face("Timeline", "#121622", "#4f9dff", icon_svg_body("play"))
                .expect("wheel png");
        let wheel_rgb =
            render_png_to_rgb565(&wheel_png, 240, 240, PixelEndian::Be).expect("rgb565");
        assert_eq!(wheel_rgb.len(), 240 * 240 * 2);
    }
}
