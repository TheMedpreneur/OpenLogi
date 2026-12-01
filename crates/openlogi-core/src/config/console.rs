//! Configuration for standalone creative consoles (Loupedeck CT/Live, Razer Stream
//! Controller, and future MX Creative Console) and localhost app bridges.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

/// Declarative localhost TCP bridge endpoint (`127.0.0.1` only).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ConsoleBridgeEndpoint {
    /// Loopback TCP port (`127.0.0.1:<port>`).
    pub port: u16,
    /// When `true`, stay connected regardless of which app is in the foreground.
    #[serde(default)]
    pub ambient: bool,
}

/// Top-level `[console]` section of `config.toml`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ConsoleConfig {
    /// Whether `openlogi-agent` owns attached creative console serial/HID ports.
    /// Set to `false` during side-by-side transition if another app owns the port.
    #[serde(default = "default_true")]
    pub enabled: bool,
    /// Default console display brightness (`0..=100`).
    #[serde(default = "default_brightness")]
    pub brightness: u8,
    /// Enable device haptics on console triggers and alerts.
    #[serde(default = "default_true")]
    pub haptics: bool,
    /// Fan out rising-edge ambient bridge alerts (e.g. Prismfield `needs_you`) to
    /// haptic-capable OpenLogi mice (such as MX Master 4) in addition to the console.
    #[serde(default = "default_true")]
    pub haptic_fanout_to_mouse: bool,
    /// Optional override directory for console TOML profiles and `faces/*.png`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub profiles_dir: Option<String>,
    /// Data-driven localhost TCP bridge endpoints keyed by normalized app name.
    #[serde(default = "default_bridges")]
    pub bridges: BTreeMap<String, ConsoleBridgeEndpoint>,
}

const fn default_true() -> bool {
    true
}

const fn default_brightness() -> u8 {
    80
}

fn default_bridges() -> BTreeMap<String, ConsoleBridgeEndpoint> {
    BTreeMap::from([
        (
            "blender".to_string(),
            ConsoleBridgeEndpoint {
                port: 47710,
                ambient: false,
            },
        ),
        (
            "unrealeditor".to_string(),
            ConsoleBridgeEndpoint {
                port: 47711,
                ambient: false,
            },
        ),
        (
            "prismfield".to_string(),
            ConsoleBridgeEndpoint {
                port: 47712,
                ambient: true,
            },
        ),
        (
            "prismforge".to_string(),
            ConsoleBridgeEndpoint {
                port: 47713,
                ambient: true,
            },
        ),
    ])
}

impl Default for ConsoleConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            brightness: default_brightness(),
            haptics: true,
            haptic_fanout_to_mouse: true,
            profiles_dir: None,
            bridges: default_bridges(),
        }
    }
}

impl ConsoleConfig {
    /// Used by `#[serde(skip_serializing_if)]` to omit `[console]` when unmodified.
    #[must_use]
    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }
}
