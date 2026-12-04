//! PNG → linear-light resize → dithered RGB565 rendering + coalescing redraw gate.

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use crate::commands::CommandError;
use crate::models::PixelEndian;

const BAYER: [u16; 16] = [0, 8, 2, 10, 12, 4, 14, 6, 3, 11, 1, 9, 15, 7, 13, 5];

/// Generation-based redraw coalescer (mirrors `openlogi-agent-core::hardware::light`).
///
/// Rapid encoder turns bump the generation; workers check [`Self::is_current`] before
/// pushing an RGB565 frame over serial so stale frames are skipped cleanly.
#[derive(Debug, Clone, Default)]
pub struct RenderCoalescer {
    generation: Arc<AtomicU64>,
}

impl RenderCoalescer {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Claim the next redraw generation.
    #[must_use]
    pub fn bump(&self) -> u64 {
        self.generation.fetch_add(1, Ordering::AcqRel) + 1
    }

    /// True if `token` is still the latest requested redraw.
    #[must_use]
    pub fn is_current(&self, token: u64) -> bool {
        self.generation.load(Ordering::Acquire) == token
    }
}

/// Decode a PNG into RGB888, compositing alpha onto black.
pub fn decode_png_rgb(bytes: &[u8]) -> Result<(u32, u32, Vec<u8>), CommandError> {
    let mut decoder = png::Decoder::new(std::io::Cursor::new(bytes));
    decoder.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
    let mut reader = decoder
        .read_info()
        .map_err(|e| CommandError::DecodePng(e.to_string()))?;
    let buf_len = reader.output_buffer_size().unwrap_or(0).max(1);
    let mut buf = vec![0u8; buf_len];
    let info = reader
        .next_frame(&mut buf)
        .map_err(|e| CommandError::DecodePng(e.to_string()))?;
    let (sw, sh) = (info.width, info.height);
    let n = usize::try_from(sw)
        .ok()
        .and_then(|w| usize::try_from(sh).ok().and_then(|h| w.checked_mul(h)))
        .ok_or_else(|| CommandError::DecodePng("image dimensions overflow".into()))?;
    let over_black = |c: u8, a: u8| -> u8 {
        let v = (u16::from(c) * u16::from(a) + 127) / 255;
        u8::try_from(v).unwrap_or(u8::MAX)
    };
    let mut rgb = Vec::with_capacity(n * 3);
    match info.color_type {
        png::ColorType::Rgb => rgb.extend_from_slice(&buf[..n * 3]),
        png::ColorType::Rgba => {
            for px in buf[..n * 4].as_chunks::<4>().0 {
                rgb.extend_from_slice(&[
                    over_black(px[0], px[3]),
                    over_black(px[1], px[3]),
                    over_black(px[2], px[3]),
                ]);
            }
        }
        png::ColorType::Grayscale => {
            for &g in &buf[..n] {
                rgb.extend_from_slice(&[g, g, g]);
            }
        }
        png::ColorType::GrayscaleAlpha => {
            for px in buf[..n * 2].as_chunks::<2>().0 {
                let g = over_black(px[0], px[1]);
                rgb.extend_from_slice(&[g, g, g]);
            }
        }
        other @ png::ColorType::Indexed => {
            return Err(CommandError::DecodePng(format!(
                "unsupported color type {other:?}"
            )));
        }
    }
    Ok((sw, sh, rgb))
}

/// Quantize an RGB888 buffer into 4×4 Bayer-dithered RGB565.
pub fn quantize_rgb565_dithered(
    rgb: &[u8],
    width: u16,
    height: u16,
    endian: PixelEndian,
) -> Result<Vec<u8>, CommandError> {
    let cols = usize::from(width);
    let rows = usize::from(height);
    let expected = cols * rows * 3;
    if rgb.len() != expected {
        return Err(CommandError::RgbNotMultipleOfThree(rgb.len()));
    }
    let mut out = Vec::with_capacity(cols * rows * 2);
    for row in 0..rows {
        for col in 0..cols {
            let idx = (row * cols + col) * 3;
            let threshold = BAYER[(row & 3) * 4 + (col & 3)];
            let red = ((u16::from(rgb[idx]) * 31 + threshold * 16).min(31 * 255)) / 255;
            let green = ((u16::from(rgb[idx + 1]) * 63 + threshold * 16).min(63 * 255)) / 255;
            let blue = ((u16::from(rgb[idx + 2]) * 31 + threshold * 16).min(31 * 255)) / 255;
            let packed = (red << 11) | (green << 5) | blue;
            match endian {
                PixelEndian::Le => out.extend_from_slice(&packed.to_le_bytes()),
                PixelEndian::Be => out.extend_from_slice(&packed.to_be_bytes()),
            }
        }
    }
    Ok(out)
}

/// Nearest-neighbor/box resize of an RGB888 buffer to `(dw, dh)`.
#[must_use]
pub fn resize_rgb_box(src: &[u8], sw: u32, sh: u32, dw: u16, dh: u16) -> Vec<u8> {
    let sw = usize::try_from(sw).unwrap_or(1).max(1);
    let sh = usize::try_from(sh).unwrap_or(1).max(1);
    let dw = usize::from(dw).max(1);
    let dh = usize::from(dh).max(1);
    let mut out = vec![0u8; dw * dh * 3];
    for dy in 0..dh {
        let sy = (dy * sh / dh).min(sh - 1);
        for dx in 0..dw {
            let sx = (dx * sw / dw).min(sw - 1);
            let si = (sy * sw + sx) * 3;
            let di = (dy * dw + dx) * 3;
            if si + 3 <= src.len() {
                out[di..di + 3].copy_from_slice(&src[si..si + 3]);
            }
        }
    }
    out
}

