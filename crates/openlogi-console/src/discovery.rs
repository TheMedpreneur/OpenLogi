//! Device discovery constants and USB identity table.

use serde::{Deserialize, Serialize};

/// A USB identity supported by the console driver family.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DeviceIdentity {
    pub vendor_id: u16,
    pub product_id: u16,
    pub model: ConsoleModel,
}

/// Known creative console hardware models.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ConsoleModel {
    LoupedeckCt,
    LoupedeckLive,
    LoupedeckLiveS,
    RazerStreamController,
    RazerStreamControllerX,
    /// Future HID++ keypad/dialpad family (protocol boundary reserved).
    MxCreativeConsole,
}

impl ConsoleModel {
    /// Human-readable display name.
    #[must_use]
    pub const fn display_name(self) -> &'static str {
        match self {
            Self::LoupedeckCt => "Loupedeck CT",
            Self::LoupedeckLive => "Loupedeck Live",
            Self::LoupedeckLiveS => "Loupedeck Live S",
            Self::RazerStreamController => "Razer Stream Controller",
            Self::RazerStreamControllerX => "Razer Stream Controller X",
            Self::MxCreativeConsole => "Logitech MX Creative Console",
        }
    }

    /// Stable driver identifier for `StandaloneDevice::driver_id`.
    #[must_use]
    pub const fn driver_id(self) -> &'static str {
        match self {
            Self::MxCreativeConsole => "mx-creative-console",
            _ => "loupedeck-serial",
        }
    }
}

/// Supported USB vendor/product pairs.
pub const KNOWN_DEVICES: &[DeviceIdentity] = &[
    DeviceIdentity {
        vendor_id: crate::ids::VENDOR_LOUPEDECK,
        product_id: 0x0003,
        model: ConsoleModel::LoupedeckCt,
    },
    DeviceIdentity {
        vendor_id: crate::ids::VENDOR_LOUPEDECK,
        product_id: 0x0007,
        model: ConsoleModel::LoupedeckCt,
    },
    DeviceIdentity {
        vendor_id: crate::ids::VENDOR_LOUPEDECK,
        product_id: 0x0004,
        model: ConsoleModel::LoupedeckLive,
    },
    DeviceIdentity {
        vendor_id: crate::ids::VENDOR_LOUPEDECK,
        product_id: 0x0006,
        model: ConsoleModel::LoupedeckLiveS,
    },
    DeviceIdentity {
        vendor_id: crate::ids::VENDOR_RAZER,
        product_id: crate::ids::PRODUCT_RAZER_STREAM_CONTROLLER,
        model: ConsoleModel::RazerStreamController,
    },
    DeviceIdentity {
        vendor_id: crate::ids::VENDOR_RAZER,
        product_id: crate::ids::PRODUCT_RAZER_STREAM_CONTROLLER_X,
        model: ConsoleModel::RazerStreamControllerX,
    },
    DeviceIdentity {
        vendor_id: crate::ids::VENDOR_LOGITECH,
        product_id: crate::ids::PRODUCT_MX_CREATIVE_KEYPAD,
        model: ConsoleModel::MxCreativeConsole,
    },
];

/// Identify a console model by USB vendor and product ID.
#[must_use]
pub fn identify(vendor_id: u16, product_id: u16) -> Option<ConsoleModel> {
    KNOWN_DEVICES
        .iter()
        .find(|d| d.vendor_id == vendor_id && d.product_id == product_id)
        .map(|d| d.model)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identifies_ct_live_razer_and_mx() {
        assert_eq!(identify(0x2EC2, 0x0003), Some(ConsoleModel::LoupedeckCt));
        assert_eq!(identify(0x2EC2, 0x0007), Some(ConsoleModel::LoupedeckCt));
        assert_eq!(identify(0x2EC2, 0x0004), Some(ConsoleModel::LoupedeckLive));
        assert_eq!(identify(0x2EC2, 0x0006), Some(ConsoleModel::LoupedeckLiveS));
        assert_eq!(
            identify(0x1532, 0x0D06),
            Some(ConsoleModel::RazerStreamController)
        );
        assert_eq!(
            identify(0x046D, 0xBC00),
            Some(ConsoleModel::MxCreativeConsole)
        );
        assert_eq!(identify(0x0000, 0x0000), None);
    }
}
