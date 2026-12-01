//! High-level console device: transaction bookkeeping over any [`Connection`].

use std::collections::HashMap;

use thiserror::Error;

use crate::commands::{Command, CommandError};
use crate::events::{DeviceEvent, EventParseError};
use crate::frame::{DecodeError, DeviceFrame, HostFrame};
use crate::transport::Connection;

/// Device-level errors.
#[derive(Debug, Error)]
pub enum DeviceError {
    #[error("io: {0}")]
    Io(#[from] std::io::Error),
    #[error("decode: {0}")]
    Decode(#[from] DecodeError),
    #[error("event parse: {0}")]
    EventParse(#[from] EventParseError),
    #[error("invalid command: {0}")]
    InvalidCommand(#[from] CommandError),
    #[error("unknown transaction {0}")]
    UnknownTransaction(u8),
}

/// What one [`Device::recv`] call produced.
#[derive(Debug, PartialEq, Eq)]
pub enum Recv {
    Event(DeviceEvent),
    Ack {
        transaction: u8,
        command: Command,
        payload: Vec<u8>,
    },
}

/// A Loupedeck-family device over any [`Connection`].
pub struct Device<C: Connection> {
    conn: C,
    next_transaction: u8,
    pending: HashMap<u8, Command>,
}

impl<C: Connection> Device<C> {
    #[must_use]
    pub fn new(conn: C) -> Self {
        Self {
            conn,
            next_transaction: 0,
            pending: HashMap::new(),
        }
    }

    /// Mutable access to the underlying connection.
    pub fn connection_mut(&mut self) -> &mut C {
        &mut self.conn
    }

    const fn allocate_transaction(&mut self) -> u8 {
        self.next_transaction = (self.next_transaction % 255) + 1;
        self.next_transaction
    }

    /// Encode and send a command, tracking its transaction ID.
    pub fn send(&mut self, command: Command) -> Result<u8, DeviceError> {
        command.validate()?;
        let transaction = self.allocate_transaction();
        let frame = HostFrame {
            command: command.id(),
            transaction,
            payload: command.encode_payload(),
        };
        self.conn.send(&frame.encode())?;
        self.pending.insert(transaction, command);
        Ok(transaction)
    }

    /// Read one device frame; returns either an unsolicited event or a transaction ack.
    pub fn recv(&mut self) -> Result<Recv, DeviceError> {
        let bytes = self.conn.recv()?;
        let frame = DeviceFrame::decode(&bytes)?;
        if frame.transaction == 0 {
            let event = DeviceEvent::parse(frame.header, &frame.payload)?;
            Ok(Recv::Event(event))
        } else {
            self.pending.remove(&frame.transaction).map_or(
                Err(DeviceError::UnknownTransaction(frame.transaction)),
                |command| {
                    Ok(Recv::Ack {
                        transaction: frame.transaction,
                        command,
                        payload: frame.payload,
                    })
                },
            )
        }
    }

    /// Number of transactions currently awaiting an ack.
    #[must_use]
    pub fn pending_count(&self) -> usize {
        self.pending.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::transport::MockTransport;

    #[test]
    fn send_and_recv_correlates_transactions_and_events() {
        let mut dev = Device::new(MockTransport::new());
        let txn = dev.send(Command::GetVersion).unwrap();
        assert_eq!(txn, 1);
        assert_eq!(dev.pending_count(), 1);

        // Unsolicited press event
        dev.connection_mut()
            .queue_incoming(vec![0x05, 0x00, 0x00, 0x07, 0x00]);
        // Ack for txn 1
        dev.connection_mut()
            .queue_incoming(vec![0x05, 0x07, 0x01, 0x02, 0x05]);

        assert_eq!(
            dev.recv().unwrap(),
            Recv::Event(DeviceEvent::Press {
                control: 0x07,
                down: true,
            })
        );
        assert_eq!(
            dev.recv().unwrap(),
            Recv::Ack {
                transaction: 1,
                command: Command::GetVersion,
                payload: vec![0x02, 0x05],
            }
        );
        assert_eq!(dev.pending_count(), 0);
    }
}
