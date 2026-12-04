//! Device-to-host event parsing.

use thiserror::Error;

/// Touch or wheel-touch lifecycle.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TouchPhase {
    Move,
    End,
}

/// A parsed device event.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DeviceEvent {
    /// Physical button or encoder pressed/released.
    Press {
        /// Encoded control ID (`0` = the CT wheel press).
        control: u8,
        down: bool,
    },
    /// Knob/wheel rotation, signed delta.
    Rotate { control: u8, delta: i8 },
    /// Touch surface or wheel touch event.
    Touch {
        phase: TouchPhase,
        wheel: bool,
        x: u16,
        y: u16,
        id: u8,
    },
    /// Capacitive touch strip event (the undrawn margin above the top tile row of
    /// the Loupedeck CT main display).
    ///
    /// The CT does not emit a distinct event header for a strip; it reports touches
    /// on the main display (headers 0x4D/0x6D). This variant is emitted by
    /// `DeviceEvent::parse` when a grid touch has `y < STRIP_Y_THRESHOLD`. The
    /// threshold is [`MAIN_GRID_TOP_Y`], the first row any tile is drawn on, so the
    /// band is only the margin no tile occupies and never part of a tile.
    TouchStrip { phase: TouchPhase, x: u16, id: u8 },
}

/// Y coordinate of the top edge of the first tile row on the CT main display.
///
/// `openlogi-agent-core` draws the top tile row starting at this row. The touch
/// strip heuristic in [`DeviceEvent::parse`] treats only the rows above it as
/// strip, so this constant is the single place the two agree on.
pub const MAIN_GRID_TOP_Y: u16 = 5;

/// Y-coordinate threshold (exclusive) below which a main-display touch is classified
/// as a touch-strip touch.
///
/// It is the top edge of the drawn tile grid: tiles fill the display from
/// [`MAIN_GRID_TOP_Y`] down, so the strip is the margin above them and nothing
/// else. A wider band would sit on top of tiles 0-3 and swallow their touches.
const STRIP_Y_THRESHOLD: u16 = MAIN_GRID_TOP_Y;

/// Errors when parsing an unsolicited device frame (`transaction == 0`).
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum EventParseError {
    /// Header byte is not one of the documented event headers.
    #[error("unknown console event header 0x{0:02x}")]
    UnknownHeader(u8),
    /// Payload shorter than the event's documented minimum.
    #[error("console event payload too short")]
    PayloadTooShort,
}

