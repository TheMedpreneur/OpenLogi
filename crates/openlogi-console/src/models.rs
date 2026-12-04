//! Multi-model hardware descriptors — display geometry, byte order, and control tables.

use crate::commands::CommandError;
use crate::discovery::ConsoleModel;
use crate::display::DisplayGeometry;

/// Byte order of a display's RGB565 pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PixelEndian {
    Le,
    Be,
}

/// One physical control on a console device.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Control {
    /// RGB-feedback button (page keys, home/undo/save, etc.).
    RgbButton { id: &'static str, index: u8 },
    /// LCD touch cell in the center grid.
    LcdButton {
        id: &'static str,
        index: u8,
        x: u16,
        y: u16,
    },
    /// Rotary encoder (push + rotate).
    Encoder { id: &'static str, index: u8 },
    /// Side LCD strip.
    LcdSegment { id: &'static str },
    /// Touch wheel (Loupedeck CT encoder index `0`).
    Wheel,
    /// Capacitive touch strip (top edge of main display on Loupedeck CT).
    TouchStrip,
}

/// Capability summary derived directly from a [`ConsoleDescriptor`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DescriptorCapabilities {
    pub grid_cols: u8,
    pub grid_rows: u8,
    pub side_strips: u8,
    pub encoders: u8,
    pub has_wheel: bool,
    pub has_touch_strip: bool,
    pub rgb_buttons: u8,
    pub haptics: bool,
}

/// Complete hardware descriptor for a console model.
#[derive(Debug, Clone)]
pub struct ConsoleDescriptor {
    pub model: ConsoleModel,
    pub name: &'static str,
    pub grid_cols: u8,
    pub grid_rows: u8,
    pub center: DisplayGeometry,
    pub strip: Option<DisplayGeometry>,
    pub wheel: Option<DisplayGeometry>,
    pub center_endian: PixelEndian,
    pub strip_endian: PixelEndian,
    pub wheel_endian: PixelEndian,
    pub haptics: bool,
    pub controls: Vec<Control>,
}

impl ConsoleDescriptor {
    /// Derive normalized capability counts from this descriptor.
    #[must_use]
    pub fn capabilities(&self) -> DescriptorCapabilities {
        let mut side_strips = 0u8;
        let mut encoders = 0u8;
        let mut rgb_buttons = 0u8;
        let mut has_touch_strip = false;
        for ctrl in &self.controls {
            match ctrl {
                Control::LcdSegment { .. } => side_strips = side_strips.saturating_add(1),
                Control::Encoder { .. } => encoders = encoders.saturating_add(1),
                Control::RgbButton { .. } => rgb_buttons = rgb_buttons.saturating_add(1),
                Control::TouchStrip => has_touch_strip = true,
                Control::LcdButton { .. } | Control::Wheel => {}
            }
        }
        DescriptorCapabilities {
            grid_cols: self.grid_cols,
            grid_rows: self.grid_rows,
            side_strips,
            encoders,
            has_wheel: self.wheel.is_some(),
            has_touch_strip,
            rgb_buttons,
            haptics: self.haptics,
        }
    }
}

/// Round-button names by control index (`0x0F..=0x1A`).
///
/// The one table both [`ct_v2`] and [`button_name`] read, so the descriptor and the
/// runtime's name→control resolution can never drift apart.
const ROUND_BUTTONS: [(u8, &str); 12] = [
    (0x0F, "home"),
    (0x10, "undo"),
    (0x11, "keyboard"),
    (0x12, "return"),
    (0x13, "save"),
    (0x14, "fn-left"),
    (0x15, "up"),
    (0x16, "left"),
    (0x17, "fn-right"),
    (0x18, "down"),
    (0x19, "right"),
    (0x1A, "blank"),
];

/// Page button (RGB workspace keys 0x07..=0x0E) names by control index.
///
/// Profiles may override the default workspace-switch behavior by keying bindings
/// as `[buttons.page-1]` .. `[buttons.page-8]`. This matches the numeric page
/// index (1-based) used in the default LED logic.
const PAGE_BUTTONS: [(u8, &str); 8] = [
    (0x07, "page-1"),
    (0x08, "page-2"),
    (0x09, "page-3"),
    (0x0A, "page-4"),
    (0x0B, "page-5"),
    (0x0C, "page-6"),
    (0x0D, "page-7"),
    (0x0E, "page-8"),
];

/// Resolve the profile binding name for a round-button control index.
///
/// Real profiles key these bindings by name (`[buttons.fn-left]`); legacy profiles key
/// them by the numeric index, which callers keep as a fallback.
#[must_use]
pub fn button_name(control: u8) -> Option<&'static str> {
    ROUND_BUTTONS
        .iter()
        .find(|(index, _)| *index == control)
        .map(|(_, name)| *name)
}

