//! Transport abstraction: a [`Connection`] carries framed bytes in both directions.

use std::collections::VecDeque;
use std::io;

/// Byte-level bidirectional connection to a console device.
pub trait Connection {
    /// Send one framed packet to the device.
    fn send(&mut self, data: &[u8]) -> io::Result<()>;
    /// Receive the next packet from the device.
    fn recv(&mut self) -> io::Result<Vec<u8>>;
}

/// In-memory transport for hardware-free tests.
#[derive(Debug, Default)]
pub struct MockTransport {
    /// Packets `recv` hands out in order.
    pub incoming: VecDeque<Vec<u8>>,
    /// Everything `send` received in order.
    pub sent: Vec<Vec<u8>>,
}

impl MockTransport {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Enqueue a simulated device-to-host packet.
    pub fn queue_incoming(&mut self, data: Vec<u8>) {
        self.incoming.push_back(data);
    }
}

impl Connection for MockTransport {
    fn send(&mut self, data: &[u8]) -> io::Result<()> {
        self.sent.push(data.to_vec());
        Ok(())
    }

    fn recv(&mut self) -> io::Result<Vec<u8>> {
        self.incoming
            .pop_front()
            .ok_or_else(|| io::Error::new(io::ErrorKind::WouldBlock, "no queued packet"))
    }
}