impl DeviceEvent {
    /// Parse the payload of a device frame whose header is a known event header.
    pub fn parse(header: u8, payload: &[u8]) -> Result<Self, EventParseError> {
        match header {
            0x00 => {
                if payload.len() < 2 {
                    return Err(EventParseError::PayloadTooShort);
                }
                Ok(Self::Press {
                    control: payload[0],
                    down: payload[1] == 0x00,
                })
            }
            0x01 => {
                if payload.len() < 2 {
                    return Err(EventParseError::PayloadTooShort);
                }
                Ok(Self::Rotate {
                    control: payload[0],
                    delta: payload[1].cast_signed(),
                })
            }
            0x4D | 0x6D => {
                if payload.len() < 6 {
                    return Err(EventParseError::PayloadTooShort);
                }
                let x = u16::from_be_bytes([payload[1], payload[2]]);
                let y = u16::from_be_bytes([payload[3], payload[4]]);
                let id = payload[5];
                let phase = if header == 0x4D {
                    TouchPhase::Move
                } else {
                    TouchPhase::End
                };
                // Heuristic: the CT does not emit a dedicated strip header; touches in
                // the margin above the drawn tile grid (y < STRIP_Y_THRESHOLD) are
                // classified as strip.
                if y < STRIP_Y_THRESHOLD {
                    Ok(Self::TouchStrip { phase, x, id })
                } else {
                    Ok(Self::Touch {
                        phase,
                        wheel: false,
                        x,
                        y,
                        id,
                    })
                }
            }
            0x52 | 0x72 => {
                if payload.len() < 6 {
                    return Err(EventParseError::PayloadTooShort);
                }
                Ok(Self::Touch {
                    phase: if header == 0x52 {
                        TouchPhase::Move
                    } else {
                        TouchPhase::End
                    },
                    wheel: true,
                    x: u16::from_be_bytes([payload[1], payload[2]]),
                    y: u16::from_be_bytes([payload[3], payload[4]]),
                    id: payload[5],
                })
            }
            other => Err(EventParseError::UnknownHeader(other)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn press_and_rotate_parse_correctly() {
        assert_eq!(
            DeviceEvent::parse(0x00, &[0x07, 0x00]).unwrap(),
            DeviceEvent::Press {
                control: 0x07,
                down: true,
            }
        );
        assert_eq!(
            DeviceEvent::parse(0x01, &[0x01, 0xFF]).unwrap(),
            DeviceEvent::Rotate {
                control: 0x01,
                delta: -1,
            }
        );
    }

    #[test]
    fn touch_and_wheel_parse_coordinates() {
        let payload = [0x00, 0x01, 0x2C, 0x00, 0x5A, 0x03];
        assert_eq!(
            DeviceEvent::parse(0x4D, &payload).unwrap(),
            DeviceEvent::Touch {
                phase: TouchPhase::Move,
                wheel: false,
                x: 300,
                y: 90,
                id: 3,
            }
        );
        assert!(matches!(
            DeviceEvent::parse(0x72, &payload).unwrap(),
            DeviceEvent::Touch {
                phase: TouchPhase::End,
                wheel: true,
                ..
            }
        ));
    }

    #[test]
    fn touch_strip_parses_when_y_below_threshold() {
        // y = 0x0004 = 4 (< 5): inside the margin above the top tile row -> strip
        let payload = [0x00, 0x01, 0x2C, 0x00, 0x04, 0x05];
        assert_eq!(
            DeviceEvent::parse(0x4D, &payload).unwrap(),
            DeviceEvent::TouchStrip {
                phase: TouchPhase::Move,
                x: 300,
                id: 5,
            }
        );
        // y = 4, header 0x6D (End) -> strip End
        assert_eq!(
            DeviceEvent::parse(0x6D, &payload).unwrap(),
            DeviceEvent::TouchStrip {
                phase: TouchPhase::End,
                x: 300,
                id: 5,
            }
        );
    }

    #[test]
    fn top_tile_row_touches_are_grid_touches_not_strip() {
        // The top tile row is drawn from `MAIN_GRID_TOP_Y` (5) down to 85. A touch
        // anywhere inside it belongs to the tile: classifying it as strip steals
        // the top of tiles 0-3.
        for y in [5u16, 20, 39, 84] {
            let payload = [
                0x00,
                0x00,
                0x64,
                u8::try_from(y >> 8).unwrap(),
                u8::try_from(y & 0xFF).unwrap(),
                0x05,
            ];
            for header in [0x4D, 0x6D] {
                assert_eq!(
                    DeviceEvent::parse(header, &payload).unwrap(),
                    DeviceEvent::Touch {
                        phase: if header == 0x4D {
                            TouchPhase::Move
                        } else {
                            TouchPhase::End
                        },
                        wheel: false,
                        x: 100,
                        y,
                        id: 5,
                    },
                    "y={y} header={header:#04x} lies inside the drawn top tile row"
                );
            }
        }
    }

    #[test]
    fn touch_strip_y_at_threshold_is_regular_touch() {
        // y = 0x0005 = 5 (== threshold, the top tile row's first row) -> regular grid touch
        let payload = [0x00, 0x01, 0x2C, 0x00, 0x05, 0x05];
        assert!(matches!(
            DeviceEvent::parse(0x4D, &payload).unwrap(),
            DeviceEvent::Touch {
                phase: TouchPhase::Move,
                wheel: false,
                x: 300,
                y: 5,
                id: 5,
            }
        ));
    }

    #[test]
    fn touch_strip_y_above_threshold_is_regular_touch() {
        // y = 0x005A = 90 (> 5) -> regular grid touch
        let payload = [0x00, 0x01, 0x2C, 0x00, 0x5A, 0x03];
        assert!(matches!(
            DeviceEvent::parse(0x4D, &payload).unwrap(),
            DeviceEvent::Touch {
                phase: TouchPhase::Move,
                wheel: false,
                x: 300,
                y: 90,
                id: 3,
            }
        ));
    }
}