/// Resolve the profile binding name for a page-button control index (0x07..=0x0E).
///
/// Profiles may override the default workspace-switch behavior by keying bindings
/// as `[buttons.page-1]` .. `[buttons.page-8]`. Returns `None` for non-page controls.
#[must_use]
pub fn page_button_name(control: u8) -> Option<&'static str> {
    PAGE_BUTTONS
        .iter()
        .find(|(index, _)| *index == control)
        .map(|(_, name)| *name)
}

/// Convert an RGB888 pixel slice into RGB565 with the given byte order.
pub fn rgb888_to_rgb565(rgb: &[u8], endian: PixelEndian) -> Result<Vec<u8>, CommandError> {
    if !rgb.len().is_multiple_of(3) {
        return Err(CommandError::RgbNotMultipleOfThree(rgb.len()));
    }
    let px = rgb.len() / 3;
    let mut out = Vec::with_capacity(px * 2);
    for chunk in rgb.as_chunks::<3>().0 {
        let r = u16::from(chunk[0] >> 3);
        let g = u16::from(chunk[1] >> 2);
        let b = u16::from(chunk[2] >> 3);
        let v = (r << 11) | (g << 5) | b;
        match endian {
            PixelEndian::Le => out.extend_from_slice(&v.to_le_bytes()),
            PixelEndian::Be => out.extend_from_slice(&v.to_be_bytes()),
        }
    }
    Ok(out)
}

/// Look up the hardware descriptor for any supported [`ConsoleModel`].
#[must_use]
pub fn descriptor_for(model: ConsoleModel) -> ConsoleDescriptor {
    match model {
        ConsoleModel::LoupedeckCt => ct_v2(),
        ConsoleModel::LoupedeckLive => live(),
        ConsoleModel::LoupedeckLiveS => live_s(),
        ConsoleModel::RazerStreamController => razer_stream_controller(),
        ConsoleModel::RazerStreamControllerX => razer_stream_controller_x(),
        ConsoleModel::MxCreativeConsole => mx_creative_console(),
    }
}

/// Loupedeck CT (v2 firmware): 3×4 LCD grid, 6 encoders, 8 page buttons, 12 console buttons,
/// 2 LCD side strips, capacitive touch strip (top of main display), and 240×240 BE touch wheel with haptics.
#[must_use]
pub fn ct_v2() -> ConsoleDescriptor {
    let mut controls = Vec::new();
    for i in 0..8u8 {
        controls.push(Control::RgbButton {
            id: "page",
            index: 0x07 + i,
        });
    }
    for i in 0..3u8 {
        controls.push(Control::Encoder {
            id: "top-left",
            index: 0x01 + i,
        });
    }
    for i in 0..3u8 {
        controls.push(Control::Encoder {
            id: "top-right",
            index: 0x04 + i,
        });
    }
    for (index, id) in ROUND_BUTTONS {
        controls.push(Control::RgbButton { id, index });
    }
    for y in 0..3u16 {
        for x in 0..4u16 {
            controls.push(Control::LcdButton {
                id: "grid",
                index: 0,
                x: x * 90,
                y: y * 90,
            });
        }
    }
    controls.push(Control::LcdSegment { id: "left" });
    controls.push(Control::LcdSegment { id: "right" });
    controls.push(Control::Wheel);
    controls.push(Control::TouchStrip);

    ConsoleDescriptor {
        model: ConsoleModel::LoupedeckCt,
        name: "Loupedeck CT",
        grid_cols: 4,
        grid_rows: 3,
        center: DisplayGeometry::LIVE_CENTER,
        strip: Some(DisplayGeometry::LIVE_STRIP),
        wheel: Some(DisplayGeometry::CT_WHEEL),
        center_endian: PixelEndian::Le,
        strip_endian: PixelEndian::Le,
        wheel_endian: PixelEndian::Be,
        haptics: true,
        controls,
    }
}

