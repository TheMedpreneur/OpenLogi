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
    /// Capacitive touch strip event (top edge of main display on Loupedeck CT).
    ///
    /// The CT does not emit a distinct event header for the strip; it reports touches
    /// on the main display (headers 0x4D/0x6D) with Y coordinates in the top ~40px band.
    /// This variant is emitted by `DeviceEvent::parse` when a grid touch has
    /// `y < STRIP_Y_THRESHOLD`. The threshold matches the CT's physical strip height
    /// (approximately 40px of the 260px main display height).
    TouchStrip {
        phase: TouchPhase,
        x: u16,
        id: u8,
    },
}

/// Y-coordinate threshold (exclusive) below which a main-display touch is classified
/// as a touch-strip touch. The Loupedeck CT main display is 260px tall; the top
/// capacitive strip occupies roughly the first 40px. Touches with `y < 40` are
/// treated as strip interactions.
const STRIP_Y_THRESHOLD: u16 = 40;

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
                // Heuristic: the CT does not emit a dedicated strip header; touches in the
                // top STRIP_Y_THRESHOLD pixels of the main display are classified as strip.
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
        // y = 0x0020 = 32 (< 40) -> strip
        let payload = [0x00, 0x01, 0x2C, 0x00, 0x20, 0x05];
        assert_eq!(
            DeviceEvent::parse(0x4D, &payload).unwrap(),
            DeviceEvent::TouchStrip {
                phase: TouchPhase::Move,
                x: 300,
                id: 5,
            }
        );
        // y = 0x0020 = 32, header 0x6D (End) -> strip End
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
    fn touch_strip_y_at_threshold_is_regular_touch() {
        // y = 0x0028 = 40 (== threshold) -> regular grid touch
        let payload = [0x00, 0x01, 0x2C, 0x00, 0x28, 0x05];
        assert!(matches!(
            DeviceEvent::parse(0x4D, &payload).unwrap(),
            DeviceEvent::Touch {
                phase: TouchPhase::Move,
                wheel: false,
                x: 300,
                y: 40,
                id: 5,
            }
        ));
    }

    #[test]
    fn touch_strip_y_above_threshold_is_regular_touch() {
        // y = 0x005A = 90 (> 40) -> regular grid touch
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
