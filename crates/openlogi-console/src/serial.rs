//! USB CDC serial transport — minimal RFC 6455 WebSocket client over 256,000 baud serial.

use std::io::{self, Read, Write};
use std::time::{Duration, Instant};

use crate::discovery::{ConsoleModel, identify};
use crate::transport::Connection;

/// Loupedeck serial baud rate.
pub const BAUD_RATE: u32 = 256_000;

/// Build the RFC 6455 HTTP upgrade request for a 24-char base64 key.
#[must_use]
pub fn ws_upgrade_request(key: &str) -> String {
    format!(
        "GET /index.html HTTP/1.1\r\nHost: loupedeck.com\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Key: {key}\r\nSec-WebSocket-Version: 13\r\n\r\n"
    )
}

/// Encode a masked client→server WebSocket binary frame (RFC 6455 §5.3).
#[must_use]
pub fn ws_masked_frame(payload: &[u8]) -> Vec<u8> {
    let low = u8::try_from(payload.len() & 0xFF).unwrap_or(0);
    let mask: [u8; 4] = [
        low.wrapping_mul(37) | 0x01,
        low.wrapping_mul(53) | 0x02,
        low.wrapping_mul(71) | 0x04,
        low.wrapping_mul(97) | 0x08,
    ];
    let mut out = Vec::with_capacity(payload.len() + 14);
    out.push(0x82);
    if let Ok(short_len) = u8::try_from(payload.len())
        && short_len <= 125
    {
        out.push(0x80 | short_len);
    } else if let Ok(med_len) = u16::try_from(payload.len()) {
        out.push(0x80 | 0x7E);
        out.extend_from_slice(&med_len.to_be_bytes());
    } else {
        out.push(0x80 | 0x7F);
        out.extend_from_slice(&(payload.len() as u64).to_be_bytes());
    }
    out.extend_from_slice(&mask);
    for (i, &b) in payload.iter().enumerate() {
        out.push(b ^ mask[i % 4]);
    }
    out
}

/// Stream accumulator for device→host bytes: parses unmasked WS binary frames.
#[derive(Debug, Default)]
pub struct WsFrameBuffer {
    buf: Vec<u8>,
}

impl WsFrameBuffer {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Feed raw serial bytes and yield every complete WebSocket binary payload.
    pub fn feed(&mut self, bytes: &[u8]) -> Vec<Vec<u8>> {
        self.buf.extend_from_slice(bytes);
        let mut out = Vec::new();
        while let Some(payload) = self.next_frame() {
            out.push(payload);
        }
        out
    }

    fn next_frame(&mut self) -> Option<Vec<u8>> {
        loop {
            let start = self.buf.iter().position(|&b| b == 0x82)?;
            if start > 0 {
                self.buf.drain(..start);
            }
            if self.buf.len() < 2 {
                return None;
            }
            let b1 = self.buf[1];
            if b1 & 0x80 != 0 {
                let plen = usize::from(b1 & 0x7F);
                if self.buf.len() < 2 + plen {
                    return None;
                }
                let payload = self.buf[2..2 + plen].to_vec();
                self.buf.drain(..2 + plen);
                return Some(payload);
            }
            let (hlen, plen) = ws_len(&self.buf[1..])?;
            if hlen == 0 {
                self.buf.drain(..10);
                continue;
            }
            let total = 1 + hlen + plen;
            if self.buf.len() < total {
                return None;
            }
            let payload = self.buf[total - plen..total].to_vec();
            self.buf.drain(..total);
            return Some(payload);
        }
    }
}

fn ws_len(bytes: &[u8]) -> Option<(usize, usize)> {
    let &b = bytes.first()?;
    if b & 0x80 != 0 {
        return Some((1, usize::from(b & 0x7F)));
    }
    match b {
        0..=125 => Some((1, usize::from(b))),
        126 => {
            if bytes.len() < 3 {
                return None;
            }
            Some((3, usize::from(u16::from_be_bytes([bytes[1], bytes[2]]))))
        }
        127 => {
            if bytes.len() < 9 {
                return None;
            }
            let n = u64::from_be_bytes([
                bytes[1], bytes[2], bytes[3], bytes[4], bytes[5], bytes[6], bytes[7], bytes[8],
            ]);
            if n > 1024 * 1024 {
                return Some((0, 0));
            }
            let len = usize::try_from(n).ok()?;
            Some((9, len))
        }
        _ => None,
    }
}

/// Discovered USB serial console device.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiscoveredConsole {
    pub port_name: String,
    pub model: ConsoleModel,
    pub serial_number: Option<String>,
}

