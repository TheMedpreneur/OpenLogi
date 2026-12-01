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
}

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
                Ok(Self::Touch {
                    phase: if header == 0x4D {
                        TouchPhase::Move
                    } else {
                        TouchPhase::End
                    },
                    wheel: false,
                    x: u16::from_be_bytes([payload[1], payload[2]]),
                    y: u16::from_be_bytes([payload[3], payload[4]]),
                    id: payload[5],
                })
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
}
