//! Display identifiers and surface geometry.

/// Encoded 2-byte display identifiers (high byte always `0x00`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DisplayId {
    /// Central button grid display.
    Center,
    /// Left LCD strip.
    Left,
    /// Right LCD strip.
    Right,
    /// Touch wheel display (Loupedeck CT).
    Wheel,
    /// Full top-surface framebuffer on unsplit models.
    Main,
}

impl DisplayId {
    /// 2-byte wire encoding.
    #[must_use]
    pub const fn encoded(self) -> [u8; 2] {
        match self {
            Self::Center => [0x00, 0x41],
            Self::Left => [0x00, 0x4C],
            Self::Right => [0x00, 0x52],
            Self::Wheel => [0x00, 0x57],
            Self::Main => [0x00, 0x4D],
        }
    }
}

/// Physical surface addressed by framebuffer draw/refresh commands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DisplayQuad {
    Center,
    Left,
    Right,
    Wheel,
    Main,
}

impl DisplayQuad {
    /// Wire bytes for the framebuffer/refresh header.
    #[must_use]
    pub const fn encoded(self) -> [u8; 2] {
        match self {
            Self::Center => DisplayId::Center.encoded(),
            Self::Left => DisplayId::Left.encoded(),
            Self::Right => DisplayId::Right.encoded(),
            Self::Wheel => DisplayId::Wheel.encoded(),
            Self::Main => DisplayId::Main.encoded(),
        }
    }
}

/// Display surface geometry for a console model.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DisplayGeometry {
    pub width: u16,
    pub height: u16,
    pub x_padding: u16,
    pub y_padding: u16,
    pub column_gap: u16,
    pub row_gap: u16,
    /// Size of one LCD button square on this surface.
    pub lcd_key_size: u16,
}

impl DisplayGeometry {
    /// Loupedeck Live / CT / Razer Stream Controller center surface.
    pub const LIVE_CENTER: Self = Self {
        width: 350,
        height: 260,
        x_padding: 5,
        y_padding: 5,
        column_gap: 10,
        row_gap: 10,
        lcd_key_size: 80,
    };

    /// Loupedeck Live / CT side strip: 60×270 pixels.
    pub const LIVE_STRIP: Self = Self {
        width: 60,
        height: 270,
        x_padding: 0,
        y_padding: 0,
        column_gap: 0,
        row_gap: 0,
        lcd_key_size: 80,
    };

    /// Loupedeck CT circular wheel display: 240×240 pixels.
    pub const CT_WHEEL: Self = Self {
        width: 240,
        height: 240,
        x_padding: 0,
        y_padding: 0,
        column_gap: 0,
        row_gap: 0,
        lcd_key_size: 240,
    };

    /// Loupedeck Live S center surface (3×5 grid, 480×270).
    pub const LIVE_S_CENTER: Self = Self {
        width: 480,
        height: 270,
        x_padding: 15,
        y_padding: 5,
        column_gap: 10,
        row_gap: 10,
        lcd_key_size: 80,
    };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn display_ids_encode_to_documented_bytes() {
        assert_eq!(DisplayId::Center.encoded(), [0x00, 0x41]);
        assert_eq!(DisplayId::Left.encoded(), [0x00, 0x4C]);
        assert_eq!(DisplayId::Right.encoded(), [0x00, 0x52]);
        assert_eq!(DisplayId::Wheel.encoded(), [0x00, 0x57]);
        assert_eq!(DisplayId::Main.encoded(), [0x00, 0x4D]);
    }
}
