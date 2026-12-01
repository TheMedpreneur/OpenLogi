//! Host-to-device command encoding.

use thiserror::Error;

use crate::display::DisplayQuad;
use crate::models::{PixelEndian, rgb888_to_rgb565};

/// Command IDs (host → device).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum CommandId {
    /// Per-button RGB LED colour, 4 bytes per button `[id, r, g, b]`.
    SetColour = 0x02,
    GetSerialNumber = 0x03,
    GetVersion = 0x07,
    /// Backlight brightness percent.
    SetBrightness = 0x09,
    /// Flush a drawn framebuffer.
    RefreshDisplay = 0x0F,
    /// Push an RGB565 rectangle to a display.
    DrawFramebuffer = 0x10,
    /// Haptic pattern, see [`VibratePattern`].
    SetVibration = 0x1B,
}

/// Device haptic vibration patterns.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum VibratePattern {
    Short = 0x01,
    Medium = 0x0A,
    Long = 0x0F,
    Low = 0x31,
    ShortLow = 0x32,
    ShortLower = 0x33,
    Lower = 0x40,
    Lowest = 0x41,
    DescendSlow = 0x46,
    DescendMed = 0x47,
    DescendFast = 0x48,
    AscendSlow = 0x52,
    AscendMed = 0x53,
    AscendFast = 0x58,
    RevSlowest = 0x5E,
    RevSlow = 0x5F,
    RevMed = 0x60,
    RevFast = 0x61,
    RevFaster = 0x62,
    RevFastest = 0x63,
    RiseFall = 0x6A,
    Buzz = 0x70,
    VeryLong = 0x76,
    Rumble5 = 0x77,
    Rumble4 = 0x78,
    Rumble3 = 0x79,
    Rumble2 = 0x7A,
    Rumble1 = 0x7B,
}

impl VibratePattern {
    /// Resolve a raw waveform byte to a known pattern, defaulting to `Short`.
    #[must_use]
    pub const fn from_byte(byte: u8) -> Self {
        match byte {
            0x0A => Self::Medium,
            0x0F => Self::Long,
            0x31 => Self::Low,
            0x32 => Self::ShortLow,
            0x33 => Self::ShortLower,
            0x70 => Self::Buzz,
            0x76 => Self::VeryLong,
            _ => Self::Short,
        }
    }
}

/// Any encodable host→device command.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Command {
    SetColour {
        /// `(encoded_control_id, r, g, b)`
        buttons: Vec<(u8, u8, u8, u8)>,
    },
    GetSerialNumber,
    GetVersion,
    /// Brightness `0..=100`.
    SetBrightness(u8),
    RefreshDisplay {
        display: DisplayQuad,
    },
    DrawFramebuffer {
        display: DisplayQuad,
        x: u16,
        y: u16,
        width: u16,
        height: u16,
        /// RGB565 pixels, `width * height * 2` bytes.
        pixels: Vec<u8>,
    },
    SetVibration(VibratePattern),
}

impl Command {
    /// Command ID this encodes into.
    #[must_use]
    pub const fn id(&self) -> u8 {
        match self {
            Self::SetColour { .. } => CommandId::SetColour as u8,
            Self::GetSerialNumber => CommandId::GetSerialNumber as u8,
            Self::GetVersion => CommandId::GetVersion as u8,
            Self::SetBrightness(_) => CommandId::SetBrightness as u8,
            Self::RefreshDisplay { .. } => CommandId::RefreshDisplay as u8,
            Self::DrawFramebuffer { .. } => CommandId::DrawFramebuffer as u8,
            Self::SetVibration(_) => CommandId::SetVibration as u8,
        }
    }

    /// Encode the command payload (bytes after `[len][cmd][txn]`).
    #[must_use]
    pub fn encode_payload(&self) -> Vec<u8> {
        match self {
            Self::SetColour { buttons } => {
                let mut out = Vec::with_capacity(buttons.len() * 4);
                for &(id, r, g, b) in buttons {
                    out.extend_from_slice(&[id, r, g, b]);
                }
                out
            }
            Self::GetSerialNumber | Self::GetVersion => Vec::new(),
            Self::SetBrightness(pct) => vec![*pct],
            Self::RefreshDisplay { display } => display.encoded().to_vec(),
            Self::DrawFramebuffer {
                display,
                x,
                y,
                width,
                height,
                pixels,
            } => {
                let mut out = Vec::with_capacity(10 + pixels.len());
                out.extend_from_slice(&display.encoded());
                out.extend_from_slice(&x.to_be_bytes());
                out.extend_from_slice(&y.to_be_bytes());
                out.extend_from_slice(&width.to_be_bytes());
                out.extend_from_slice(&height.to_be_bytes());
                out.extend_from_slice(pixels);
                out
            }
            Self::SetVibration(pattern) => vec![*pattern as u8],
        }
    }

    /// Check payload invariants beyond what wire encoding can express.
    pub fn validate(&self) -> Result<(), CommandError> {
        if let Self::DrawFramebuffer {
            width,
            height,
            pixels,
            ..
        } = self
        {
            let expected = usize::from(*width) * usize::from(*height) * 2;
            if pixels.len() != expected {
                return Err(CommandError::PixelLengthMismatch {
                    expected,
                    actual: pixels.len(),
                });
            }
        }
        Ok(())
    }
}

/// Command validation and rendering errors.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum CommandError {
    /// RGB888 input is not a whole number of pixels.
    #[error("rgb888 input is {0} bytes, not a multiple of 3")]
    RgbNotMultipleOfThree(usize),
    /// DrawFramebuffer pixel buffer does not match `width * height * 2`.
    #[error("rgb565 buffer is {actual} bytes, expected {expected} (width*height*2)")]
    PixelLengthMismatch { expected: usize, actual: usize },
    /// PNG decode failed.
    #[error("png decode: {0}")]
    DecodePng(String),
}

/// Convert an RGB888 pixel slice into RGB565 little-endian pixels.
pub fn rgb888_to_rgb565_le(rgb: &[u8]) -> Result<Vec<u8>, CommandError> {
    rgb888_to_rgb565(rgb, PixelEndian::Le)
}
