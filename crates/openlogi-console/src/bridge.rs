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
    Some(
        PathBuf::from(home)
            .join(".config")
            .join("openlogi")
            .join("bridge-token"),
    )
}

/// Load the shared-secret token from disk, or generate a new 32-char hex token.
/// When creating a new token, always write to the primary location (`~/.ct-studio/bridge-token`)
/// to match the Swift implementation's fail-closed behavior.
#[must_use]
pub fn load_or_create_token() -> Option<String> {
    let home = std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME"))?;
    let home = PathBuf::from(home);

    // First, try to read from existing locations (same precedence as token_path)
    let read_path = token_path()?;
    if let Ok(t) = std::fs::read_to_string(&read_path) {
        let trimmed = t.trim().to_string();
        if trimmed.len() >= 32 {
            return Some(trimmed);
        }
    }

    // No valid token found — generate a new one and write to PRIMARY location
    let token = random_hex(32);
    let primary_path = home.join(".ct-studio").join("bridge-token");
    if let Some(parent) = primary_path.parent() {
        std::fs::create_dir_all(parent).ok()?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(parent, std::fs::Permissions::from_mode(0o700));
        }
    }
    std::fs::write(&primary_path, &token).ok()?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&primary_path, std::fs::Permissions::from_mode(0o600));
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
    use std::fs;
    use std::os::unix::fs::PermissionsExt;
    use tempfile::tempdir;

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

    // Test helpers that accept an explicit home directory to avoid mutating global env.
    fn token_path_for_home(home: &std::path::Path) -> Option<std::path::PathBuf> {
        let ct_token = home.join(".ct-studio").join("bridge-token");
        if ct_token.is_file() {
            return Some(ct_token);
        }
        Some(home.join(".config").join("openlogi").join("bridge-token"))
    }

    fn load_or_create_token_for_home(home: &std::path::Path) -> Option<String> {
        // First, try to read from existing locations (same precedence as token_path)
        let read_path = token_path_for_home(home)?;
        if let Ok(t) = fs::read_to_string(&read_path) {
            let trimmed = t.trim().to_string();
            if trimmed.len() >= 32 {
                return Some(trimmed);
            }
        }

        // No valid token found — generate a new one and write to PRIMARY location
        let token = random_hex(32);
        let primary_path = home.join(".ct-studio").join("bridge-token");
        if let Some(parent) = primary_path.parent() {
            fs::create_dir_all(parent).ok()?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let _ = fs::set_permissions(parent, fs::Permissions::from_mode(0o700));
            }
        }
        fs::write(&primary_path, &token).ok()?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = fs::set_permissions(&primary_path, fs::Permissions::from_mode(0o600));
        }
        Some(token)
    }

    #[test]
    fn token_path_prefers_ct_studio_over_openlogi_config() {
        let tmp = tempdir().unwrap();
        let home = tmp.path();

        let ct_studio_dir = home.join(".ct-studio");
        let openlogi_dir = home.join(".config").join("openlogi");
        fs::create_dir_all(&ct_studio_dir).unwrap();
        fs::create_dir_all(&openlogi_dir).unwrap();

        let ct_token = ct_studio_dir.join("bridge-token");
        let ol_token = openlogi_dir.join("bridge-token");

        // Write to both locations with different tokens
        fs::write(
            &ct_token,
            "ct-studio-token-0123456789abcdef0123456789abcdef",
        )
        .unwrap();
        fs::write(&ol_token, "openlogi-token-0123456789abcdef0123456789abcdef").unwrap();

        let path = token_path_for_home(home).unwrap();
        assert_eq!(path, ct_token, "should prefer ~/.ct-studio/bridge-token");
    }

    #[test]
    fn token_path_falls_back_to_openlogi_config_when_ct_studio_missing() {
        let tmp = tempdir().unwrap();
        let home = tmp.path();

        let openlogi_dir = home.join(".config").join("openlogi");
        fs::create_dir_all(&openlogi_dir).unwrap();

        let ol_token = openlogi_dir.join("bridge-token");
        fs::write(&ol_token, "openlogi-token-0123456789abcdef0123456789abcdef").unwrap();

        // Ensure ~/.ct-studio/bridge-token does NOT exist
        let ct_studio_dir = home.join(".ct-studio");
        if ct_studio_dir.exists() {
            fs::remove_dir_all(&ct_studio_dir).unwrap();
        }

        let path = token_path_for_home(home).unwrap();
        assert_eq!(
            path, ol_token,
            "should fall back to ~/.config/openlogi/bridge-token"
        );
    }

    #[test]
    fn load_or_create_token_generates_token_when_missing() {
        let tmp = tempdir().unwrap();
        let home = tmp.path();

        // Ensure neither token file exists
        let ct_studio_dir = home.join(".ct-studio");
        let openlogi_dir = home.join(".config").join("openlogi");
        if ct_studio_dir.exists() {
            fs::remove_dir_all(&ct_studio_dir).unwrap();
        }
        if openlogi_dir.exists() {
            fs::remove_dir_all(&openlogi_dir).unwrap();
        }

        let token = load_or_create_token_for_home(home).unwrap();
        assert!(
            token.len() >= 32,
            "generated token should be at least 32 chars"
        );

        // Verify it was written to the primary location
        let ct_token = ct_studio_dir.join("bridge-token");
        assert!(
            ct_token.exists(),
            "token should be created at ~/.ct-studio/bridge-token"
        );
        let written = fs::read_to_string(&ct_token).unwrap();
        assert_eq!(written.trim(), token);

        // Verify directory permissions (0700)
        let dir_meta = fs::metadata(&ct_studio_dir).unwrap();
        let dir_perms = dir_meta.permissions().mode() & 0o777;
        assert_eq!(dir_perms, 0o700, "directory should be 0700");

        // Verify file permissions (0600)
        let file_meta = fs::metadata(&ct_token).unwrap();
        let file_perms = file_meta.permissions().mode() & 0o777;
        assert_eq!(file_perms, 0o600, "token file should be 0600");
    }

    #[test]
    fn load_or_create_token_reads_existing_valid_token() {
        let tmp = tempdir().unwrap();
        let home = tmp.path();

        let ct_studio_dir = home.join(".ct-studio");
        fs::create_dir_all(&ct_studio_dir).unwrap();
        let ct_token = ct_studio_dir.join("bridge-token");
        let existing = "existing-token-0123456789abcdef0123456789abcdef";
        fs::write(&ct_token, existing).unwrap();

        let token = load_or_create_token_for_home(home).unwrap();
        assert_eq!(token, existing, "should return existing valid token");
    }

    #[test]
    fn load_or_create_token_regenerates_if_existing_token_too_short() {
        let tmp = tempdir().unwrap();
        let home = tmp.path();

        let ct_studio_dir = home.join(".ct-studio");
        fs::create_dir_all(&ct_studio_dir).unwrap();
        let ct_token = ct_studio_dir.join("bridge-token");
        fs::write(&ct_token, "short").unwrap(); // Too short (< 32 chars)

        let token = load_or_create_token_for_home(home).unwrap();
        assert!(
            token.len() >= 32,
            "should generate new token when existing is too short"
        );
        assert_ne!(token, "short");

        let written = fs::read_to_string(&ct_token).unwrap();
        assert_eq!(written.trim(), token);
    }
}
