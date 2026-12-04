//! Unified console profile store, `.lp5` importer, and CT Studio one-time migrator.

use std::collections::BTreeMap;
use std::io::Read;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use thiserror::Error;

/// Errors returned by profile persistence, `.lp5` import, or migration.
#[derive(Debug, Error)]
pub enum ProfileError {
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
    #[error("toml serialize/deserialize error: {0}")]
    Toml(String),
    #[error("json parse error: {0}")]
    Json(#[from] serde_json::Error),
    #[error("zip archive error: {0}")]
    Zip(#[from] zip::result::ZipError),
    #[error("invalid profile id: {0}")]
    InvalidId(String),
}

/// One executable step on a console control.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ConsoleStep {
    /// Keyboard chord (cross-platform key name + modifiers).
    Key {
        #[serde(default)]
        ctrl: bool,
        #[serde(default)]
        alt: bool,
        #[serde(default)]
        shift: bool,
        #[serde(default)]
        meta: bool,
        #[serde(default)]
        vk: u16,
        #[serde(default)]
        label: String,
    },
    /// Type unicode text.
    Text { text: String },
    /// Pause in milliseconds (capped at 5000 ms by runtime).
    Delay { ms: u32 },
    /// Vertical scroll notches (`+` down, `-` up).
    Scroll { notches: i32 },
    /// Launch an application, file, or URL.
    Launch { target: String },
    /// Switch active workspace (`"next"`, `"prev"`, `"home"`, or name).
    Workspace { target: String },
    /// Switch active console profile by ID or name.
    Profile { name: String },
    /// Direct localhost TCP bridge command (Blender / Unreal / Prismfield / custom).
    Bridge {
        #[serde(default)]
        app: String,
        op: String,
        #[serde(default)]
        args: serde_json::Value,
        #[serde(default)]
        fallback: Vec<ConsoleStep>,
    },
    /// Invoke a native OpenLogi action by canonical key (DPI, SmartShift, Actions Ring,
    /// Easy-Switch host handoff, Litra/Camera adjustment).
    OpenLogi {
        action: String,
        #[serde(default)]
        param: Option<String>,
    },
    /// Imported placeholder for unsupported vendor plugin actions.
    Unsupported { what: String },
}

/// A touch cell or physical RGB button.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ControlDef {
    #[serde(default)]
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub face: Option<String>,
    #[serde(default)]
    pub steps: Vec<ConsoleStep>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub live: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lit: Option<String>,
    #[serde(default)]
    pub toggle: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub off_steps: Vec<ConsoleStep>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub long: Vec<ConsoleStep>,
}

/// A rotary encoder or the CT touch wheel.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DialDef {
    #[serde(default)]
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub face: Option<String>,
    #[serde(default)]
    pub press: Vec<ConsoleStep>,
    #[serde(default)]
    pub left: Vec<ConsoleStep>,
    #[serde(default)]
    pub right: Vec<ConsoleStep>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub live: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lit: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub accel: Option<bool>,
}

/// Capacitive touch strip (top edge of main display on Loupedeck CT).
/// Configured at the workspace level; when unconfigured, strip touches are no-op.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TouchStripDef {
    #[serde(default)]
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub face: Option<String>,
    #[serde(default)]
    pub steps: Vec<ConsoleStep>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub live: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lit: Option<String>,
    #[serde(default)]
    pub toggle: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub off_steps: Vec<ConsoleStep>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub long: Vec<ConsoleStep>,
}

/// One workspace (page) of controls on a console.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkspaceDef {
    pub name: String,
    #[serde(default)]
    pub cells: Vec<ControlDef>,
    #[serde(default)]
    pub knobs: Vec<DialDef>,
    #[serde(default)]
    pub wheel: DialDef,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub strip: Option<TouchStripDef>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub buttons: BTreeMap<String, ControlDef>,
}

/// A saved console profile (e.g., Blender CT, UE5 CT, Studio, Prismfield).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConsoleProfile {
    pub id: String,
    pub name: String,
    /// Foreground application identifiers that auto-activate this profile.
    #[serde(default)]
    pub apps: Vec<String>,
    #[serde(default)]
    pub home_workspace: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fn_workspace: Option<usize>,
    #[serde(default = "default_true")]
    pub haptics: bool,
    #[serde(default)]
    pub workspaces: Vec<WorkspaceDef>,
    #[serde(default)]
    pub buttons: BTreeMap<String, ControlDef>,
    /// Optional bridge mode → workspace name mapping (e.g., Blender `SCULPT` → `"Sculpt"`).
    #[serde(default)]
    pub mode_workspaces: BTreeMap<String, String>,
}

const fn default_true() -> bool {
    true
}

/// Normalize a foreground app string (bundle ID, executable path, or name) for matching.
#[must_use]
pub fn normalize_app(raw: &str) -> String {
    let trimmed = raw.trim();
    let leaf = trimmed
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or(trimmed)
        .to_ascii_lowercase();
    leaf.strip_suffix(".exe")
        .or_else(|| leaf.strip_suffix(".app"))
        .unwrap_or(&leaf)
        .to_string()
}

/// Directory-backed store for console profiles and face PNGs (`<root>/<id>/profile.toml` + `faces/`).
#[derive(Debug, Clone)]
pub struct ConsoleStore {
    root: PathBuf,
}

impl ConsoleStore {
    #[must_use]
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    #[must_use]
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// List all stored profiles, sorted by ID.
    #[must_use]
    pub fn list(&self) -> Vec<ConsoleProfile> {
        let Ok(entries) = std::fs::read_dir(&self.root) else {
            return Vec::new();
        };
        let mut out = Vec::new();
        for entry in entries.flatten() {
            let dir = entry.path();
            if !dir.is_dir() {
                continue;
            }
            if let Ok(profile) = Self::load_dir(&dir) {
                out.push(profile);
            }
        }
        out.sort_by(|a, b| a.id.cmp(&b.id));
        out
    }

    /// Save a profile as `profile.toml` inside `<root>/<id>/`.
    pub fn save(&self, profile: &ConsoleProfile) -> Result<(), ProfileError> {
        validate_id(&profile.id)?;
        let dir = self.root.join(&profile.id);
        std::fs::create_dir_all(dir.join("faces"))?;
        let raw = toml::to_string_pretty(profile).map_err(|e| ProfileError::Toml(e.to_string()))?;
        std::fs::write(dir.join("profile.toml"), raw)?;
        Ok(())
    }

    /// Resolve the on-disk path of a face PNG for a profile, if valid and present.
    #[must_use]
    pub fn face_path(&self, profile_id: &str, face_name: &str) -> Option<PathBuf> {
        if validate_id(profile_id).is_err()
            || face_name.contains(['/', '\\'])
            || face_name.is_empty()
        {
            return None;
        }
        let path = self.root.join(profile_id).join("faces").join(face_name);
        path.is_file().then_some(path)
    }

    /// Read a face PNG for a profile, if present.
    #[must_use]
    pub fn read_face(&self, profile_id: &str, face_name: &str) -> Option<Vec<u8>> {
        let path = self.face_path(profile_id, face_name)?;
        std::fs::read(path).ok()
    }

    /// Save raw PNG bytes as a content-hashed face file (`f-<12hex>.png`) under `<root>/<id>/faces/`.
    pub fn save_face_png(
        &self,
        profile_id: &str,
        png_bytes: &[u8],
    ) -> Result<String, ProfileError> {
        use sha2::{Digest, Sha256};

        validate_id(profile_id)?;
        let faces_dir = self.root.join(profile_id).join("faces");
        std::fs::create_dir_all(&faces_dir)?;
        let digest = Sha256::digest(png_bytes);
        let hex = format!(
            "{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
            digest[0], digest[1], digest[2], digest[3], digest[4], digest[5]
        );
        let filename = format!("f-{hex}.png");
        std::fs::write(faces_dir.join(&filename), png_bytes)?;
        Ok(filename)
    }

    /// Delete a stored profile directory.
    pub fn delete(&self, profile_id: &str) -> Result<(), ProfileError> {
        validate_id(profile_id)?;
        let dir = self.root.join(profile_id);
        if dir.is_dir() {
            std::fs::remove_dir_all(dir)?;
        }
        Ok(())
    }

    /// Import a `.lp5` Loupedeck ZIP package into this store.
    pub fn import_lp5(&self, archive_path: &Path) -> Result<ConsoleProfile, ProfileError> {
        let file = std::fs::File::open(archive_path)?;
        let mut zip = zip::ZipArchive::new(file)?;
        let stem = archive_path
            .file_stem()
            .map_or_else(|| "imported".into(), |s| s.to_string_lossy().to_string());
        let id = sanitize_id(&stem);
        let mut profile = ConsoleProfile {
            id: id.clone(),
            name: stem,
            haptics: true,
            ..Default::default()
        };

        let faces_dir = self.root.join(&id).join("faces");
        std::fs::create_dir_all(&faces_dir)?;

        for i in 0..zip.len() {
            let mut entry = zip.by_index(i)?;
            let name = entry.name().to_string();
            if name.ends_with("ProfileInfo.json") {
                let mut text = String::new();
                entry.read_to_string(&mut text)?;
                if let Ok(json) = serde_json::from_str::<serde_json::Value>(&text) {
                    if let Some(display) = json.get("displayName").and_then(|v| v.as_str()) {
                        profile.name = display.to_string();
                    }
                    if let Some(app) = json.get("applicationName").and_then(|v| v.as_str())
                        && !app.is_empty()
                    {
                        profile.apps.push(normalize_app(app));
                    }
                }
            } else if name.contains("ActionImages/")
                && Path::new(&name)
                    .extension()
                    .is_some_and(|ext| ext.eq_ignore_ascii_case("png"))
                && let Some(leaf) = Path::new(&name).file_name()
            {
                let mut bytes = Vec::new();
                entry.read_to_end(&mut bytes)?;
                std::fs::write(faces_dir.join(leaf), bytes)?;
            }
        }
        if profile.workspaces.is_empty() {
            profile.workspaces.push(WorkspaceDef {
                name: "Main".into(),
                ..Default::default()
            });
        }
        self.save(&profile)?;
        Ok(profile)
    }

