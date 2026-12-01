//! Generic localhost TCP JSON-line bridge client (Blender, Unreal, Prismfield, or custom).
//!
//! Security boundary:
//! - Connects only to `127.0.0.1` loopback endpoints.
//! - Authenticates with a per-user shared secret (`~/.ct-studio/bridge-token` or
//!   `~/.config/openlogi/bridge-token`, mode `0600` on Unix) on the first JSON line.

use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Write};
use std::net::{IpAddr, Ipv4Addr, SocketAddr, TcpStream};
use std::path::PathBuf;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

/// Default localhost port for the Blender CT Bridge add-on.
pub const DEFAULT_BLENDER_PORT: u16 = 47710;
/// Default localhost port for the Unreal CT Bridge startup script (`m59` per-project only).
pub const DEFAULT_UNREAL_PORT: u16 = 47711;
/// Default localhost port for the ambient Prismfield activity bridge.
pub const DEFAULT_PRISMFIELD_PORT: u16 = 47712;
/// Default localhost port for the PrismForge 2D/2.5D rigging & animation studio bridge.
pub const DEFAULT_PRISMFORGE_PORT: u16 = 47713;

/// Declarative endpoint configuration for an external localhost bridge.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BridgeEndpoint {
    pub app: String,
    pub port: u16,
    /// When true, stay connected regardless of which application is in the foreground.
    #[serde(default)]
    pub ambient: bool,
}

/// Built-in default bridge table (data-driven; overridable from `config.toml`).
#[must_use]
pub fn default_endpoints() -> Vec<BridgeEndpoint> {
    vec![
        BridgeEndpoint {
            app: "blender".into(),
            port: DEFAULT_BLENDER_PORT,
            ambient: false,
        },
        BridgeEndpoint {
            app: "unrealeditor".into(),
            port: DEFAULT_UNREAL_PORT,
            ambient: false,
        },
        BridgeEndpoint {
            app: "prismfield".into(),
            port: DEFAULT_PRISMFIELD_PORT,
            ambient: true,
        },
        BridgeEndpoint {
            app: "prismforge".into(),
            port: DEFAULT_PRISMFORGE_PORT,
            ambient: true,
        },
    ]
}

/// Rising-edge haptic alert gate for numeric counters (such as Prismfield `needs_you`).
#[derive(Debug, Clone)]
pub struct AlertBuzzer {
    last_count: Option<u64>,
    last_buzz: Option<Instant>,
    cooldown: Duration,
}

impl AlertBuzzer {
    #[must_use]
    pub const fn new(cooldown: Duration) -> Self {
        Self {
            last_count: None,
            last_buzz: None,
            cooldown,
        }
    }

    /// Observe a new count. Returns `true` when haptics should fire (strictly rising edge,
    /// never on initial snapshot, rate-limited by `cooldown`).
    pub fn observe(&mut self, count: u64, is_snapshot: bool, now: Instant) -> bool {
        if self.last_count.is_none() && is_snapshot {
            self.last_count = Some(count);
            return false;
        }
        let prev = self.last_count.unwrap_or(0);
        self.last_count = Some(count);
        if count > prev {
            let ready = self
                .last_buzz
                .is_none_or(|t| now.saturating_duration_since(t) >= self.cooldown);
            if ready {
                self.last_buzz = Some(now);
                return true;
            }
        }
        false
    }

    #[must_use]
    pub const fn last_count(&self) -> Option<u64> {
        self.last_count
    }
}

/// Resolve the shared-secret token path, preferring existing CT Studio token for seamless interop.
#[must_use]
pub fn token_path() -> Option<PathBuf> {
    let home = std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME"))?;
    let ct_token = PathBuf::from(&home).join(".ct-studio").join("bridge-token");
    if ct_token.is_file() {
        return Some(ct_token);
    }
    Some(PathBuf::from(home).join(".config").join("openlogi").join("bridge-token"))
}

/// Load the shared-secret token from disk, or generate a new 32-char hex token.
#[must_use]
pub fn load_or_create_token() -> Option<String> {
    let path = token_path()?;
    if let Ok(t) = std::fs::read_to_string(&path) {
        let trimmed = t.trim().to_string();
        if trimmed.len() >= 32 {
            return Some(trimmed);
        }
    }
    let token = random_hex(32);
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    std::fs::write(&path, &token).ok()?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600));
    }
    Some(token)
}

fn random_hex(n: usize) -> String {
    use std::collections::hash_map::RandomState;
    use std::fmt::Write as _;
    use std::hash::{BuildHasher, Hasher};

    let mut out = String::new();
    let mut i = 0u64;
    while out.len() < n {
        let mut h = RandomState::new().build_hasher();
        h.write_u64(i);
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        h.write_u128(nanos);
        h.write_u32(std::process::id());
        let _ = write!(out, "{:016x}", h.finish());
        i += 1;
    }
    out.truncate(n);
    out
}