/// Loupedeck Live: 3×4 LCD grid, 6 encoders, 8 RGB page buttons, 2 side strips, haptics.
#[must_use]
pub fn live() -> ConsoleDescriptor {
    let mut controls = Vec::new();
    for i in 0..8u8 {
        controls.push(Control::RgbButton {
            id: "page",
            index: 0x07 + i,
        });
    }
    for i in 0..3u8 {
        controls.push(Control::Encoder {
            id: "top-left",
            index: 0x01 + i,
        });
    }
    for i in 0..3u8 {
        controls.push(Control::Encoder {
            id: "top-right",
            index: 0x04 + i,
        });
    }
    for y in 0..3u16 {
        for x in 0..4u16 {
            controls.push(Control::LcdButton {
                id: "grid",
                index: 0,
                x: x * 90,
                y: y * 90,
            });
        }
    }
    controls.push(Control::LcdSegment { id: "left" });
    controls.push(Control::LcdSegment { id: "right" });

    ConsoleDescriptor {
        model: ConsoleModel::LoupedeckLive,
        name: "Loupedeck Live",
        grid_cols: 4,
        grid_rows: 3,
        center: DisplayGeometry::LIVE_CENTER,
        strip: Some(DisplayGeometry::LIVE_STRIP),
        wheel: None,
        center_endian: PixelEndian::Le,
        strip_endian: PixelEndian::Le,
        wheel_endian: PixelEndian::Le,
        haptics: true,
        controls,
    }
}

/// Loupedeck Live S: 3×5 LCD touch grid, 2 encoders, 4 RGB buttons, haptics.
#[must_use]
pub fn live_s() -> ConsoleDescriptor {
    let mut controls = Vec::new();
    for i in 0..4u8 {
        controls.push(Control::RgbButton {
            id: "button",
            index: 0x07 + i,
        });
    }
    for i in 0..2u8 {
        controls.push(Control::Encoder {
            id: "left",
            index: 0x01 + i,
        });
    }
    for y in 0..3u16 {
        for x in 0..5u16 {
            controls.push(Control::LcdButton {
                id: "grid",
                index: 0,
                x: x * 90,
                y: y * 90,
            });
        }
    }

    ConsoleDescriptor {
        model: ConsoleModel::LoupedeckLiveS,
        name: "Loupedeck Live S",
        grid_cols: 5,
        grid_rows: 3,
        center: DisplayGeometry::LIVE_S_CENTER,
        strip: None,
        wheel: None,
        center_endian: PixelEndian::Le,
        strip_endian: PixelEndian::Le,
        wheel_endian: PixelEndian::Le,
        haptics: true,
        controls,
    }
}

/// Razer Stream Controller: hardware-identical layout to Loupedeck Live.
#[must_use]
pub fn razer_stream_controller() -> ConsoleDescriptor {
    let mut desc = live();
    desc.model = ConsoleModel::RazerStreamController;
    desc.name = "Razer Stream Controller";
    desc
}

/// Razer Stream Controller X: 3×5 LCD buttons, no encoders, no side strips.
#[must_use]
pub fn razer_stream_controller_x() -> ConsoleDescriptor {
    let mut controls = Vec::new();
    for y in 0..3u16 {
        for x in 0..5u16 {
            controls.push(Control::LcdButton {
                id: "grid",
                index: 0,
                x: x * 90,
                y: y * 90,
            });
        }
    }
    ConsoleDescriptor {
        model: ConsoleModel::RazerStreamControllerX,
        name: "Razer Stream Controller X",
        grid_cols: 5,
        grid_rows: 3,
        center: DisplayGeometry::LIVE_S_CENTER,
        strip: None,
        wheel: None,
        center_endian: PixelEndian::Le,
        strip_endian: PixelEndian::Le,
        wheel_endian: PixelEndian::Le,
        haptics: false,
        controls,
    }
}

