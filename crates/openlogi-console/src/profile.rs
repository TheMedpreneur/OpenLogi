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
        if validate_id(profile_id).is_err() || face_name.contains(['/', '\\']) || face_name.is_empty() {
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
    pub fn save_face_png(&self, profile_id: &str, png_bytes: &[u8]) -> Result<String, ProfileError> {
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
    let wheel = v
        .get("wheel")
        .map(parse_legacy_dial)
        .unwrap_or_default();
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
        face: v.get("face").and_then(|s| s.as_str()).map(ToString::to_string),
        steps: parse_legacy_steps(v.get("steps")),
        live: v.get("live").and_then(|s| s.as_str()).map(ToString::to_string),
        lit: v.get("lit").and_then(|s| s.as_str()).map(ToString::to_string),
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
        face: v.get("face").and_then(|s| s.as_str()).map(ToString::to_string),
        press: parse_legacy_steps(v.get("press")),
        left: parse_legacy_steps(v.get("left")),
        right: parse_legacy_steps(v.get("right")),
        live: v.get("live").and_then(|s| s.as_str()).map(ToString::to_string),
        lit: v.get("lit").and_then(|s| s.as_str()).map(ToString::to_string),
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
            ctrl: v.get("ctrl").and_then(serde_json::Value::as_bool).unwrap_or(false),
            alt: v.get("alt").and_then(serde_json::Value::as_bool).unwrap_or(false),
            shift: v.get("shift").and_then(serde_json::Value::as_bool).unwrap_or(false),
            meta: v.get("meta").and_then(serde_json::Value::as_bool).unwrap_or(false),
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
            args: v.get("args").cloned().unwrap_or_else(|| serde_json::json!({})),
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
}