/// Live snapshot of one connected bridge's reported key-value state.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct BridgeStatus {
    pub app: String,
    pub port: u16,
    pub connected: bool,
    pub state: BTreeMap<String, String>,
}

/// Minimal synchronous client for one loopback TCP bridge endpoint.
pub struct BridgeClient {
    endpoint: BridgeEndpoint,
    stream: Option<TcpStream>,
    state: Map<String, Value>,
    token: String,
}

impl BridgeClient {
    #[must_use]
    pub fn new(endpoint: BridgeEndpoint, token: String) -> Self {
        Self {
            endpoint,
            stream: None,
            state: Map::new(),
            token,
        }
    }

    #[must_use]
    pub const fn is_connected(&self) -> bool {
        self.stream.is_some()
    }

    /// Connect to `127.0.0.1:<port>` and send the authenticated `hello` line.
    pub fn connect(&mut self) -> std::io::Result<()> {
        let addr = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), self.endpoint.port);
        let mut stream = TcpStream::connect_timeout(&addr, Duration::from_millis(500))?;
        let _ = stream.set_read_timeout(Some(Duration::from_millis(50)));
        let hello = serde_json::json!({
            "op": "hello",
            "args": { "client": "openlogi-console", "token": self.token }
        });
        writeln!(stream, "{hello}")?;
        stream.flush()?;
        self.stream = Some(stream);
        Ok(())
    }

    /// Send an operation JSON line to the connected bridge.
    pub fn send_op(&mut self, op: &str, args: &Value) -> std::io::Result<()> {
        let Some(stream) = self.stream.as_mut() else {
            return Err(std::io::Error::new(
                std::io::ErrorKind::NotConnected,
                "bridge not connected",
            ));
        };
        let line = serde_json::json!({ "op": op, "args": args });
        if let Err(e) = writeln!(stream, "{line}").and_then(|()| stream.flush()) {
            self.stream = None;
            return Err(e);
        }
        Ok(())
    }

    /// Drain any available `{"state": {...}}` lines from the bridge without blocking.
    pub fn poll_state(&mut self) -> bool {
        let Some(stream) = self.stream.as_ref() else {
            return false;
        };
        let Ok(cloned) = stream.try_clone() else {
            return false;
        };
        let mut reader = BufReader::new(cloned);
        let mut changed = false;
        let mut line = String::new();
        loop {
            line.clear();
            match reader.read_line(&mut line) {
                Ok(0) => {
                    self.stream = None;
                    break;
                }
                Ok(_) => {
                    if let Ok(val) = serde_json::from_str::<Value>(&line)
                        && let Some(obj) = val.get("state").and_then(Value::as_object)
                    {
                        for (k, v) in obj {
                            self.state.insert(k.clone(), v.clone());
                        }
                        changed = true;
                    }
                }
                Err(e)
                    if matches!(
                        e.kind(),
                        std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                    ) =>
                {
                    break;
                }
                Err(_) => {
                    self.stream = None;
                    break;
                }
            }
        }
        changed
    }

    /// Read a numeric field from the latest bridge state (e.g., `"needs_you"`).
    #[must_use]
    pub fn get_u64(&self, key: &str) -> Option<u64> {
        self.state.get(key).and_then(Value::as_u64)
    }

    /// Produce a serializable snapshot of this bridge.
    #[must_use]
    pub fn status(&self) -> BridgeStatus {
        let state = self
            .state
            .iter()
            .map(|(k, v)| {
                let s = v
                    .as_str()
                    .map_or_else(|| v.to_string(), ToString::to_string);
                (k.clone(), s)
            })
            .collect();
        BridgeStatus {
            app: self.endpoint.app.clone(),
            port: self.endpoint.port,
            connected: self.stream.is_some(),
            state,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn alert_buzzer_only_fires_on_rising_edge_after_cooldown() {
        let mut b = AlertBuzzer::new(Duration::from_secs(5));
        let t0 = Instant::now();
        // Initial snapshot with count=2 must not buzz
        assert!(!b.observe(2, true, t0));
        // Steady state must not buzz
        assert!(!b.observe(2, false, t0 + Duration::from_secs(1)));
        // Rising edge buzzes
        assert!(b.observe(3, false, t0 + Duration::from_secs(2)));
        // Within cooldown: suppressed
        assert!(!b.observe(4, false, t0 + Duration::from_secs(4)));
        // After cooldown: buzzes again
        assert!(b.observe(5, false, t0 + Duration::from_secs(8)));
    }
}
