//! Generic localhost TCP JSON-line bridge client (Blender, Unreal, Prismfield, or custom).
//!
//! Security boundary:
//! - Connects only to `127.0.0.1` loopback endpoints.
//! - Authenticates with a per-user shared secret (`~/.ct-studio/bridge-token` or
//!   `~/.config/openlogi/bridge-token`, mode `0600` on Unix) on the first JSON line.

use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Write};
use std::net::{IpAddr, Ipv4Addr, SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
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

/// The current user's home directory, the root the token files are resolved under.
fn home_dir() -> Option<PathBuf> {
    let home = std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME"))?;
    Some(PathBuf::from(home))
}

/// Resolve the shared-secret token path under `home`, preferring an existing CT Studio
/// token for seamless interop.
#[must_use]
pub fn token_path_in(home: &Path) -> PathBuf {
    let ct_token = home.join(".ct-studio").join("bridge-token");
    if ct_token.is_file() {
        return ct_token;
    }
    home.join(".config").join("openlogi").join("bridge-token")
}

/// Resolve the shared-secret token path, preferring existing CT Studio token for seamless interop.
#[must_use]
pub fn token_path() -> Option<PathBuf> {
    Some(token_path_in(&home_dir()?))
}

/// Load the shared-secret token from disk, or generate a new 32-char hex token.
/// When creating a new token, always write to the primary location (`~/.ct-studio/bridge-token`)
/// to match the Swift implementation's fail-closed behavior.
#[must_use]
pub fn load_or_create_token() -> Option<String> {
    load_or_create_token_in(&home_dir()?)
}

/// [`load_or_create_token`] with the home directory given explicitly.
#[must_use]
pub fn load_or_create_token_in(home: &Path) -> Option<String> {
    // First, try to read from existing locations (same precedence as token_path_in)
    if let Some(existing) = read_token_file(&token_path_in(home)) {
        return Some(existing);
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
    write_private(&primary_path, token.as_bytes()).ok()?;
    Some(token)
}

/// Read the token at `path` when it holds a valid one (`32+` characters after
/// trimming), `None` otherwise. A valid token whose file is readable by group or
/// other is restricted to its owner on the way out, so one left behind by an
/// older writer stops being shared.
fn read_token_file(path: &Path) -> Option<String> {
    let trimmed = std::fs::read_to_string(path).ok()?.trim().to_string();
    if trimmed.len() < 32 {
        return None;
    }
    #[cfg(unix)]
    restrict_to_owner(path);
    Some(trimmed)
}

/// Write `secret` to `path` without ever leaving it readable by group or other.
///
/// A new file is created with mode `0600` in the same call that creates it, so
/// there is no moment between "exists" and "restricted". A file that already
/// exists (a token being replaced) is restricted on its open handle before the
/// secret is written into it.
fn write_private(path: &Path, secret: &[u8]) -> std::io::Result<()> {
    let mut options = std::fs::OpenOptions::new();
    options.write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        // Applied when the call creates the file. The umask can only clear bits.
        options.mode(0o600);
    }
    let mut file = match options.create_new(true).open(path) {
        Ok(file) => file,
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
            let existing = options.create_new(false).truncate(true).open(path)?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                existing.set_permissions(std::fs::Permissions::from_mode(0o600))?;
            }
            existing
        }
        Err(e) => return Err(e),
    };
    file.write_all(secret)
}

/// Restrict `path` to owner read/write when group or other have any access to it.
///
/// Best effort: a token this process cannot restrict is still the token in use.
#[cfg(unix)]
fn restrict_to_owner(path: &Path) {
    use std::os::unix::fs::PermissionsExt;

    const GROUP_OR_OTHER: u32 = 0o177;
    const OWNER_READ_WRITE: u32 = 0o600;
    let Ok(metadata) = std::fs::metadata(path) else {
        return;
    };
    if metadata.permissions().mode() & GROUP_OR_OTHER != 0 {
        let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(OWNER_READ_WRITE));
    }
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

    /// Permission bits (`rwxrwxrwx`) of `path`, without the file-type bits.
    fn mode_bits(path: &std::path::Path) -> u32 {
        fs::metadata(path).unwrap().permissions().mode() & 0o777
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

        let path = token_path_in(home);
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

        let path = token_path_in(home);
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

        let token = load_or_create_token_in(home).unwrap();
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

        let token = load_or_create_token_in(home).unwrap();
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

        let token = load_or_create_token_in(home).unwrap();
        assert!(
            token.len() >= 32,
            "should generate new token when existing is too short"
        );
        assert_ne!(token, "short");

        let written = fs::read_to_string(&ct_token).unwrap();
        assert_eq!(written.trim(), token);
    }

    #[test]
    fn load_or_create_token_tightens_a_world_readable_token_on_read() {
        let tmp = tempdir().unwrap();
        let home = tmp.path();

        // A token left behind by an older writer with the default umask.
        let ct_token = home.join(".ct-studio").join("bridge-token");
        fs::create_dir_all(ct_token.parent().unwrap()).unwrap();
        let existing = "existing-token-0123456789abcdef0123456789abcdef";
        fs::write(&ct_token, existing).unwrap();
        fs::set_permissions(&ct_token, fs::Permissions::from_mode(0o644)).unwrap();
        assert_eq!(mode_bits(&ct_token), 0o644);

        let token = load_or_create_token_in(home).unwrap();

        // The token itself is kept (the server still accepts it), but it is no
        // longer readable by group or other.
        assert_eq!(token, existing);
        assert_eq!(
            mode_bits(&ct_token),
            0o600,
            "a 0644 token must be tightened"
        );
    }

    #[test]
    fn load_or_create_token_is_never_seen_readable_by_others() {
        // A watcher polls the token path in a tight loop and reports the mode at
        // the first moment the new secret is there. A writer that creates the
        // file with default permissions and tightens it afterwards leaves the
        // secret readable by group/other in between, which the watcher catches
        // in at least one of the rounds. A file created 0600 from the start, or
        // restricted before the secret lands in it, is never observable wider,
        // whatever the interleaving.
        //
        // Both paths that write a secret are covered: creating the token file,
        // and replacing a token that is too short.
        let mut widest = 0;
        for replace_short in [false, true] {
            for _ in 0..25 {
                let tmp = tempdir().unwrap();
                let watched = tmp.path().join(".ct-studio").join("bridge-token");
                if replace_short {
                    fs::create_dir_all(watched.parent().unwrap()).unwrap();
                    fs::write(&watched, "short").unwrap();
                    fs::set_permissions(&watched, fs::Permissions::from_mode(0o644)).unwrap();
                }
                let trigger = watched.clone();
                let watcher = std::thread::spawn(move || {
                    loop {
                        // The secret has landed once the file exists and no longer
                        // holds the short placeholder.
                        let landed = if replace_short {
                            fs::read_to_string(&trigger).is_ok_and(|t| t.trim().len() >= 32)
                        } else {
                            trigger.is_file()
                        };
                        if landed {
                            break mode_bits(&trigger);
                        }
                    }
                });
                assert!(load_or_create_token_in(tmp.path()).is_some());
                widest |= watcher.join().unwrap() & 0o077;
            }
        }
        assert_eq!(
            widest, 0,
            "the token file was observed readable by group/other as the secret landed"
        );
    }
}