/// Decode a PNG, resize to `(width, height)`, and dither into RGB565.
pub fn render_png_to_rgb565(
    png_bytes: &[u8],
    width: u16,
    height: u16,
    endian: PixelEndian,
) -> Result<Vec<u8>, CommandError> {
    let (sw, sh, rgb) = decode_png_rgb(png_bytes)?;
    let resized = if sw == u32::from(width) && sh == u32::from(height) {
        rgb
    } else {
        resize_rgb_box(&rgb, sw, sh, width, height)
    };
    quantize_rgb565_dithered(&resized, width, height, endian)
}

/// The two bytes one RGB565 pixel of this colour takes in a buffer of `endian`.
fn rgb565_pair(r: u8, g: u8, b: u8, endian: PixelEndian) -> [u8; 2] {
    let v = (u16::from(r >> 3) << 11) | (u16::from(g >> 2) << 5) | u16::from(b >> 3);
    match endian {
        PixelEndian::Le => v.to_le_bytes(),
        PixelEndian::Be => v.to_be_bytes(),
    }
}

/// Solid-color RGB565 tile fill (used for blank/unassigned cells or live indicators).
#[must_use]
pub fn solid_rgb565(r: u8, g: u8, b: u8, width: u16, height: u16, endian: PixelEndian) -> Vec<u8> {
    let pair = rgb565_pair(r, g, b, endian);
    let pixels = usize::from(width) * usize::from(height);
    let mut out = Vec::with_capacity(pixels * 2);
    for _ in 0..pixels {
        out.extend_from_slice(&pair);
    }
    out
}

/// Fill one rectangle of an RGB565 buffer with a single colour.
///
/// `rect` is `[x, y, width, height]` in pixels of the `width` × `height` buffer;
/// whatever lies outside the buffer is left alone. This is what a tile's `lit`
/// frame and `live` badge are painted with, over its face.
pub fn fill_rect_rgb565(
    pixels: &mut [u8],
    width: u16,
    height: u16,
    endian: PixelEndian,
    rect: [u16; 4],
    rgb: [u8; 3],
) {
    let [x, y, w, h] = rect;
    let pair = rgb565_pair(rgb[0], rgb[1], rgb[2], endian);
    let cols = usize::from(x.min(width))..usize::from(x.saturating_add(w).min(width));
    let rows = usize::from(y.min(height))..usize::from(y.saturating_add(h).min(height));
    for row in rows {
        for col in cols.clone() {
            let at = (row * usize::from(width) + col) * 2;
            if let Some(pixel) = pixels.get_mut(at..at + 2) {
                pixel.copy_from_slice(&pair);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn coalescer_tracks_latest_generation() {
        let c = RenderCoalescer::new();
        let g1 = c.bump();
        let g2 = c.bump();
        assert!(!c.is_current(g1));
        assert!(c.is_current(g2));
    }

    #[test]
    fn solid_tile_produces_exact_byte_count() {
        let buf = solid_rgb565(255, 0, 0, 80, 80, PixelEndian::Le);
        assert_eq!(buf.len(), 80 * 80 * 2);
        assert_eq!(&buf[0..2], &[0x00, 0xF8]);
    }

    #[test]
    fn fill_rect_paints_only_the_requested_rectangle() {
        // A 4×2 black buffer, little-endian.
        let mut pixels = solid_rgb565(0, 0, 0, 4, 2, PixelEndian::Le);
        let black = rgb565_pair(0, 0, 0, PixelEndian::Le);
        let white = rgb565_pair(255, 255, 255, PixelEndian::Le);
        let red = rgb565_pair(255, 0, 0, PixelEndian::Le);

        // Pixels (1,0) and (2,0) only.
        fill_rect_rgb565(
            &mut pixels,
            4,
            2,
            PixelEndian::Le,
            [1, 0, 2, 1],
            [255, 255, 255],
        );
        let row: Vec<[u8; 2]> = (0..8).map(|i| [pixels[2 * i], pixels[2 * i + 1]]).collect();
        assert_eq!(row[0], black);
        assert_eq!(row[1], white);
        assert_eq!(row[2], white);
        assert_eq!(row[3], black);
        assert_eq!(&row[4..], &[black; 4]);

        // A rectangle running off the edge paints only what lies inside.
        fill_rect_rgb565(
            &mut pixels,
            4,
            2,
            PixelEndian::Le,
            [3, 1, 5, 5],
            [255, 0, 0],
        );
        let row: Vec<[u8; 2]> = (0..8).map(|i| [pixels[2 * i], pixels[2 * i + 1]]).collect();
        assert_eq!(row[0], black);
        assert_eq!(row[1], white);
        assert_eq!(row[2], white);
        assert_eq!(row[3], black);
        assert_eq!(&row[4..7], &[black; 3]);
        assert_eq!(row[7], red);

        // Outside the buffer altogether: nothing changes.
        let before = pixels.clone();
        fill_rect_rgb565(
            &mut pixels,
            4,
            2,
            PixelEndian::Le,
            [4, 2, 3, 3],
            [0, 255, 0],
        );
        assert_eq!(pixels, before);
    }
}
