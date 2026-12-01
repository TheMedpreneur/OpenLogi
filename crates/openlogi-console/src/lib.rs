//! Loupedeck and creative console protocol, multi-model descriptors, RGB565
//! rendering, profile/preset management, and localhost app bridge client.
//!
//! Protocol core is hardware-agnostic: [`transport::Connection`] is a trait, so
//! unit and integration tests run without attached hardware via
//! [`transport::MockTransport`].

pub mod bridge;
pub mod commands;
pub mod device;
pub mod discovery;
pub mod display;
pub mod events;
pub mod face_render;
pub mod frame;
pub mod models;
pub mod profile;
pub mod render;
#[cfg(feature = "serial")]
pub mod serial;
pub mod transport;

pub use commands::{Command, CommandError, CommandId, VibratePattern};
pub use device::{Device, DeviceError, Recv};
pub use discovery::{ConsoleModel, DeviceIdentity, KNOWN_DEVICES, identify};
pub use display::{DisplayGeometry, DisplayId, DisplayQuad};
pub use events::{DeviceEvent, EventParseError, TouchPhase};
pub use frame::{DecodeError, DeviceFrame, HostFrame};
pub use models::{ConsoleDescriptor, Control, PixelEndian, descriptor_for};
pub use transport::{Connection, MockTransport};

/// USB vendor and product IDs for supported creative console families.
pub mod ids {
    /// Loupedeck USB vendor ID.
    pub const VENDOR_LOUPEDECK: u16 = 0x2EC2;
    /// Razer USB vendor ID (Stream Controller family).
    pub const VENDOR_RAZER: u16 = 0x1532;
    /// Logitech USB vendor ID (MX Creative Console family).
    pub const VENDOR_LOGITECH: u16 = 0x046D;
    /// Razer Stream Controller product ID.
    pub const PRODUCT_RAZER_STREAM_CONTROLLER: u16 = 0x0D06;
    /// Razer Stream Controller X product ID.
    pub const PRODUCT_RAZER_STREAM_CONTROLLER_X: u16 = 0x0D09;
    /// Logitech MX Creative Keypad product ID (reference).
    pub const PRODUCT_MX_CREATIVE_KEYPAD: u16 = 0xBC00;
}
