//! Frame encode/decode for the Loupedeck serial/HID wire format.

use thiserror::Error;

/// A host-to-device frame.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostFrame {
    /// Command byte (see [`crate::commands`]).
    pub command: u8,
    /// Transaction ID, `1..=255`, never `0`.
    pub transaction: u8,
    pub payload: Vec<u8>,
}

impl HostFrame {
    /// Encode into wire bytes: `[len][cmd][txn][payload…]`.
    #[must_use]
    pub fn encode(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(self.payload.len() + 3);
        let total = 3 + self.payload.len();
        let len_byte = u8::try_from(total).unwrap_or(0xFF);
        out.push(len_byte);
        out.push(self.command);
        out.push(self.transaction);
        out.extend_from_slice(&self.payload);
        out
    }
}

/// A device-to-host frame (event or transaction ack).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeviceFrame {
    /// Event header byte when `transaction == 0`, otherwise echoed ack context.
    pub header: u8,
    /// `0` for unsolicited events, otherwise the transaction this answers.
    pub transaction: u8,
    pub payload: Vec<u8>,
}

/// Decode failure modes.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum DecodeError {
    /// Fewer bytes than the smallest possible frame.
    #[error("device frame too short")]
    TooShort,
    /// The declared length byte did not match the buffer length.
    #[error("device frame length mismatch")]
    LengthMismatch,
}

impl DeviceFrame {
    /// Decode a bare Loupedeck frame `[len][header][txn][payload…]`.
    pub fn decode(buf: &[u8]) -> Result<Self, DecodeError> {
        let Some(&first) = buf.first() else {
            return Err(DecodeError::TooShort);
        };
        let len = usize::from(first);
        if len != buf.len() {
            return Err(DecodeError::LengthMismatch);
        }
        if buf.len() < 3 {
            return Err(DecodeError::TooShort);
        }
        Ok(Self {
            header: buf[1],
            transaction: buf[2],
            payload: buf[3..].to_vec(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn host_frame_encodes_length_command_transaction_payload() {
        let f = HostFrame {
            command: 0x09,
            transaction: 1,
            payload: vec![100],
        };
        assert_eq!(f.encode(), vec![0x04, 0x09, 0x01, 100]);
    }

    #[test]
    fn host_frame_large_payload_uses_ff_length() {
        let f = HostFrame {
            command: 0x10,
            transaction: 2,
            payload: vec![0; 300],
        };
        let encoded = f.encode();
        assert_eq!(encoded[0], 0xFF);
        assert_eq!(encoded.len(), 303);
    }

    #[test]
    fn device_frame_bare_roundtrip() {
        let wire = [0x06, 0x00, 0x2A, 0x01, 0x00, 0x01];
        let f = DeviceFrame::decode(&wire).unwrap();
        assert_eq!(f.header, 0x00);
        assert_eq!(f.transaction, 0x2A);
        assert_eq!(f.payload, vec![0x01, 0x00, 0x01]);
    }

    #[test]
    fn device_frame_rejects_short_and_mismatched() {
        assert_eq!(DeviceFrame::decode(&[]), Err(DecodeError::TooShort));
        assert_eq!(DeviceFrame::decode(&[0x02, 0x00]), Err(DecodeError::TooShort));
        assert_eq!(
            DeviceFrame::decode(&[0x06, 0x00, 0x2A, 0x01, 0x00]),
            Err(DecodeError::LengthMismatch)
        );
    }
}