    /// One-time migration from legacy CT Studio (`<ct_profiles>/<id>/profile.json` + `faces/`).
    /// Existing OpenLogi profiles with the same ID are preserved (never overwritten).
    pub fn migrate_from_ct_studio(&self, ct_profiles_root: &Path) -> Result<usize, ProfileError> {
        if !ct_profiles_root.is_dir() {
            return Ok(0);
        }
        std::fs::create_dir_all(&self.root)?;
        let mut migrated = 0usize;
        for entry in std::fs::read_dir(ct_profiles_root)?.flatten() {
            let src_dir = entry.path();
            if !src_dir.is_dir() {
                continue;
            }
            let json_path = src_dir.join("profile.json");
            if !json_path.is_file() {
                continue;
            }
            let Some(dir_name) = src_dir.file_name().and_then(|n| n.to_str()) else {
                continue;
            };
            let id = sanitize_id(dir_name);
            let dst_dir = self.root.join(&id);
            if dst_dir.join("profile.toml").is_file() {
                continue;
            }
            let raw = std::fs::read_to_string(&json_path)?;
            let json: serde_json::Value = serde_json::from_str(&raw)?;
            let name = json
                .get("name")
                .and_then(|v| v.as_str())
                .unwrap_or(&id)
                .to_string();
            let apps = json
                .get("apps")
                .and_then(|v| v.as_array())
                .map(|arr| {
                    arr.iter()
                        .filter_map(|v| v.as_str().map(normalize_app))
                        .collect()
                })
                .unwrap_or_default();
            let home_workspace = json
                .get("home")
                .and_then(serde_json::Value::as_u64)
                .and_then(|n| usize::try_from(n).ok())
                .unwrap_or(0);
            let fn_workspace = json
                .get("fn_workspace")
                .and_then(serde_json::Value::as_u64)
                .and_then(|n| usize::try_from(n).ok());
            let workspaces = json
                .get("workspaces")
                .and_then(|v| v.as_array())
                .map(|arr| arr.iter().map(parse_legacy_workspace).collect::<Vec<_>>())
                .filter(|ws| !ws.is_empty())
                .unwrap_or_else(|| {
                    vec![WorkspaceDef {
                        name: "Main".into(),
                        ..Default::default()
                    }]
                });
            let buttons = json
                .get("buttons")
                .and_then(|v| v.as_object())
                .map(|obj| {
                    obj.iter()
                        .map(|(k, v)| (k.clone(), parse_legacy_control(v)))
                        .collect()
                })
                .unwrap_or_default();
            let profile = ConsoleProfile {
                id: id.clone(),
                name,
                apps,
                home_workspace,
                fn_workspace,
                haptics: json
                    .get("haptics")
                    .and_then(serde_json::Value::as_bool)
                    .unwrap_or(true),
                workspaces,
                buttons,
                ..Default::default()
            };
            self.save(&profile)?;
            let src_faces = src_dir.join("faces");
            if src_faces.is_dir() {
                let dst_faces = dst_dir.join("faces");
                std::fs::create_dir_all(&dst_faces)?;
                for face in std::fs::read_dir(src_faces)?.flatten() {
                    if face.path().is_file()
                        && let Some(fname) = face.path().file_name()
                    {
                        let _ = std::fs::copy(face.path(), dst_faces.join(fname));
                    }
                }
            }
            migrated += 1;
        }
        Ok(migrated)
    }

    fn load_dir(dir: &Path) -> Result<ConsoleProfile, ProfileError> {
        let raw = std::fs::read_to_string(dir.join("profile.toml"))?;
        toml::from_str(&raw).map_err(|e| ProfileError::Toml(e.to_string()))
    }
}

fn parse_legacy_workspace(v: &serde_json::Value) -> WorkspaceDef {
    let name = v
        .get("name")
        .and_then(|s| s.as_str())
        .unwrap_or("Main")
        .to_string();
    let cells = v
        .get("cells")
        .and_then(|c| c.as_array())
        .map(|arr| arr.iter().map(parse_legacy_control).collect())
        .unwrap_or_default();
    let knobs = v
        .get("knobs")
        .and_then(|k| k.as_array())
        .map(|arr| arr.iter().map(parse_legacy_dial).collect())
        .unwrap_or_default();
    let wheel = v.get("wheel").map(parse_legacy_dial).unwrap_or_default();
    let mut buttons = BTreeMap::new();
    if let Some(obj) = v.get("buttons").and_then(|b| b.as_object()) {
        for (k, val) in obj {
            buttons.insert(k.clone(), parse_legacy_control(val));
        }
    }
    WorkspaceDef {
        name,
        cells,
        knobs,
        wheel,
        strip: None,
        buttons,
    }
}

fn parse_legacy_control(v: &serde_json::Value) -> ControlDef {
    ControlDef {
        label: v
            .get("label")
            .and_then(|s| s.as_str())
            .unwrap_or_default()
            .to_string(),
        face: v
            .get("face")
            .and_then(|s| s.as_str())
            .map(ToString::to_string),
        steps: parse_legacy_steps(v.get("steps")),
        live: v
            .get("live")
            .and_then(|s| s.as_str())
            .map(ToString::to_string),
        lit: v
            .get("lit")
            .and_then(|s| s.as_str())
            .map(ToString::to_string),
        toggle: v
            .get("toggle")
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(false),
        off_steps: parse_legacy_steps(v.get("off_steps")),
        long: parse_legacy_steps(v.get("long")),
    }
}

fn parse_legacy_dial(v: &serde_json::Value) -> DialDef {
    DialDef {
        label: v
            .get("label")
            .and_then(|s| s.as_str())
            .unwrap_or_default()
            .to_string(),
        face: v
            .get("face")
            .and_then(|s| s.as_str())
            .map(ToString::to_string),
        press: parse_legacy_steps(v.get("press")),
        left: parse_legacy_steps(v.get("left")),
        right: parse_legacy_steps(v.get("right")),
        live: v
            .get("live")
            .and_then(|s| s.as_str())
            .map(ToString::to_string),
        lit: v
            .get("lit")
            .and_then(|s| s.as_str())
            .map(ToString::to_string),
        accel: v.get("accel").and_then(serde_json::Value::as_bool),
    }
}

fn parse_legacy_steps(v: Option<&serde_json::Value>) -> Vec<ConsoleStep> {
    let Some(arr) = v.and_then(|x| x.as_array()) else {
        return Vec::new();
    };
    arr.iter().filter_map(parse_legacy_step).collect()
}

fn parse_legacy_step(v: &serde_json::Value) -> Option<ConsoleStep> {
    let ty = v.get("type")?.as_str()?;
    match ty {
        "key" => Some(ConsoleStep::Key {
            ctrl: v
                .get("ctrl")
                .and_then(serde_json::Value::as_bool)
                .unwrap_or(false),
            alt: v
                .get("alt")
                .and_then(serde_json::Value::as_bool)
                .unwrap_or(false),
            shift: v
                .get("shift")
                .and_then(serde_json::Value::as_bool)
                .unwrap_or(false),
            meta: v
                .get("meta")
                .and_then(serde_json::Value::as_bool)
                .unwrap_or(false),
            vk: v
                .get("vk")
                .and_then(serde_json::Value::as_u64)
                .and_then(|n| u16::try_from(n).ok())
                .unwrap_or(0),
            label: v
                .get("label")
                .and_then(|s| s.as_str())
                .unwrap_or_default()
                .to_string(),
        }),
        "text" => Some(ConsoleStep::Text {
            text: v.get("text")?.as_str()?.to_string(),
        }),
        "delay" => Some(ConsoleStep::Delay {
            ms: v
                .get("ms")
                .and_then(serde_json::Value::as_u64)
                .and_then(|n| u32::try_from(n).ok())
                .unwrap_or(0),
        }),
        "scroll" => Some(ConsoleStep::Scroll {
            notches: v
                .get("notches")
                .and_then(serde_json::Value::as_i64)
                .and_then(|n| i32::try_from(n).ok())
                .unwrap_or(0),
        }),
        "launch" => Some(ConsoleStep::Launch {
            target: v.get("target")?.as_str()?.to_string(),
        }),
        "workspace" => Some(ConsoleStep::Workspace {
            target: v.get("target")?.as_str()?.to_string(),
        }),
        "profile" => Some(ConsoleStep::Profile {
            name: v.get("name")?.as_str()?.to_string(),
        }),
        "app" | "bridge" => Some(ConsoleStep::Bridge {
            app: v
                .get("app")
                .and_then(|s| s.as_str())
                .unwrap_or_default()
                .to_string(),
            op: v.get("op")?.as_str()?.to_string(),
            args: v
                .get("args")
                .cloned()
                .unwrap_or_else(|| serde_json::json!({})),
            fallback: parse_legacy_steps(v.get("fallback")),
        }),
        "unsupported" => Some(ConsoleStep::Unsupported {
            what: v
                .get("what")
                .and_then(|s| s.as_str())
                .unwrap_or("unknown")
                .to_string(),
        }),
        _ => None,
    }
}

fn validate_id(id: &str) -> Result<(), ProfileError> {
    if id.is_empty()
        || !id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    {
        return Err(ProfileError::InvalidId(id.to_string()));
    }
    Ok(())
}