/// Enumerate attached Loupedeck/Razer serial consoles.
#[must_use]
pub fn find_devices() -> Vec<DiscoveredConsole> {
    let Ok(ports) = serialport::available_ports() else {
        return Vec::new();
    };
    let mut found = Vec::new();
    for info in ports {
        #[cfg(target_os = "macos")]
        if info.port_name.starts_with("/dev/tty.") {
            continue;
        }
        if let serialport::SerialPortType::UsbPort(usb) = info.port_type
            && let Some(model) = identify(usb.vid, usb.pid)
            && model != ConsoleModel::MxCreativeConsole
        {
            found.push(DiscoveredConsole {
                port_name: info.port_name,
                model,
                serial_number: usb.serial_number,
            });
        }
    }
    found
}

/// Active WebSocket-over-serial connection to a Loupedeck console.
pub struct SerialConnection {
    port: Box<dyn serialport::SerialPort>,
    rx: WsFrameBuffer,
    queued: std::collections::VecDeque<Vec<u8>>,
}

impl SerialConnection {
    /// Open and perform the RFC 6455 HTTP upgrade handshake.
    pub fn open(port_name: &str) -> io::Result<Self> {
        let mut port = serialport::new(port_name, BAUD_RATE)
            .timeout(Duration::from_millis(50))
            .open()
            .map_err(io::Error::other)?;
        let _ = port.write_data_terminal_ready(true);
        let req = ws_upgrade_request("dGhlIHNhbXBsZSBub25jZQ==");
        port.write_all(req.as_bytes())?;
        port.flush()?;
        let deadline = Instant::now() + Duration::from_secs(2);
        let mut hdr = Vec::new();
        let mut tmp = [0u8; 256];
        while Instant::now() < deadline {
            match port.read(&mut tmp) {
                Ok(0) => {}
                Ok(n) => {
                    hdr.extend_from_slice(&tmp[..n]);
                    if hdr.windows(4).any(|w| w == b"\r\n\r\n") {
                        break;
                    }
                }
                Err(e) if e.kind() == io::ErrorKind::TimedOut => {}
                Err(e) => return Err(e),
            }
        }
        Ok(Self {
            port,
            rx: WsFrameBuffer::new(),
            queued: std::collections::VecDeque::new(),
        })
    }

    /// Open directly without sending a fresh upgrade (for already-upgraded sessions).
    pub fn open_direct(port_name: &str) -> io::Result<Self> {
        let port = serialport::new(port_name, BAUD_RATE)
            .timeout(Duration::from_millis(50))
            .open()
            .map_err(io::Error::other)?;
        Ok(Self {
            port,
            rx: WsFrameBuffer::new(),
            queued: std::collections::VecDeque::new(),
        })
    }

    /// Non-blocking poll for any incoming frames.
    pub fn poll_frames(&mut self) -> io::Result<Vec<Vec<u8>>> {
        let mut tmp = [0u8; 4096];
        match self.port.read(&mut tmp) {
            Ok(0) => Ok(Vec::new()),
            Ok(n) => Ok(self.rx.feed(&tmp[..n])),
            Err(e) if e.kind() == io::ErrorKind::TimedOut => Ok(Vec::new()),
            Err(e) => Err(e),
        }
    }
}

impl Connection for SerialConnection {
    fn send(&mut self, data: &[u8]) -> io::Result<()> {
        let framed = ws_masked_frame(data);
        self.port.write_all(&framed)?;
        self.port.flush()
    }

    fn recv(&mut self) -> io::Result<Vec<u8>> {
        if let Some(pkt) = self.queued.pop_front() {
            return Ok(pkt);
        }
        let frames = self.poll_frames()?;
        for f in frames {
            self.queued.push_back(f);
        }
        self.queued
            .pop_front()
            .ok_or_else(|| io::Error::new(io::ErrorKind::WouldBlock, "no frame ready"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ws_masked_frame_sets_fin_binary_and_mask_bit() {
        let f = ws_masked_frame(&[0x03, 0x07, 0x01]);
        assert_eq!(f[0], 0x82);
        assert_eq!(f[1], 0x80 | 3);
        assert_eq!(f.len(), 2 + 4 + 3);
    }

    #[test]
    fn ws_frame_buffer_reassembles_fragmented_frames() {
        let mut buf = WsFrameBuffer::new();
        assert!(buf.feed(&[0x00, 0xFF, 0x82, 0x03, 0xAA]).is_empty());
        let out = buf.feed(&[0xBB, 0xCC]);
        assert_eq!(out, vec![vec![0xAA, 0xBB, 0xCC]]);
    }
}