/// Logitech MX Creative Console (Keypad 3×3 LCD + 2 paging keys + Dialpad).
#[must_use]
pub fn mx_creative_console() -> ConsoleDescriptor {
    let mut controls = Vec::new();
    for y in 0..3u16 {
        for x in 0..3u16 {
            controls.push(Control::LcdButton {
                id: "grid",
                index: 0,
                x: x * 118,
                y: y * 118,
            });
        }
    }
    controls.push(Control::RgbButton {
        id: "page-prev",
        index: 0x01,
    });
    controls.push(Control::RgbButton {
        id: "page-next",
        index: 0x02,
    });
    controls.push(Control::Encoder {
        id: "dial",
        index: 0x01,
    });
    controls.push(Control::Encoder {
        id: "roller",
        index: 0x02,
    });
    ConsoleDescriptor {
        model: ConsoleModel::MxCreativeConsole,
        name: "Logitech MX Creative Console",
        grid_cols: 3,
        grid_rows: 3,
        center: DisplayGeometry {
            width: 354,
            height: 354,
            x_padding: 0,
            y_padding: 0,
            column_gap: 0,
            row_gap: 0,
            lcd_key_size: 118,
        },
        strip: None,
        wheel: None,
        center_endian: PixelEndian::Le,
        strip_endian: PixelEndian::Le,
        wheel_endian: PixelEndian::Le,
        haptics: false,
        controls,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ct_v2_descriptor_capabilities_match_hardware() {
        let caps = ct_v2().capabilities();
        assert_eq!(caps.grid_cols, 4);
        assert_eq!(caps.grid_rows, 3);
        assert_eq!(caps.side_strips, 2);
        assert_eq!(caps.encoders, 6);
        assert!(caps.has_wheel);
        assert_eq!(caps.rgb_buttons, 20);
        assert!(caps.haptics);
    }

    #[test]
    fn live_s_and_mx_descriptors_report_expected_grids() {
        let live_s_caps = descriptor_for(ConsoleModel::LoupedeckLiveS).capabilities();
        assert_eq!((live_s_caps.grid_cols, live_s_caps.grid_rows), (5, 3));
        assert_eq!(live_s_caps.encoders, 2);
        assert!(!live_s_caps.has_wheel);

        let mx_caps = descriptor_for(ConsoleModel::MxCreativeConsole).capabilities();
        assert_eq!((mx_caps.grid_cols, mx_caps.grid_rows), (3, 3));
        assert_eq!(mx_caps.encoders, 2);
    }

    #[test]
    fn button_name_covers_every_round_button_and_rejects_other_controls() {
        let expected = [
            (0x0F, "home"),
            (0x10, "undo"),
            (0x11, "keyboard"),
            (0x12, "return"),
            (0x13, "save"),
            (0x14, "fn-left"),
            (0x15, "up"),
            (0x16, "left"),
            (0x17, "fn-right"),
            (0x18, "down"),
            (0x19, "right"),
            (0x1A, "blank"),
        ];
        for (control, name) in expected {
            assert_eq!(button_name(control), Some(name), "control {control:#04x}");
        }
        for control in 0x00..=0x0E {
            assert_eq!(button_name(control), None, "control {control:#04x}");
        }
        for control in 0x1B..=u8::MAX {
            assert_eq!(button_name(control), None, "control {control:#04x}");
        }

        // The descriptor and the resolver read the same table.
        let from_descriptor: Vec<_> = ct_v2()
            .controls
            .iter()
            .filter_map(|ctrl| match ctrl {
                Control::RgbButton { id, index } if *index >= 0x0F => Some((*index, *id)),
                _ => None,
            })
            .collect();
        assert_eq!(from_descriptor, expected.to_vec());
    }

    #[test]
    fn rgb888_to_rgb565_handles_endianness_and_validation() {
        let little = rgb888_to_rgb565(&[0xFF, 0x00, 0x00], PixelEndian::Le).unwrap();
        let big = rgb888_to_rgb565(&[0xFF, 0x00, 0x00], PixelEndian::Be).unwrap();
        assert_eq!(little, vec![0x00, 0xF8]);
        assert_eq!(big, vec![0xF8, 0x00]);
        assert_eq!(
            rgb888_to_rgb565(&[0xFF, 0x00], PixelEndian::Le),
            Err(CommandError::RgbNotMultipleOfThree(2))
        );
    }
}