#[must_use]
pub fn sanitize_id(raw: &str) -> String {
    let mut out: String = raw
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c.to_ascii_lowercase()
            } else {
                '-'
            }
        })
        .collect();
    if out.is_empty() {
        out.push_str("profile");
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn store_roundtrips_profile_and_migrates_ct_studio() {
        let tmp = tempfile::tempdir().unwrap();
        let store = ConsoleStore::new(tmp.path().join("openlogi-console"));
        let legacy = tmp.path().join("ct-studio");
        std::fs::create_dir_all(legacy.join("blender/faces")).unwrap();
        std::fs::write(
            legacy.join("blender/profile.json"),
            r#"{"name":"Blender CT","apps":["Blender.app"],"haptics":true}"#,
        )
        .unwrap();
        std::fs::write(legacy.join("blender/faces/orbit.png"), b"fakepng").unwrap();

        let count = store.migrate_from_ct_studio(&legacy).unwrap();
        assert_eq!(count, 1);
        // Second call is idempotent
        assert_eq!(store.migrate_from_ct_studio(&legacy).unwrap(), 0);

        let profiles = store.list();
        assert_eq!(profiles.len(), 1);
        assert_eq!(profiles[0].id, "blender");
        assert_eq!(profiles[0].apps, vec!["blender"]);
        assert_eq!(
            store.read_face("blender", "orbit.png").as_deref(),
            Some(b"fakepng".as_slice())
        );
    }

    /// The PrismForge CT profile as `PrismForge/tools/openlogi/install_prismforge_profile.py`
    /// writes it: bridge steps with keystroke fallbacks, plus `live`/`lit` bindings that
    /// name keys of the `47713` bridge snapshot. Kept in step with that generator and the
    /// CoreGraphics fallback in `LoupedeckDeckPopover.swift`.
    ///
    /// This is a minimal 4-tile subset used for fast unit testing. See
    /// `FULL_PRISMFORGE_PROFILE_TOML` for the complete 5-workspace profile.
    const PRISMFORGE_PROFILE_TOML: &str = r#"id = "prismforge"
name = "PrismForge"
apps = ["prismforge"]
home_workspace = 0
haptics = true

[[workspaces]]
name = "Director"

[[workspaces.cells]]
label = "Auto-Treat Rx"
face = "f-00000000.png"
live = "prismforge:mode"
lit = "prismforge:mode"
toggle = false

[[workspaces.cells.steps]]
type = "bridge"
app = "prismforge"
op = "one_click_rig"
args = {}

[[workspaces.cells.steps.fallback]]
type = "key"
ctrl = false
alt = true
shift = false
meta = true
vk = 82
label = "R"

[[workspaces.cells]]
label = "Play / Pause"
face = "f-00000001.png"
live = "prismforge:playing"
lit = "prismforge:playing"
toggle = false

[[workspaces.cells.steps]]
type = "bridge"
app = "prismforge"
op = "play_pause"
args = {}

[[workspaces.cells.steps.fallback]]
type = "key"
ctrl = false
alt = false
shift = false
meta = false
vk = 32
label = "Space"

[[workspaces.cells]]
label = "2.5D Light"
face = "f-00000002.png"
lit = "prismforge:lighting_25d"
toggle = false

[[workspaces.cells.steps]]
type = "bridge"
app = "prismforge"
op = "toggle_lighting_25d"
args = {}

[[workspaces.cells.steps.fallback]]
type = "key"
ctrl = false
alt = false
shift = false
meta = true
vk = 76
label = "L"

[[workspaces.cells]]
label = "2.5D Puppet"
face = "f-00000003.png"
lit = "prismforge:puppet_25d"
toggle = false

[[workspaces.cells.steps]]
type = "bridge"
app = "prismforge"
op = "toggle_puppet_25d"
args = {}

[[workspaces.cells.steps.fallback]]
type = "key"
ctrl = false
alt = false
shift = false
meta = true
vk = 80
label = "P"

[workspaces.wheel]
label = "Frame Scrub"
face = "f-00000004.png"

[[workspaces.wheel.press]]
type = "bridge"
app = "prismforge"
op = "play_pause"
args = {}

[[workspaces.wheel.left]]
type = "bridge"
app = "prismforge"
op = "prev_frame"
args = {}

[[workspaces.wheel.left.fallback]]
type = "key"
ctrl = false
alt = false
shift = false
meta = false
vk = 37
label = "Left"

[[workspaces.wheel.right]]
type = "bridge"
app = "prismforge"
op = "next_frame"
args = {}

[[workspaces.wheel.right.fallback]]
type = "key"
ctrl = false
alt = false
shift = false
meta = false
vk = 39
label = "Right"

[buttons.home]
label = ""
toggle = false

[[buttons.home.steps]]
type = "bridge"
app = "prismforge"
op = "focus_prismforge"
args = {}

[[buttons.home.steps]]
type = "workspace"
target = "home"

[mode_workspaces]
"#;

    /// Complete 5-workspace PrismForge CT profile as generated by
    /// `PrismForge/tools/openlogi/install_prismforge_profile.py`.
    ///
    /// Contains all 5 workspaces (Director, Lookbook, Animation, FX, Audio), 12 tiles each,
    /// 6 shared knobs, the touch wheel, and physical buttons. Every bridge step carries its
    /// keystroke fallback. Tiles that mirror bridge state have `live`/`lit` bindings pointing
    /// to the `47713` bridge snapshot keys: `prismforge:playing`, `prismforge:lighting_25d`,
    /// `prismforge:puppet_25d`.
    ///
    /// This constant is updated by running the Python generator and copying its `profile.toml`
    /// output. It must remain byte-deterministic (the generator is deterministic).
    const FULL_PRISMFORGE_PROFILE_TOML: &str = r#"id = "prismforge"
name = "PrismForge"
apps = ["prismforge"]
home_workspace = 0
haptics = true

[[workspaces]]
name = "Director"

[[workspaces.cells]]
label = "Drop & Alive"
face = "f-8a940dd95808fdb8.png"
toggle = false

[[workspaces.cells.steps]]
type = "key"
ctrl = false
alt = false
shift = true
meta = true
vk = 68
label = "D"

[[workspaces.cells]]
label = "Auto-Treat Rx"
face = "f-f3cc9c1472fb4715.png"
toggle = false

[[workspaces.cells.steps]]
type = "bridge"
app = "prismforge"
op = "one_click_rig"
args = {}

[[workspaces.cells.steps.fallback]]
type = "key"
ctrl = false
alt = true
shift = false
meta = true
vk = 82
label = "R"

[[workspaces.cells]]
label = "Templates"
face = "f-af0a249ce264ba53.png"
toggle = false

[[workspaces.cells.steps]]
type = "key"
ctrl = false
alt = true
shift = false
meta = true
vk = 84
label = "T"

[[workspaces.cells]]
label = "Open Hood"
face = "f-194be4aeafcac7bc.png"
toggle = false

[[workspaces.cells.steps]]
type = "key"
ctrl = false
alt = true
shift = false
meta = true
vk = 72
label = "H"

[[workspaces.cells]]
label = "Play / Pause"
face = "f-ab8036e9fa0fb8cd.png"
live = "prismforge:playing"
lit = "prismforge:playing"
toggle = false

[[workspaces.cells.steps]]
type = "bridge"
app = "prismforge"
op = "play_pause"
args = {}

[[workspaces.cells.steps.fallback]]
type = "key"
ctrl = false
alt = false
shift = false
meta = false
vk = 32
label = "Space"

[[workspaces.cells]]
label = "Games Space"
face = "f-09576aa178c7d93c.png"
toggle = false

[[workspaces.cells.steps]]
type = "key"
ctrl = false
alt = true
shift = false
meta = true
vk = 49
label = "1"

[[workspaces.cells]]
label = "FX Space"
face = "f-9a4d6b5a4f1dc612.png"
toggle = false

[[workspaces.cells.steps]]
type = "key"
ctrl = false
alt = true
shift = false
meta = true
vk = 50
label = "2"

[[workspaces.cells]]
label = "Media Space"
face = "f-bfc7cf02abcba214.png"
toggle = false

[[workspaces.cells.steps]]
type = "key"
ctrl = false
alt = true
shift = false
meta = true
vk = 51
label = "3"

[[workspaces.cells]]
label = "Sound Studio"
face = "f-7b547e99b7c417f1.png"
toggle = false

[[workspaces.cells.steps]]
type = "key"
ctrl = false
alt = true
shift = false
meta = true
vk = 83
label = "S"

[[workspaces.cells]]
label = "Zoom Fit"
face = "f-7293126532a1bc37.png"
toggle = false

[[workspaces.cells.steps]]
type = "key"
ctrl = false
alt = false
shift = false
meta = true
vk = 70
label = "F"

[[workspaces.cells]]
label = "Export"
face = "f-cf6ae86872e91b0a.png"
toggle = false

[[workspaces.cells.steps]]
type = "bridge"
app = "prismforge"
op = "export"
args = {}

[[workspaces.cells.steps.fallback]]
type = "key"
ctrl = false
alt = false
shift = false
meta = true
vk = 69
label = "E"

[[workspaces.cells]]
label = "Shortcuts"
face = "f-97497823aa258174.png"
toggle = false

[[workspaces.cells.steps]]
type = "key"
ctrl = false
alt = false
shift = false
meta = true
vk = 191
label = "/"

[[workspaces.knobs]]
label = "Style Intensity"
face = "f-d073dc920e73227e.png"
press = []

[[workspaces.knobs.left]]
type = "key"
ctrl = true
alt = true
shift = false
meta = false
vk = 219
label = "["

[[workspaces.knobs.right]]
type = "key"
ctrl = true
alt = true
shift = false
meta = false
vk = 221
label = "]"

[[workspaces.knobs]]
label = "2.5D Light Angle"
face = "f-391cf61e1c18e7fe.png"

[[workspaces.knobs.press]]
type = "key"
ctrl = false
alt = false
shift = true
meta = true
vk = 76
label = "L"

[[workspaces.knobs.left]]
type = "key"
ctrl = true
alt = true
shift = false
meta = false
vk = 188
label = ","

[[workspaces.knobs.right]]
type = "key"
ctrl = true
alt = true
shift = false
meta = false
vk = 190
label = "."

[[workspaces.knobs]]
label = "Move Amplitude"
face = "f-a01bcbf32abd50e6.png"
press = []

[[workspaces.knobs.left]]
type = "key"
ctrl = true
alt = true
shift = false
meta = false
vk = 189
label = "-"

[[workspaces.knobs.right]]
type = "key"
ctrl = true
alt = true
shift = false
meta = false
vk = 187
label = "="

[[workspaces.knobs]]
label = "Viewport Zoom"
face = "f-602de36abbbc9ffd.png"

[[workspaces.knobs.press]]
type = "key"
ctrl = false
alt = false
shift = false
meta = true
vk = 70
label = "F"

[[workspaces.knobs.left]]
type = "key"
ctrl = false
alt = false
shift = false
meta = true
vk = 189
label = "-"

[[workspaces.knobs.right]]
type = "key"
ctrl = false
alt = false
shift = false
meta = true
vk = 187
label = "="

[[workspaces.knobs]]
label = "Frame Scrub"
face = "f-6d24d6dfb671e6be.png"

[[workspaces.knobs.press]]
type = "bridge"
app = "prismforge"
op = "play_pause"
args = {}

[[workspaces.knobs.press.fallback]]
type = "key"
ctrl = false
alt = false
shift = false
meta = false
vk = 32
label = "Space"

[[workspaces.knobs.left]]
type = "bridge"
app = "prismforge"
op = "prev_frame"
args = {}

[[workspaces.knobs.left.fallback]] # ArrowLeft
type = "key"
ctrl = false
alt = false
shift = false
meta = false
vk = 37
label = "Left"

[[workspaces.knobs.right]]
type = "bridge"
app = "prismforge"
op = "next_frame"
args = {}

[[workspaces.knobs.right.fallback]] # ArrowRight
type = "key"
ctrl = false
alt = false
shift = false
meta = false
vk = 39
label = "Right"

[[workspaces.knobs]]
label = "Undo / Redo"
face = "f-d7533299533e86b9.png"
press = []

[[workspaces.knobs.left]]
type = "key"
ctrl = false
alt = false
shift = false
meta = true
vk = 90
label = "Z"

[[workspaces.knobs.right]]
type = "key"
ctrl = false
alt = false
shift = true
meta = true
vk = 90
label = "Z"

[workspaces.wheel]
label = "Frame Scrub"
face = "f-112427332f79d420.png"

[[workspaces.wheel.press]]
type = "bridge"
app = "prismforge"
op = "play_pause"
args = {}

[[workspaces.wheel.press.fallback]]
type = "key"
ctrl = false
alt = false
shift = false
meta = false
vk = 32
label = "Space"

[[workspaces.wheel.left]]
type = "bridge"
app = "prismforge"
op = "prev_frame"
args = {}

[[workspaces.wheel.left.fallback]] # ArrowLeft
type = "key"
ctrl = false
alt = false
shift = false
meta = false
vk = 37
label = "Left"

[[workspaces.wheel.right]]
type = "bridge"
app = "prismforge"
op = "next_frame"
args = {}

[[workspaces.wheel.right.fallback]] # ArrowRight
type = "key"
ctrl = false
alt = false
shift = false
meta = false
vk = 39
label = "Right"

[[workspaces]]
name = "Lookbook"

[[workspaces.cells]]
label = "Templates"
face = "f-d944107a9d5cc792.png"
toggle = false

[[workspaces.cells.steps]]
type = "key"
ctrl = false
alt = true
shift = false
meta = true
vk = 84
label = "T"

[[workspaces.cells]]
label = "Auto-Treat Rx"
face = "f-aceed0b325f35779.png"
toggle = false

[[workspaces.cells.steps]]
type = "bridge"
app = "prismforge"
op = "one_click_rig"
args = {}

[[workspaces.cells.steps.fallback]]
type = "key"
ctrl = false
alt = true
shift = false
meta = true
vk = 82
label = "R"

[[workspaces.cells]]
label = "Subtle -"
face = "f-6be9954cb9d5320a.png"
toggle = false

[[workspaces.cells.steps]]
type = "key"
ctrl = true
alt = true
shift = false
meta = false
vk = 219
label = "["

[[workspaces.cells]]
label = "Bold +"
face = "f-021d0377ccef26e5.png"
toggle = false

[[workspaces.cells.steps]]
type = "key"
ctrl = true
alt = true
shift = false
meta = false
vk = 221
label = "]"

[[workspaces.cells]]
label = "Light Left"
face = "f-8906afc2a766f56a.png"
toggle = false

[[workspaces.cells.steps]]
type = "key"
ctrl = true
alt = true
shift = false
meta = false
vk = 188
label = ","

[[workspaces.cells]]
label = "Light Right"
face = "f-4df758d6283977b3.png"
toggle = false

[[workspaces.cells.steps]]
type = "key"
ctrl = true
alt = true
shift = false
meta = false
vk = 190
label = "."

[[workspaces.cells]]
label = "2.5D Light"
face = "f-31726f1b75e653d2.png"
lit = "prismforge:lighting_25d"
toggle = false

[[workspaces.cells.steps]]
type = "bridge"
app = "prismforge"
op = "toggle_lighting_25d"
args = {}

[[workspaces.cells.steps.fallback]]
type = "key"
ctrl = false
alt = false
shift = true
meta = true
vk = 76
label = "L"

[[workspaces.cells]]
label = "2.5D Puppet"
face = "f-a1edbbcc5a20a1f3.png"
lit = "prismforge:puppet_25d"
toggle = false

[[workspaces.cells.steps]]
type = "bridge"
app = "prismforge"
op = "toggle_puppet_25d"
args = {}

[[workspaces.cells.steps.fallback]]
type = "key"
ctrl = false
alt = false
shift = true
meta = true
vk = 80
label = "P"

[[workspaces.cells]]
label = "Play / Pause"
face = "f-38cefd8cfcf5a42e.png"
live = "prismforge:playing"
lit = "prismforge:playing"
toggle = false

[[workspaces.cells.steps]]
type = "bridge"
app = "prismforge"
op = "play_pause"
args = {}

[[workspaces.cells.steps.fallback]]
type = "key"
ctrl = false
alt = false
shift = false
meta = false
vk = 32
label = "Space"

[[workspaces.cells]]
label = "Duplicate Move"
face = "f-afe25cb8280ccfb3.png"
toggle = false

[[workspaces.cells.steps]]
type = "key"
ctrl = false
alt = false
shift = false
meta = true
vk = 68
label = "D"

[[workspaces.cells]]
label = "Undo"
face = "f-829f362ccbd097fe.png"
toggle = false

[[workspaces.cells.steps]]
type = "key"
ctrl = false
alt = false
shift = false
meta = true
vk = 90
label = "Z"

[[workspaces.cells]]
label = "Open Hood"
face = "f-fde0402589b6ccb8.png"
toggle = false

[[workspaces.cells.steps]]
type = "key"
ctrl = false
alt = true
shift = false
meta = true
vk = 72
label = "H"

[[workspaces.knobs]]
label = "Style Intensity"
face = "f-ad6b62cc748a8177.png"
press = []

[[workspaces.knobs.left]]
type = "key"
ctrl = true
alt = true
shift = false
meta = false
vk = 219
label = "["

[[workspaces.knobs.right]]
type = "key"
ctrl = true
alt = true
shift = false
meta = false
vk = 221
label = "]"

[[workspaces.knobs]]
label = "2.5D Light Angle"
face = "f-7531552ec7b1c1cc.png"

[[workspaces.knobs.press]]
type = "key"
ctrl = false
alt = false
shift = true
meta = true
vk = 76
label = "L"

[[workspaces.knobs.left]]
type = "key"
ctrl = true
alt = true
shift = false
meta = false
vk = 188
label = ","

[[workspaces.knobs.right]]
type = "key"
ctrl = true
alt = true
shift = false
meta = false
vk = 190
label = "."

[[workspaces.knobs]]
label = "Move Amplitude"
face = "f-e4eff98d31f1b76c.png"
press = []

[[workspaces.knobs.left]]
type = "key"
ctrl = true
alt = true
shift = false
meta = false
vk = 189
label = "-"

[[workspaces.knobs.right]]
type = "key"
ctrl = true
alt = true
shift = false
meta = false
vk = 187
label = "="

[[workspaces.knobs]]
label = "Viewport Zoom"
face = "f-72c545ec91e278d5.png"

[[workspaces.knobs.press]]
type = "key"
ctrl = false
alt = false
shift = false
meta = true
vk = 70
label = "F"

[[workspaces.knobs.left]]
type = "key"
ctrl = false
alt = false
shift = false
meta = true
vk = 189
label = "-"

[[workspaces.knobs.right]]
type = "key"
ctrl = false
alt = false
shift = false
meta = true
vk = 187
label = "="

[[workspaces.knobs]]
label = "Frame Scrub"
face = "f-688631725cfbca0a.png"

[[workspaces.knobs.press]]
type = "bridge"
app = "prismforge"
op = "play_pause"
args = {}

[[workspaces.knobs.press.fallback]]
type = "key"
ctrl = false
alt = false
shift = false
meta = false
vk = 32
label = "Space"

[[workspaces.knobs.left]]
type = "bridge"
app = "prismforge"
op = "prev_frame"
args = {}

[[workspaces.knobs.left.fallback]] # ArrowLeft
type = "key"
ctrl = false
alt = false
shift = false
meta = false
vk = 37
label = "Left"

[[workspaces.knobs.right]]
type = "bridge"
app = "prismforge"
op = "next_frame"
args = {}

[[workspaces.knobs.right.fallback]] # ArrowRight
type = "key"
ctrl = false
alt = false
shift = false
meta = false
vk = 39
label = "Right"

[[workspaces.knobs]]
label = "Undo / Redo"
face = "f-2f63ee2707497837.png"
press = []

[[workspaces.knobs.left]]
type = "key"
ctrl = false
alt = false
shift = false
meta = true
vk = 90
label = "Z"

[[workspaces.knobs.right]]
type = "key"
ctrl = false
alt = false
shift = true
meta = true
vk = 90
label = "Z"

[workspaces.wheel]
label = "Frame Scrub"
face = "f-9b0d2febe3fe93e2.png"

[[workspaces.wheel.press]]
type = "bridge"
app = "prismforge"
op = "play_pause"
args = {}

[[workspaces.wheel.press.fallback]]
type = "key"
ctrl = false
alt = false
shift = false
meta = false
vk = 32
label = "Space"

[[workspaces.wheel.left]]
type = "bridge"
app = "prismforge"
op = "prev_frame"
args = {}

[[workspaces.wheel.left.fallback]] # ArrowLeft
type = "key"
ctrl = false
alt = false
shift = false
meta = false
vk = 37
label = "Left"

[[workspaces.wheel.right]]
type = "bridge"
app = "prismforge"
op = "next_frame"
args = {}

[[workspaces.wheel.right.fallback]] # ArrowRight
type = "key"
ctrl = false
alt = false
shift = false
meta = false
vk = 39
label = "Right"

[[workspaces]]
name = "Animation"

[[workspaces.cells]]
label = "Play / Pause"
face = "f-b3c37294840db0b4.png"
live = "prismforge:playing"
lit = "prismforge:playing"
toggle = false

[[workspaces.cells.steps]]
type = "bridge"
app = "prismforge"
op = "play_pause"
args = {}

[[workspaces.cells.steps.fallback]]
type = "key"
ctrl = false
alt = false
shift = false
meta = false
vk = 32
label = "Space"

[[workspaces.cells]]
label = "Prev Frame"
face = "f-6b534f3cbea1a019.png"
toggle = false

[[workspaces.cells.steps]]
type = "bridge"
app = "prismforge"
op = "prev_frame"
args = {}

[[workspaces.cells.steps.fallback]] # ArrowLeft
type = "key"
ctrl = false
alt = false
shift = false
meta = false
vk = 37
label = "Left"

[[workspaces.cells]]
label = "Next Frame"
face = "f-41dd238b3f0d9bae.png"
toggle = false

[[workspaces.cells.steps]]
type = "bridge"
app = "prismforge"
op = "next_frame"
args = {}

[[workspaces.cells.steps.fallback]] # ArrowRight
type = "key"
ctrl = false
alt = false
shift = false
meta = false
vk = 39
label = "Right"

[[workspaces.cells]]
label = "Key Pose"
face = "f-8d313e43e6e6b1e4.png"
toggle = false

[[workspaces.cells.steps]]
type = "key"
ctrl = false
alt = false
shift = false
meta = true
vk = 75
label = "K"

[[workspaces.cells]]
label = "New Move"
face = "f-599d0e7ca1b61d34.png"
toggle = false

[[workspaces.cells.steps]]
type = "key"
ctrl = false
alt = false
shift = true
meta = true
vk = 78
label = "N"

[[workspaces.cells]]
label = "Duplicate"
face = "f-0be909337fef0b3a.png"
toggle = false

[[workspaces.cells.steps]]
type = "key"
ctrl = false
alt = false
shift = false
meta = true
vk = 68
label = "D"

[[workspaces.cells]]
label = "Subtle ×0.9"
face = "f-24ae290a78196cd6.png"
toggle = false

[[workspaces.cells.steps]]
type = "key"
ctrl = true
alt = true
shift = false
meta = false
vk = 189
label = "-"

[[workspaces.cells]]
label = "Bold ×1.1"
face = "f-111878bedecf5960.png"
toggle = false

[[workspaces.cells.steps]]
type = "key"
ctrl = true
alt = true
shift = false
meta = false
vk = 187
label = "="

[[workspaces.cells]]
label = "Auto-Treat Rx"
face = "f-b02b96655a154440.png"
toggle = false

[[workspaces.cells.steps]]
type = "bridge"
app = "prismforge"
op = "one_click_rig"
args = {}

[[workspaces.cells.steps.fallback]]
type = "key"
ctrl = false
alt = true
shift = false
meta = true
vk = 82
label = "R"

[[workspaces.cells]]
label = "Problems QA"
face = "f-8d082c05497116b6.png"
toggle = false

[[workspaces.cells.steps]]
type = "key"
ctrl = false
alt = true
shift = false
meta = true
vk = 80
label = "P"

[[workspaces.cells]]
label = "Build Mode"
face = "f-ef58e873703768c0.png"
toggle = false

[[workspaces.cells.steps]]
type = "key"
ctrl = false
alt = false
shift = true
meta = true
vk = 49
label = "1"

[[workspaces.cells]]
label = "Animate Mode"
face = "f-ea8e8d185499fefc.png"
toggle = false

[[workspaces.cells.steps]]
type = "key"
ctrl = false
alt = false
shift = true
meta = true
vk = 50
label = "2"

[[workspaces.knobs]]
label = "Style Intensity"
face = "f-a5b441dc862f5e9e.png"
press = []

[[workspaces.knobs.left]]
type = "key"
ctrl = true
alt = true
shift = false
meta = false
vk = 219
label = "["

[[workspaces.knobs.right]]
type = "key"
ctrl = true
alt = true
shift = false
meta = false
vk = 221
label = "]"

[[workspaces.knobs]]
label = "2.5D Light Angle"
face = "f-79a011515749872f.png"

[[workspaces.knobs.press]]
type = "key"
ctrl = false
alt = false
shift = true
meta = true
vk = 76
label = "L"

[[workspaces.knobs.left]]
type = "key"
ctrl = true
alt = true
shift = false
meta = false
vk = 188
label = ","

[[workspaces.knobs.right]]
type = "key"
ctrl = true
alt = true
shift = false
meta = false
vk = 190
label = "."

[[workspaces.knobs]]
label = "Move Amplitude"
face = "f-a9db43c7da9a8e2e.png"
press = []

[[workspaces.knobs.left]]
type = "key"
ctrl = true
alt = true
shift = false
meta = false
vk = 189
label = "-"

[[workspaces.knobs.right]]
type = "key"
ctrl = true
alt = true
shift = false
meta = false
vk = 187
label = "="

[[workspaces.knobs]]
label = "Viewport Zoom"
face = "f-423b84a83f8f7aff.png"

[[workspaces.knobs.press]]
type = "key"
ctrl = false
alt = false
shift = false
meta = true
vk = 70
label = "F"

[[workspaces.knobs.left]]
type = "key"
ctrl = false
alt = false
shift = false
meta = true
vk = 189
label = "-"

[[workspaces.knobs.right]]
type = "key"
ctrl = false
alt = false
shift = false
meta = true
vk = 187
label = "="

[[workspaces.knobs]]
label = "Frame Scrub"
face = "f-caa6b0cbe4f394ad.png"

[[workspaces.knobs.press]]
type = "bridge"
app = "prismforge"
op = "play_pause"
args = {}

[[workspaces.knobs.press.fallback]]
type = "key"
ctrl = false
alt = false
shift = false
meta = false
vk = 32
label = "Space"

[[workspaces.knobs.left]]
type = "bridge"
app = "prismforge"
op = "prev_frame"
args = {}

[[workspaces.knobs.left.fallback]] # ArrowLeft
type = "key"
ctrl = false
alt = false
shift = false
meta = false
vk = 37
label = "Left"

[[workspaces.knobs.right]]
type = "bridge"
app = "prismforge"
op = "next_frame"
args = {}

[[workspaces.knobs.right.fallback]] # ArrowRight
type = "key"
ctrl = false
alt = false
shift = false
meta = false
vk = 39
label = "Right"

[[workspaces.knobs]]
label = "Undo / Redo"
face = "f-890daedf2e9319d4.png"
press = []

[[workspaces.knobs.left]]
type = "key"
ctrl = false
alt = false
shift = false
meta = true
vk = 90
label = "Z"

[[workspaces.knobs.right]]
type = "key"
ctrl = false
alt = false
shift = true
meta = true
vk = 90
label = "Z"

[workspaces.wheel]
label = "Frame Scrub"
face = "f-4ceeb9235a6e6038.png"

[[workspaces.wheel.press]]
type = "bridge"
app = "prismforge"
op = "play_pause"
args = {}

[[workspaces.wheel.press.fallback]]
type = "key"
ctrl = false
alt = false
shift = false
meta = false
vk = 32
label = "Space"

[[workspaces.wheel.left]]
type = "bridge"
app = "prismforge"
op = "prev_frame"
args = {}

[[workspaces.wheel.left.fallback]] # ArrowLeft
type = "key"
ctrl = false
alt = false
shift = false
meta = false
vk = 37
label = "Left"

[[workspaces.wheel.right]]
type = "bridge"
app = "prismforge"
op = "next_frame"
args = {}

[[workspaces.wheel.right.fallback]] # ArrowRight
type = "key"
ctrl = false
alt = false
shift = false
meta = false
vk = 39
label = "Right"

[[workspaces]]
name = "FX"

[[workspaces.cells]]
label = "FX Space"
face = "f-dfe8e5ca740278f1.png"
toggle = false

[[workspaces.cells.steps]]
type = "key"
ctrl = false
alt = true
shift = false
meta = true
vk = 50
label = "2"

[[workspaces.cells]]
label = "Ingest FX"
face = "f-2be711fb98277540.png"
toggle = false

[[workspaces.cells.steps]]
type = "key"
ctrl = false
alt = true
shift = false
meta = true
vk = 70
label = "F"

[[workspaces.cells]]
label = "Export Pack"
face = "f-1bf0aa69b93f38de.png"
toggle = false

[[workspaces.cells.steps]]
type = "bridge"
app = "prismforge"
op = "export"
args = {}

[[workspaces.cells.steps.fallback]]
type = "key"
ctrl = false
alt = false
shift = false
meta = true
vk = 69
label = "E"

[[workspaces.cells]]
label = "Play / Pause"
face = "f-7e413d7310ca3d80.png"
live = "prismforge:playing"
lit = "prismforge:playing"
toggle = false

[[workspaces.cells.steps]]
type = "bridge"
app = "prismforge"
op = "play_pause"
args = {}

[[workspaces.cells.steps.fallback]]
type = "key"
ctrl = false
alt = false
shift = false
meta = false
vk = 32
label = "Space"

[[workspaces.cells]]
label = "Prev Frame"
face = "f-d53d591521e3a90c.png"
toggle = false

[[workspaces.cells.steps]]
type = "bridge"
app = "prismforge"
op = "prev_frame"
args = {}

[[workspaces.cells.steps.fallback]] # ArrowLeft
type = "key"
ctrl = false
alt = false
shift = false
meta = false
vk = 37
label = "Left"

[[workspaces.cells]]
label = "Next Frame"
face = "f-2cdde9f2d652db89.png"
toggle = false

[[workspaces.cells.steps]]
type = "bridge"
app = "prismforge"
op = "next_frame"
args = {}

[[workspaces.cells.steps.fallback]] # ArrowRight
type = "key"
ctrl = false
alt = false
shift = false
meta = false
vk = 39
label = "Right"

[[workspaces.cells]]
label = "2.5D Light"
face = "f-d6a771ed43c944bc.png"
lit = "prismforge:lighting_25d"
toggle = false

[[workspaces.cells.steps]]
type = "bridge"
app = "prismforge"
op = "toggle_lighting_25d"
args = {}

[[workspaces.cells.steps.fallback]]
type = "key"
ctrl = false
alt = false
shift = true
meta = true
vk = 76
label = "L"

[[workspaces.cells]]
label = "Zoom Fit"
face = "f-920206cdc6baca63.png"
toggle = false

[[workspaces.cells.steps]]
type = "key"
ctrl = false
alt = false
shift = false
meta = true
vk = 70
label = "F"

[[workspaces.cells]]
label = "Zoom 100%"
face = "f-c4bbaddf506b35c8.png"
toggle = false

[[workspaces.cells.steps]]
type = "key"
ctrl = false
alt = false
shift = false
meta = true
vk = 49
label = "1"

[[workspaces.cells]]
label = "Undo"
face = "f-0ade2abfa2d27cd0.png"
toggle = false

[[workspaces.cells.steps]]
type = "key"
ctrl = false
alt = false
shift = false
meta = true
vk = 90
label = "Z"

[[workspaces.cells]]
label = "Games Space"
face = "f-c2d5c4391cc6f052.png"
toggle = false

[[workspaces.cells.steps]]
type = "key"
ctrl = false
alt = true
shift = false
meta = true
vk = 49
label = "1"

[[workspaces.cells]]
label = "Media Space"
face = "f-b8793f68e2239f03.png"
toggle = false

[[workspaces.cells.steps]]
type = "key"
ctrl = false
alt = true
shift = false
meta = true
vk = 51
label = "3"

[[workspaces.knobs]]
label = "Style Intensity"
face = "f-b6c2321c7f2d5e08.png"
press = []

[[workspaces.knobs.left]]
type = "key"
ctrl = true
alt = true
shift = false
meta = false
vk = 219
label = "["

[[workspaces.knobs.right]]
type = "key"
ctrl = true
alt = true
shift = false
meta = false
vk = 221
label = "]"

[[workspaces.knobs]]
label = "2.5D Light Angle"
face = "f-18f2dea887a3d302.png"

[[workspaces.knobs.press]]
type = "key"
ctrl = false
alt = false
shift = true
meta = true
vk = 76
label = "L"

[[workspaces.knobs.left]]
type = "key"
ctrl = true
alt = true
shift = false
meta = false
vk = 188
label = ","

[[workspaces.knobs.right]]
type = "key"
ctrl = true
alt = true
shift = false
meta = false
vk = 190
label = "."

[[workspaces.knobs]]
label = "Move Amplitude"
face = "f-78ffdfe486895ebb.png"
press = []

[[workspaces.knobs.left]]
type = "key"
ctrl = true
alt = true
shift = false
meta = false
vk = 189
label = "-"

[[workspaces.knobs.right]]
type = "key"
ctrl = true
alt = true
shift = false
meta = false
vk = 187
label = "="

[[workspaces.knobs]]
label = "Viewport Zoom"
face = "f-7b1135254954e704.png"

[[workspaces.knobs.press]]
type = "key"
ctrl = false
alt = false
shift = false
meta = true
vk = 70
label = "F"

[[workspaces.knobs.left]]
type = "key"
ctrl = false
alt = false
shift = false
meta = true
vk = 189
label = "-"

[[workspaces.knobs.right]]
type = "key"
ctrl = false
alt = false
shift = false
meta = true
vk = 187
label = "="

[[workspaces.knobs]]
label = "Frame Scrub"
face = "f-e014123fab2d9b0d.png"

[[workspaces.knobs.press]]
type = "bridge"
app = "prismforge"
op = "play_pause"
args = {}

[[workspaces.knobs.press.fallback]]
type = "key"
ctrl = false
alt = false
shift = false
meta = false
vk = 32
label = "Space"

[[workspaces.knobs.left]]
type = "bridge"
app = "prismforge"
op = "prev_frame"
args = {}

[[workspaces.knobs.left.fallback]] # ArrowLeft
type = "key"
ctrl = false
alt = false
shift = false
meta = false
vk = 37
label = "Left"

[[workspaces.knobs.right]]
type = "bridge"
app = "prismforge"
op = "next_frame"
args = {}

[[workspaces.knobs.right.fallback]] # ArrowRight
type = "key"
ctrl = false
alt = false
shift = false
meta = false
vk = 39
label = "Right"

[[workspaces.knobs]]
label = "Undo / Redo"
face = "f-90446d261ce02298.png"
press = []

[[workspaces.knobs.left]]
type = "key"
ctrl = false
alt = false
shift = false
meta = true
vk = 90
label = "Z"

[[workspaces.knobs.right]]
type = "key"
ctrl = false
alt = false
shift = true
meta = true
vk = 90
label = "Z"

[workspaces.wheel]
label = "Frame Scrub"
face = "f-a90184079967c635.png"

[[workspaces.wheel.press]]
type = "bridge"
app = "prismforge"
op = "play_pause"
args = {}

[[workspaces.wheel.press.fallback]]
type = "key"
ctrl = false
alt = false
shift = false
meta = false
vk = 32
label = "Space"

[[workspaces.wheel.left]]
type = "bridge"
app = "prismforge"
op = "prev_frame"
args = {}

[[workspaces.wheel.left.fallback]] # ArrowLeft
type = "key"
ctrl = false
alt = false
shift = false
meta = false
vk = 37
label = "Left"

[[workspaces.wheel.right]]
type = "bridge"
app = "prismforge"
op = "next_frame"
args = {}

[[workspaces.wheel.right.fallback]] # ArrowRight
type = "key"
ctrl = false
alt = false
shift = false
meta = false
vk = 39
label = "Right"

[[workspaces]]
name = "Audio"

[[workspaces.cells]]
label = "Sound Studio"
face = "f-86c5da0a95c84da0.png"
toggle = false

[[workspaces.cells.steps]]
type = "key"
ctrl = false
alt = true
shift = false
meta = true
vk = 83
label = "S"

[[workspaces.cells]]
label = "Media Space"
face = "f-3c1d966374fca0fe.png"
toggle = false

[[workspaces.cells.steps]]
type = "key"
ctrl = false
alt = true
shift = false
meta = true
vk = 51
label = "3"

[[workspaces.cells]]
label = "Play / Pause"
face = "f-3bb7d95bbabe98f3.png"
live = "prismforge:playing"
lit = "prismforge:playing"
toggle = false

[[workspaces.cells.steps]]
type = "bridge"
app = "prismforge"
op = "play_pause"
args = {}

[[workspaces.cells.steps.fallback]]
type = "key"
ctrl = false
alt = false
shift = false
meta = false
vk = 32
label = "Space"

[[workspaces.cells]]
label = "Prev Frame"
face = "f-54060b8ce91693af.png"
toggle = false

[[workspaces.cells.steps]]
type = "bridge"
app = "prismforge"
op = "prev_frame"
args = {}

[[workspaces.cells.steps.fallback]] # ArrowLeft
type = "key"
ctrl = false
alt = false
shift = false
meta = false
vk = 37
label = "Left"

[[workspaces.cells]]
label = "Next Frame"
face = "f-e68f01e8f2b48c2c.png"
toggle = false

[[workspaces.cells.steps]]
type = "bridge"
app = "prismforge"
op = "next_frame"
args = {}

[[workspaces.cells.steps.fallback]] # ArrowRight
type = "key"
ctrl = false
alt = false
shift = false
meta = false
vk = 39
label = "Right"

[[workspaces.cells]]
label = "Marketing"
face = "f-f31ee4efe44ac863.png"
toggle = false

[[workspaces.cells.steps]]
type = "key"
ctrl = false
alt = false
shift = true
meta = true
vk = 77
label = "M"

[[workspaces.cells]]
label = "AI Bar"
face = "f-567e681f659ec556.png"
toggle = false

[[workspaces.cells.steps]]
type = "key"
ctrl = false
alt = true
shift = false
meta = true
vk = 75
label = "K"

[[workspaces.cells]]
label = "Templates"
face = "f-78e8879bb748b73c.png"
toggle = false

[[workspaces.cells.steps]]
type = "key"
ctrl = false
alt = true
shift = false
meta = true
vk = 84
label = "T"

[[workspaces.cells]]
label = "Export Video"
face = "f-39b021bf349bf65f.png"
toggle = false

[[workspaces.cells.steps]]
type = "bridge"
app = "prismforge"
op = "export"
args = {}

[[workspaces.cells.steps.fallback]]
type = "key"
ctrl = false
alt = false
shift = false
meta = true
vk = 69
label = "E"

[[workspaces.cells]]
label = "Presenter"
face = "f-0cf0a57ae98ada30.png"
toggle = false

[[workspaces.cells.steps]]
type = "key"
ctrl = true
alt = false
shift = false
meta = true
vk = 80
label = "P"

[[workspaces.cells]]
label = "Undo"
face = "f-25c344fa0cd3c8e5.png"
toggle = false

[[workspaces.cells.steps]]
type = "key"
ctrl = false
alt = false
shift = false
meta = true
vk = 90
label = "Z"

[[workspaces.cells]]
label = "Save"
face = "f-bdd0f8e8dfbf1e0b.png"
toggle = false

[[workspaces.cells.steps]]
type = "key"
ctrl = false
alt = false
shift = false
meta = true
vk = 83
label = "S"

[[workspaces.knobs]]
label = "Style Intensity"
face = "f-b580a05fbd01231c.png"
press = []

[[workspaces.knobs.left]]
type = "key"
ctrl = true
alt = true
shift = false
meta = false
vk = 219
label = "["

[[workspaces.knobs.right]]
type = "key"
ctrl = true
alt = true
shift = false
meta = false
vk = 221
label = "]"

[[workspaces.knobs]]
label = "2.5D Light Angle"
face = "f-d89c615cfc6bab3a.png"

[[workspaces.knobs.press]]
type = "key"
ctrl = false
alt = false
shift = true
meta = true
vk = 76
label = "L"

[[workspaces.knobs.left]]
type = "key"
ctrl = true
alt = true
shift = false
meta = false
vk = 188
label = ","

[[workspaces.knobs.right]]
type = "key"
ctrl = true
alt = true
shift = false
meta = false
vk = 190
label = "."

[[workspaces.knobs]]
label = "Move Amplitude"
face = "f-8ef7874ea8077c0e.png"
press = []

[[workspaces.knobs.left]]
type = "key"
ctrl = true
alt = true
shift = false
meta = false
vk = 189
label = "-"

[[workspaces.knobs.right]]
type = "key"
ctrl = true
alt = true
shift = false
meta = false
vk = 187
label = "="

[[workspaces.knobs]]
label = "Viewport Zoom"
face = "f-993a7a42be5860da.png"

[[workspaces.knobs.press]]
type = "key"
ctrl = false
alt = false
shift = false
meta = true
vk = 70
label = "F"

[[workspaces.knobs.left]]
type = "key"
ctrl = false
alt = false
shift = false
meta = true
vk = 189
label = "-"

[[workspaces.knobs.right]]
type = "key"
ctrl = false
alt = false
shift = false
meta = true
vk = 187
label = "="

[[workspaces.knobs]]
label = "Frame Scrub"
face = "f-c7147eebf6157fa8.png"

[[workspaces.knobs.press]]
type = "bridge"
app = "prismforge"
op = "play_pause"
args = {}

[[workspaces.knobs.press.fallback]]
type = "key"
ctrl = false
alt = false
shift = false
meta = false
vk = 32
label = "Space"

[[workspaces.knobs.left]]
type = "bridge"
app = "prismforge"
op = "prev_frame"
args = {}

[[workspaces.knobs.left.fallback]] # ArrowLeft
type = "key"
ctrl = false
alt = false
shift = false
meta = false
vk = 37
label = "Left"

[[workspaces.knobs.right]]
type = "bridge"
app = "prismforge"
op = "next_frame"
args = {}

[[workspaces.knobs.right.fallback]] # ArrowRight
type = "key"
ctrl = false
alt = false
shift = false
meta = false
vk = 39
label = "Right"

[[workspaces.knobs]]
label = "Undo / Redo"
face = "f-2293b0f250af2a3d.png"
press = []

[[workspaces.knobs.left]]
type = "key"
ctrl = false
alt = false
shift = false
meta = true
vk = 90
label = "Z"

[[workspaces.knobs.right]]
type = "key"
ctrl = false
alt = false
shift = true
meta = true
vk = 90
label = "Z"

[workspaces.wheel]
label = "Frame Scrub"
face = "f-f298bd95309de0d2.png"

[[workspaces.wheel.press]]
type = "bridge"
app = "prismforge"
op = "play_pause"
args = {}

[[workspaces.wheel.press.fallback]]
type = "key"
ctrl = false
alt = false
shift = false
meta = false
vk = 32
label = "Space"

[[workspaces.wheel.left]]
type = "bridge"
app = "prismforge"
op = "prev_frame"
args = {}

[[workspaces.wheel.left.fallback]] # ArrowLeft
type = "key"
ctrl = false
alt = false
shift = false
meta = false
vk = 37
label = "Left"

[[workspaces.wheel.right]]
type = "bridge"
app = "prismforge"
op = "next_frame"
args = {}

[[workspaces.wheel.right.fallback]] # ArrowRight
type = "key"
ctrl = false
alt = false
shift = false
meta = false
vk = 39
label = "Right"

[buttons.blank]
label = ""
steps = []
toggle = false

[buttons.fn-left]
label = ""
toggle = false

[[buttons.fn-left.steps]]
type = "workspace"
target = "prev"

[buttons.fn-right]
label = ""
toggle = false

[[buttons.fn-right.steps]]
type = "workspace"
target = "next"

[buttons.home]
label = ""
toggle = false

[[buttons.home.steps]]
type = "bridge"
app = "prismforge"
op = "focus_prismforge"
args = {}

[[buttons.home.steps]]
type = "workspace"
target = "home"

[buttons.keyboard]
label = ""
toggle = false

[[buttons.keyboard.steps]]
type = "key"
ctrl = false
alt = false
shift = false
meta = true
vk = 191
label = "/"

[buttons.left]
label = ""
toggle = false

[[buttons.left.steps]] # ArrowLeft
type = "key"
ctrl = false
alt = false
shift = false
meta = false
vk = 37
label = "Left"

[buttons.right]
label = ""
toggle = false

[[buttons.right.steps]] # ArrowRight
type = "key"
ctrl = false
alt = false
shift = false
meta = false
vk = 39
label = "Right"

[buttons.up]
label = ""
toggle = false

[[buttons.up.steps]] # ArrowUp
type = "key"
ctrl = false
alt = false
shift = false
meta = false
vk = 38
label = "Up"

[buttons.down]
label = ""
toggle = false

[[buttons.down.steps]] # ArrowDown
type = "key"
ctrl = false
alt = false
shift = false
meta = false
vk = 40
label = "Down"

[buttons.return]
label = ""
toggle = false

[[buttons.return.steps]]
type = "key"
ctrl = false
alt = false
shift = false
meta = false
vk = 13
label = "Enter"

[buttons.save]
label = ""
toggle = false

[[buttons.save.steps]]
type = "key"
ctrl = false
alt = false
shift = false
meta = true
vk = 83
label = "S"

[buttons.undo]
label = ""
toggle = false

[[buttons.undo.steps]]
type = "key"
ctrl = false
alt = false
shift = false
meta = true
vk = 90
label = "Z"

[mode_workspaces]
"#;

    fn key_step(vk: u16, label: &str) -> ConsoleStep {
        ConsoleStep::Key {
            ctrl: false,
            alt: false,
            shift: false,
            meta: false,
            vk,
            label: label.to_string(),
        }
    }

    fn bridge_step(op: &str, fallback: Vec<ConsoleStep>) -> ConsoleStep {
        ConsoleStep::Bridge {
            app: "prismforge".to_string(),
            op: op.to_string(),
            args: serde_json::json!({}),
            fallback,
        }
    }

    #[test]
    fn generated_prismforge_profile_keeps_bridge_steps_and_live_bindings() {
        let tmp = tempfile::tempdir().unwrap();
        let store = ConsoleStore::new(tmp.path());
        store
            .save(&ConsoleProfile {
                id: "prismforge".into(),
                name: "PrismForge".into(),
                ..Default::default()
            })
            .unwrap();
        std::fs::write(
            tmp.path().join("prismforge/profile.toml"),
            PRISMFORGE_PROFILE_TOML,
        )
        .unwrap();

        let loaded = ConsoleStore::load_dir(&tmp.path().join("prismforge"))
            .expect("the generated prismforge profile must parse");
        assert_eq!(loaded.id, "prismforge");
        assert_eq!(loaded.apps, vec!["prismforge".to_string()]);
        let ws = &loaded.workspaces[0];
        // `live`/`lit` name the bridge state keys the tiles mirror. This mirrors the
        // generated profile's `Director` page (one tile per binding shape).
        assert_eq!(ws.cells.len(), 4);

        // Bridge steps survive the parse with their keystroke fallbacks attached.
        assert_eq!(
            ws.cells[0].steps,
            vec![bridge_step(
                "one_click_rig",
                vec![ConsoleStep::Key {
                    ctrl: false,
                    alt: true,
                    shift: false,
                    meta: true,
                    vk: 82,
                    label: "R".to_string(),
                }],
            )]
        );
        assert_eq!(
            ws.cells[1].steps,
            vec![bridge_step("play_pause", vec![key_step(32, "Space")])]
        );
        assert_eq!(
            ws.wheel.left,
            vec![bridge_step("prev_frame", vec![key_step(37, "Left")])]
        );
        assert_eq!(
            ws.wheel.right,
            vec![bridge_step("next_frame", vec![key_step(39, "Right")])]
        );

        // `live`/`lit` name the bridge state keys the tiles mirror.
        assert_eq!(ws.cells[1].live.as_deref(), Some("prismforge:playing"));
        assert_eq!(ws.cells[1].lit.as_deref(), Some("prismforge:playing"));
        assert_eq!(ws.cells[2].lit.as_deref(), Some("prismforge:lighting_25d"));
        assert_eq!(ws.cells[3].lit.as_deref(), Some("prismforge:puppet_25d"));
        assert_eq!(ws.cells[0].live.as_deref(), Some("prismforge:mode"));

        // The home round button focuses the app before switching workspace.
        assert_eq!(
            loaded.buttons["home"].steps,
            vec![
                bridge_step("focus_prismforge", vec![]),
                ConsoleStep::Workspace {
                    target: "home".to_string(),
                },
            ]
        );

        // A store save/load roundtrip is byte-stable and keeps every bridge step
        // and binding.
        let listed = store.list();
        let prismforge = listed
            .iter()
            .find(|p| p.id == "prismforge")
            .expect("the prismforge profile is listed");
        assert_eq!(prismforge.workspaces[0].cells[1].steps, ws.cells[1].steps);
        assert_eq!(prismforge.workspaces[0].cells[2].lit, ws.cells[2].lit);

        store.save(prismforge).unwrap();
        let raw = std::fs::read_to_string(tmp.path().join("prismforge/profile.toml")).unwrap();
        let reloaded = ConsoleStore::load_dir(&tmp.path().join("prismforge"))
            .expect("the saved prismforge profile must parse");
        assert_eq!(reloaded, *prismforge);
        assert_eq!(
            std::fs::read_to_string(tmp.path().join("prismforge/profile.toml")).unwrap(),
            raw,
            "a load/save roundtrip must not change the profile"
        );
        assert_eq!(
            store.list().len(),
            1,
            "the roundtrip adds no second profile"
        );
    }

    /// Loads the complete 5-workspace PrismForge profile (as generated by the Python
    /// installer) and verifies that all bridge steps, keystroke fallbacks, and
    /// `live`/`lit` bindings survive a full parse → store → save → reload roundtrip.
    ///
    /// This test exercises the exact TOML shape produced by
    /// `PrismForge/tools/openlogi/install_prismforge_profile.py` and the CoreGraphics
    /// fallback in `LoupedeckDeckPopover.swift`. It must stay in sync with both.
    #[test]
    fn full_prismforge_profile_roundtrip_keeps_all_bridge_steps_and_live_bindings() {
        let tmp = tempfile::tempdir().unwrap();
        let store = ConsoleStore::new(tmp.path());
        store
            .save(&ConsoleProfile {
                id: "prismforge".into(),
                name: "PrismForge".into(),
                ..Default::default()
            })
            .unwrap();
        std::fs::write(
            tmp.path().join("prismforge/profile.toml"),
            FULL_PRISMFORGE_PROFILE_TOML,
        )
        .unwrap();

        let loaded = ConsoleStore::load_dir(&tmp.path().join("prismforge"))
            .expect("the full generated prismforge profile must parse");
        assert_eq!(loaded.id, "prismforge");
        assert_eq!(loaded.apps, vec!["prismforge".to_string()]);
        assert_eq!(loaded.workspaces.len(), 5, "must have 5 workspaces");
        assert_eq!(
            loaded
                .workspaces
                .iter()
                .map(|w| w.name.clone())
                .collect::<Vec<_>>(),
            vec!["Director", "Lookbook", "Animation", "FX", "Audio"]
        );

        // Every workspace has 12 tiles, 6 knobs, and a wheel.
        for ws in &loaded.workspaces {
            assert_eq!(
                ws.cells.len(),
                12,
                "workspace {} must have 12 tiles",
                ws.name
            );
            assert_eq!(ws.knobs.len(), 6, "workspace {} must have 6 knobs", ws.name);
            assert_eq!(ws.wheel.label, "Frame Scrub");
        }

        // Verify bridge steps exist on expected tiles across all workspaces.
        // Map: (workspace_name, tile_label) -> expected bridge op
        let expected_bridge_tiles: &[(&str, &str, &str)] = &[
            ("Director", "Auto-Treat Rx", "one_click_rig"),
            ("Director", "Play / Pause", "play_pause"),
            ("Director", "Export", "export"),
            ("Lookbook", "Auto-Treat Rx", "one_click_rig"),
            ("Lookbook", "2.5D Light", "toggle_lighting_25d"),
            ("Lookbook", "2.5D Puppet", "toggle_puppet_25d"),
            ("Lookbook", "Play / Pause", "play_pause"),
            ("Animation", "Play / Pause", "play_pause"),
            ("Animation", "Prev Frame", "prev_frame"),
            ("Animation", "Next Frame", "next_frame"),
            ("Animation", "Auto-Treat Rx", "one_click_rig"),
            ("FX", "Export Pack", "export"),
            ("FX", "Play / Pause", "play_pause"),
            ("FX", "Prev Frame", "prev_frame"),
            ("FX", "Next Frame", "next_frame"),
            ("FX", "2.5D Light", "toggle_lighting_25d"),
            ("Audio", "Play / Pause", "play_pause"),
            ("Audio", "Prev Frame", "prev_frame"),
            ("Audio", "Next Frame", "next_frame"),
            ("Audio", "Export Video", "export"),
        ];

        for (ws_name, tile_label, expected_op) in expected_bridge_tiles {
            let ws = loaded
                .workspaces
                .iter()
                .find(|w| w.name == *ws_name)
                .unwrap_or_else(|| panic!("workspace {ws_name} not found"));
            let cell = ws
                .cells
                .iter()
                .find(|c| c.label == *tile_label)
                .unwrap_or_else(|| panic!("tile {tile_label} not found in workspace {ws_name}"));
            assert_eq!(
                cell.steps.len(),
                1,
                "tile {tile_label} in {ws_name} must have exactly one step"
            );
            match &cell.steps[0] {
                ConsoleStep::Bridge { op, fallback, .. } => {
                    assert_eq!(
                        op, expected_op,
                        "tile {tile_label} in {ws_name} must have op {expected_op}"
                    );
                    assert!(
                        !fallback.is_empty(),
                        "bridge step for {tile_label} in {ws_name} must have a keystroke fallback"
                    );
                    // Verify fallback is a keystroke
                    match &fallback[0] {
                        ConsoleStep::Key { .. } => {}
                        other => panic!(
                            "fallback for {tile_label} in {ws_name} must be a Key step, got {other:?}"
                        ),
                    }
                }
                other => {
                    panic!("tile {tile_label} in {ws_name} must be a Bridge step, got {other:?}")
                }
            }
        }

        // Verify wheel bridge steps on every workspace.
        for ws in &loaded.workspaces {
            match &ws.wheel.press[0] {
                ConsoleStep::Bridge { op, fallback, .. } => {
                    assert_eq!(op, "play_pause");
                    assert!(!fallback.is_empty());
                }
                other => panic!("wheel.press in {} must be Bridge, got {:?}", ws.name, other),
            }
            match &ws.wheel.left[0] {
                ConsoleStep::Bridge { op, fallback, .. } => {
                    assert_eq!(op, "prev_frame");
                    assert!(!fallback.is_empty());
                }
                other => panic!("wheel.left in {} must be Bridge, got {:?}", ws.name, other),
            }
            match &ws.wheel.right[0] {
                ConsoleStep::Bridge { op, fallback, .. } => {
                    assert_eq!(op, "next_frame");
                    assert!(!fallback.is_empty());
                }
                other => panic!("wheel.right in {} must be Bridge, got {:?}", ws.name, other),
            }
        }

        // Verify Frame Scrub knob bridge steps on every workspace.
        for ws in &loaded.workspaces {
            let frame_scrub = ws
                .knobs
                .iter()
                .find(|k| k.label == "Frame Scrub")
                .unwrap_or_else(|| panic!("Frame Scrub knob not found in {}", ws.name));
            match &frame_scrub.press[0] {
                ConsoleStep::Bridge { op, fallback, .. } => {
                    assert_eq!(op, "play_pause");
                    assert!(!fallback.is_empty());
                }
                other => panic!(
                    "Frame Scrub press in {} must be Bridge, got {:?}",
                    ws.name, other
                ),
            }
            match &frame_scrub.left[0] {
                ConsoleStep::Bridge { op, fallback, .. } => {
                    assert_eq!(op, "prev_frame");
                    assert!(!fallback.is_empty());
                }
                other => panic!(
                    "Frame Scrub left in {} must be Bridge, got {:?}",
                    ws.name, other
                ),
            }
            match &frame_scrub.right[0] {
                ConsoleStep::Bridge { op, fallback, .. } => {
                    assert_eq!(op, "next_frame");
                    assert!(!fallback.is_empty());
                }
                other => panic!(
                    "Frame Scrub right in {} must be Bridge, got {:?}",
                    ws.name, other
                ),
            }
        }

        // Verify live/lit bindings on state-mirroring tiles.
        // Play / Pause tiles: live = prismforge:playing, lit = prismforge:playing
        for ws_name in ["Director", "Lookbook", "Animation", "FX", "Audio"] {
            let ws = loaded
                .workspaces
                .iter()
                .find(|w| w.name == ws_name)
                .unwrap();
            let cell = ws.cells.iter().find(|c| c.label == "Play / Pause").unwrap();
            assert_eq!(
                cell.live.as_deref(),
                Some("prismforge:playing"),
                "Play / Pause in {ws_name} must have live=prismforge:playing"
            );
            assert_eq!(
                cell.lit.as_deref(),
                Some("prismforge:playing"),
                "Play / Pause in {ws_name} must have lit=prismforge:playing"
            );
        }

        // 2.5D Light tiles: lit = prismforge:lighting_25d (only in Lookbook and FX)
        for ws_name in ["Lookbook", "FX"] {
            let ws = loaded
                .workspaces
                .iter()
                .find(|w| w.name == ws_name)
                .unwrap();
            let cell = ws.cells.iter().find(|c| c.label == "2.5D Light").unwrap();
            assert_eq!(
                cell.lit.as_deref(),
                Some("prismforge:lighting_25d"),
                "2.5D Light in {ws_name} must have lit=prismforge:lighting_25d"
            );
        }

        // 2.5D Puppet tiles: lit = prismforge:puppet_25d (only in Lookbook)
        let ws = loaded
            .workspaces
            .iter()
            .find(|w| w.name == "Lookbook")
            .unwrap();
        let cell = ws.cells.iter().find(|c| c.label == "2.5D Puppet").unwrap();
        assert_eq!(
            cell.lit.as_deref(),
            Some("prismforge:puppet_25d"),
            "2.5D Puppet in Lookbook must have lit=prismforge:puppet_25d"
        );

        // Home button has focus_prismforge bridge step followed by workspace home step.
        assert_eq!(
            loaded.buttons["home"].steps.len(),
            2,
            "home button must have two steps"
        );
        match &loaded.buttons["home"].steps[0] {
            ConsoleStep::Bridge {
                app,
                op,
                args,
                fallback,
            } => {
                assert_eq!(app, "prismforge");
                assert_eq!(op, "focus_prismforge");
                assert_eq!(args, &serde_json::json!({}));
                assert!(
                    fallback.is_empty(),
                    "focus_prismforge should have no fallback"
                );
            }
            other => {
                panic!("home button first step must be Bridge focus_prismforge, got {other:?}")
            }
        }
        match &loaded.buttons["home"].steps[1] {
            ConsoleStep::Workspace { target } => {
                assert_eq!(target, "home");
            }
            other => panic!("home button second step must be Workspace home, got {other:?}"),
        }

        // A store save/load roundtrip is byte-stable and keeps every bridge step
        // and binding.
        let listed = store.list();
        let prismforge = listed
            .iter()
            .find(|p| p.id == "prismforge")
            .expect("the prismforge profile is listed");
        assert_eq!(prismforge.workspaces.len(), 5);
        assert_eq!(
            prismforge.workspaces[0].cells[1].steps,
            loaded.workspaces[0].cells[1].steps
        );
        assert_eq!(
            prismforge.workspaces[0].cells[2].lit,
            loaded.workspaces[0].cells[2].lit
        );

        store.save(prismforge).unwrap();
        let raw = std::fs::read_to_string(tmp.path().join("prismforge/profile.toml")).unwrap();
        let reloaded = ConsoleStore::load_dir(&tmp.path().join("prismforge"))
            .expect("the saved prismforge profile must parse");
        assert_eq!(reloaded, *prismforge);
        assert_eq!(
            std::fs::read_to_string(tmp.path().join("prismforge/profile.toml")).unwrap(),
            raw,
            "a load/save roundtrip must not change the profile"
        );
        assert_eq!(
            store.list().len(),
            1,
            "the roundtrip adds no second profile"
        );
    }
}
