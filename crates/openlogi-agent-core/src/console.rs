//! Unified creative console runtime, cross-device action routing, and haptic alert bus.
//!
//! Bridges `openlogi-console` (Loupedeck CT/Live, Razer Stream Controller, future MX Creative
//! Console) into `openlogi-agent-core` so one resident daemon owns:
//! - Foreground-app profile switching (driven by `watchers/foreground_app.rs`).
//! - Cross-device action translation into `openlogi-core::binding::Action` (executed by
//!   `openlogi-inject` / HID++ hardware dispatcher).
//! - Localhost TCP app bridges (Blender `:47710`, Unreal `:47711`, Prismfield `:47712`)
//!   with rising-edge haptic fan-out to both the console and haptic-capable OpenLogi mice.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};

use openlogi_console::bridge::{AlertBuzzer, BridgeClient, BridgeEndpoint, load_or_create_token};
use openlogi_console::commands::VibratePattern;
use openlogi_console::discovery::ConsoleModel;
use openlogi_console::models::{PixelEndian, button_name, descriptor_for, page_button_name};
use openlogi_console::profile::{
    ConsoleProfile, ConsoleStep, ConsoleStore, ControlDef, DialDef, TouchStripDef, WorkspaceDef,
    normalize_app,
};
use openlogi_console::render::{fill_rect_rgb565, render_png_to_rgb565, solid_rgb565};
use openlogi_core::app::ForegroundApp;
use openlogi_core::binding::Action;
use openlogi_core::config::ConsoleConfig;
use openlogi_core::device::ConsoleCapabilities;
use openlogi_ipc::{ConsoleBridgeSnapshot, ConsoleInputEvent, ObservedConsole};
use tracing::{debug, info, warn};

use crate::observable::ObservableState;

/// How long a press must be held before it counts as a long press.
const LONG_PRESS_AFTER: Duration = Duration::from_millis(500);

/// How much further a dial must turn to earn one more step of acceleration,
/// counted in the event's `delta`. A single detent (`|delta| = 1`) stays one step.
const ACCEL_DELTA_PER_STEP: u8 = 16;

/// Thickness and colour of the frame drawn around a control whose `lit`
/// binding is on.
const LIT_FRAME_PX: u16 = 4;
const LIT_FRAME_RGB: [u8; 3] = [255, 196, 64];

/// Size and inset of the badge drawn on a control with a `live` binding, and
/// its colour when the bound value is on and when it is off.
const LIVE_BADGE_PX: u16 = 14;
const LIVE_BADGE_INSET: u16 = 6;
const LIVE_ON_RGB: [u8; 3] = [64, 220, 110];
const LIVE_OFF_RGB: [u8; 3] = [86, 94, 110];

/// A control definition that is drawn on the display and carries `live` and
/// `lit` bindings: a tile, a knob, the wheel, the touch strip.
trait BoundFace {
    /// Name of the face image to draw.
    fn face(&self) -> Option<&str>;
    /// Binding (`"<app>:<state-key>"`) whose value the control shows as a badge.
    fn live(&self) -> Option<&str>;
    /// Binding whose value being on lights the control up.
    fn lit(&self) -> Option<&str>;
}

impl BoundFace for ControlDef {
    fn face(&self) -> Option<&str> {
        self.face.as_deref()
    }

    fn live(&self) -> Option<&str> {
        self.live.as_deref()
    }

    fn lit(&self) -> Option<&str> {
        self.lit.as_deref()
    }
}

impl BoundFace for DialDef {
    fn face(&self) -> Option<&str> {
        self.face.as_deref()
    }

    fn live(&self) -> Option<&str> {
        self.live.as_deref()
    }

    fn lit(&self) -> Option<&str> {
        self.lit.as_deref()
    }
}

impl BoundFace for TouchStripDef {
    fn face(&self) -> Option<&str> {
        self.face.as_deref()
    }

    fn live(&self) -> Option<&str> {
        self.live.as_deref()
    }

    fn lit(&self) -> Option<&str> {
        self.lit.as_deref()
    }
}

/// Whether a bridge state value counts as on.
fn state_is_truthy(value: &str) -> bool {
    !matches!(
        value.trim().to_ascii_lowercase().as_str(),
        "" | "false" | "0" | "off" | "no"
    )
}

/// What `binding` resolves to in `states`.
fn bound_value<'a>(
    binding: Option<&'a str>,
    states: &'a BTreeMap<String, Option<String>>,
) -> Option<&'a str> {
    binding
        .and_then(|binding| states.get(binding))
        .and_then(|value| value.as_deref())
}

/// The RGB565 pixels of one drawn control: its face, or the blank fill when it
/// has none, with its `live` and `lit` bindings reflected.
///
/// A `lit` binding whose value is on draws a frame around the face. A `live`
/// binding that resolves draws a badge coloured by whether its value is on. A
/// binding that resolves to nothing (its bridge is not connected, or never
/// reported the key) draws nothing, so the control shows exactly what it showed
/// before bindings existed.
fn face_pixels(
    store: &ConsoleStore,
    profile_id: &str,
    control: Option<&dyn BoundFace>,
    size: [u16; 2],
    endian: PixelEndian,
    blank: [u8; 3],
    states: &BTreeMap<String, Option<String>>,
) -> Vec<u8> {
    let [width, height] = size;
    let mut pixels = control
        .and_then(|c| c.face())
        .and_then(|face| store.read_face(profile_id, face))
        .and_then(|bytes| render_png_to_rgb565(&bytes, width, height, endian).ok())
        .unwrap_or_else(|| solid_rgb565(blank[0], blank[1], blank[2], width, height, endian));
    let lit = || bound_value(control.and_then(|c| c.lit()), states);
    let live = || bound_value(control.and_then(|c| c.live()), states);
    if lit().is_some_and(state_is_truthy) {
        let (w, h, t) = (width, height, LIT_FRAME_PX);
        for rect in [
            [0, 0, w, t],
            [0, h - t, w, t],
            [0, 0, t, h],
            [w - t, 0, t, h],
        ] {
            fill_rect_rgb565(&mut pixels, width, height, endian, rect, LIT_FRAME_RGB);
        }
    }
    if let Some(value) = live() {
        let rgb = if state_is_truthy(value) {
            LIVE_ON_RGB
        } else {
            LIVE_OFF_RGB
        };
        let rect = [
            width - LIVE_BADGE_PX - LIVE_BADGE_INSET,
            height - LIVE_BADGE_PX - LIVE_BADGE_INSET,
            LIVE_BADGE_PX,
            LIVE_BADGE_PX,
        ];
        fill_rect_rgb565(&mut pixels, width, height, endian, rect, rgb);
    }
    pixels
}

/// Haptic pulse request emitted when an ambient bridge alert counter rises.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HapticFanout {
    /// Waveform byte for the Loupedeck CT (`SetVibration`).
    pub console_waveform: u8,
    /// When `true`, also pulse haptic-capable OpenLogi mice (e.g. MX Master 4 `0x19b0`).
    pub pulse_mouse: bool,
}

/// Outbound live hardware commands sent from IPC/UI to the serial worker.
enum HwCommand {
    SetBrightness(u8),
    SetVibration(VibratePattern),
    Redraw,
}

struct ConsoleInner {
    config: ConsoleConfig,
    store: ConsoleStore,
    profiles: Vec<ConsoleProfile>,
    active_profile_idx: Option<usize>,
    pinned_profile_id: Option<String>,
    workspace: usize,
    keys_live: bool,
    brightness: u8,
    connected_serial: Option<String>,
    connected_model: ConsoleModel,
    last_input: Option<ConsoleInputEvent>,
    input_seq: u64,
    last_action: String,
    bridges: BTreeMap<String, BridgeClient>,
    alert_buzzer: AlertBuzzer,
    prismfield_needs_you: u64,
    first_prismfield_poll: bool,
    hw_tx: Option<mpsc::Sender<HwCommand>>,
    /// When the press currently held on each touch started, by [`PressKey`].
    press_started: BTreeMap<PressKey, Instant>,
    /// Each physical button held down whose binding has `long` steps, by
    /// control id.
    held_buttons: BTreeMap<u8, HeldButton>,
    /// Toggle controls (`toggle` + `off_steps`) whose latch is on, by control key.
    toggled_on: BTreeSet<String>,
    /// How long a press must be held to run a control's `long` steps.
    long_press_after: Duration,
}

/// Identifies the touch a start time belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum PressKey {
    /// A touch on the main display, by touch id.
    Touch(u8),
    /// A touch on the strip, by touch id.
    Strip(u8),
}

/// What one physical button event runs.
#[derive(Debug)]
enum ButtonPress {
    /// A knob press: its steps are the knob's own `press` steps.
    Short,
    /// A button's binding, as a press held `held`.
    Press {
        /// The binding, resolved where the button went down.
        binding: Box<ControlDef>,
        /// The key the binding's toggle latch is kept under.
        toggle_key: String,
        /// How long the button was held once it is released; `None` for a
        /// press that runs on the press edge.
        held: Option<Duration>,
    },
    /// A page button with nothing bound for a short press: the default switch
    /// to this workspace.
    DefaultPage(usize),
    /// Nothing: the press is still held, or it is a release nobody waits for.
    Held,
}

/// A physical button held down: when it went down, and the binding it
/// resolved to there.
struct HeldButton {
    started: Instant,
    binding: Box<ControlDef>,
    /// The key the binding's toggle latch is kept under.
    toggle_key: String,
    /// The workspace a page button switches to when its binding has nothing
    /// for the press that ended.
    page: Option<usize>,
}

impl HeldButton {
    /// What releasing the button runs, given how long a long press is.
    fn released(self, long_press_after: Duration) -> ButtonPress {
        let held = self.started.elapsed();
        // A tap on a page button whose binding has nothing for a short press
        // keeps the default switch, like a button without `long` steps.
        match self.page {
            Some(page) if held < long_press_after && self.binding.steps.is_empty() => {
                ButtonPress::DefaultPage(page)
            }
            _ => ButtonPress::Press {
                binding: self.binding,
                toggle_key: self.toggle_key,
                held: Some(held),
            },
        }
    }
}

/// The press behaviour a control's binding defines, as tiles, round and page
/// buttons, and the touch strip all define it.
#[derive(Debug, Clone, Copy, Default)]
struct PressBinding<'a> {
    /// Steps of a short press; for a toggle, the steps that switch it on.
    steps: &'a [ConsoleStep],
    toggle: bool,
    /// The steps that switch a toggle off.
    off_steps: &'a [ConsoleStep],
    /// Steps of a long press.
    long: &'a [ConsoleStep],
}

impl<'a> From<&'a ControlDef> for PressBinding<'a> {
    fn from(binding: &'a ControlDef) -> Self {
        Self {
            steps: &binding.steps,
            toggle: binding.toggle,
            off_steps: &binding.off_steps,
            long: &binding.long,
        }
    }
}

impl<'a> From<&'a TouchStripDef> for PressBinding<'a> {
    fn from(binding: &'a TouchStripDef) -> Self {
        Self {
            steps: &binding.steps,
            toggle: binding.toggle,
            off_steps: &binding.off_steps,
            long: &binding.long,
        }
    }
}

/// How long the press recorded under `key` has been held, and forget it.
fn take_held(guard: &mut ConsoleInner, key: PressKey) -> Option<Duration> {
    guard
        .press_started
        .remove(&key)
        .map(|start| start.elapsed())
}

/// How many times one turn of an accelerating dial runs its steps: one step,
/// and one more for every further [`ACCEL_DELTA_PER_STEP`] of `delta`.
fn accel_repeats(delta: i8) -> usize {
    1 + usize::from(delta.unsigned_abs() / ACCEL_DELTA_PER_STEP)
}

/// Thread-safe handle owned by the agent server and orchestrator.
#[derive(Clone)]
pub struct ConsoleController {
    inner: Arc<Mutex<ConsoleInner>>,
    observable: Arc<ObservableState>,
}

impl ConsoleController {
    /// Construct a new controller, auto-migrating legacy CT Studio profiles if present.
    #[must_use]
    pub fn new(config: ConsoleConfig, observable: Arc<ObservableState>) -> Self {
        let store_root = resolve_profiles_dir(&config);
        let store = ConsoleStore::new(store_root);

        if let Some(legacy_dir) = legacy_ct_studio_profiles_dir() {
            match store.migrate_from_ct_studio(&legacy_dir) {
                Ok(n) if n > 0 => info!(count = n, "migrated legacy CT Studio profiles"),
                Ok(_) => {}
                Err(e) => warn!(error = %e, "could not migrate legacy CT Studio profiles"),
            }
        }

        let profiles = store.list();
        let token = load_or_create_token().unwrap_or_default();
        let mut bridges = BTreeMap::new();
        for (app, ep) in &config.bridges {
            bridges.insert(
                app.clone(),
                BridgeClient::new(
                    BridgeEndpoint {
                        app: app.clone(),
                        port: ep.port,
                        ambient: ep.ambient,
                    },
                    token.clone(),
                ),
            );
        }

        let brightness = config.brightness;
        let default_idx = profiles
            .iter()
            .position(|p| p.id == "studio")
            .or_else(|| (!profiles.is_empty()).then_some(0));
        let default_ws = default_idx
            .and_then(|i| profiles.get(i))
            .map_or(0, |p| p.home_workspace);
        let inner = ConsoleInner {
            config,
            store,
            profiles,
            active_profile_idx: default_idx,
            pinned_profile_id: None,
            workspace: default_ws,
            keys_live: true,
            brightness,
            connected_serial: None,
            connected_model: ConsoleModel::LoupedeckCt,
            last_input: None,
            input_seq: 0,
            last_action: String::new(),
            bridges,
            alert_buzzer: AlertBuzzer::new(Duration::from_secs(5)),
            prismfield_needs_you: 0,
            first_prismfield_poll: true,
            hw_tx: None,
            press_started: BTreeMap::new(),
            held_buttons: BTreeMap::new(),
            toggled_on: BTreeSet::new(),
            long_press_after: LONG_PRESS_AFTER,
        };
        let controller = Self {
            inner: Arc::new(Mutex::new(inner)),
            observable,
        };
        controller.publish_snapshot();
        controller
    }

    /// Apply an updated `[console]` config section after `config.toml` reload.
    pub fn apply_config(&self, config: ConsoleConfig) {
        if let Ok(mut guard) = self.inner.lock() {
            guard.brightness = config.brightness;
            guard.config = config;
        }
        self.publish_snapshot();
    }

    /// React to a native foreground-app change from `watchers/foreground_app.rs`.
    pub fn on_foreground_change(&self, app: Option<&ForegroundApp>) {
        let Some(app) = app else {
            return;
        };
        let norm_id = normalize_app(&app.id);
        let norm_name = normalize_app(&app.display_name);
        let changed = {
            let Ok(mut guard) = self.inner.lock() else {
                return;
            };
            if guard.pinned_profile_id.is_some() {
                return;
            }
            let matched = guard.profiles.iter().position(|p| {
                p.apps
                    .iter()
                    .any(|a| a == &norm_id || a == &norm_name || norm_id.contains(a.as_str()))
            });
            if let Some(idx) = matched
                && guard.active_profile_idx != Some(idx)
            {
                guard.active_profile_idx = Some(idx);
                guard.workspace = guard.profiles[idx].home_workspace;
                if let Some(ref tx) = guard.hw_tx {
                    let _ = tx.send(HwCommand::Redraw);
                }
                true
            } else {
                false
            }
        };
        if changed {
            self.publish_snapshot();
        }
    }

    /// Pin the console to `profile_id`, or `None` to follow foreground applications.
    pub fn pin_profile(&self, profile_id: Option<String>) -> Result<(), String> {
        {
            let mut guard = self
                .inner
                .lock()
                .map_err(|_| "console lock poisoned".to_string())?;
            if let Some(ref id) = profile_id {
                let idx = guard
                    .profiles
                    .iter()
                    .position(|p| p.id == *id || p.name.eq_ignore_ascii_case(id))
                    .ok_or_else(|| format!("console profile '{id}' not found"))?;
                guard.active_profile_idx = Some(idx);
                guard.workspace = guard.profiles[idx].home_workspace;
                guard.pinned_profile_id = Some(guard.profiles[idx].id.clone());
                if let Some(ref tx) = guard.hw_tx {
                    let _ = tx.send(HwCommand::Redraw);
                }
            } else {
                guard.pinned_profile_id = None;
            }
        }
        self.publish_snapshot();
        Ok(())
    }

    /// Switch the active workspace index on the active profile.
    pub fn set_workspace(&self, workspace: usize) -> Result<(), String> {
        {
            let mut guard = self
                .inner
                .lock()
                .map_err(|_| "console lock poisoned".to_string())?;
            guard.workspace = workspace;
            if let Some(ref tx) = guard.hw_tx {
                let _ = tx.send(HwCommand::Redraw);
            }
        }
        self.publish_snapshot();
        Ok(())
    }

    /// Switch workspace by symbolic target (`"next"`, `"prev"`, `"home"`, or workspace name).
    pub fn switch_workspace_target(&self, target: &str) -> Result<(), String> {
        {
            let mut guard = self
                .inner
                .lock()
                .map_err(|_| "console lock poisoned".to_string())?;
            let Some(idx) = guard.active_profile_idx else {
                return Err("no active console profile".into());
            };
            let ws_count = guard.profiles[idx].workspaces.len().max(1);
            let home = guard.profiles[idx].home_workspace.min(ws_count - 1);
            match target.trim().to_ascii_lowercase().as_str() {
                "next" => guard.workspace = (guard.workspace + 1) % ws_count,
                "prev" | "previous" => {
                    guard.workspace = (guard.workspace + ws_count - 1) % ws_count;
                }
                "home" => guard.workspace = home,
                named => {
                    if let Some(found) = guard.profiles[idx]
                        .workspaces
                        .iter()
                        .position(|w| w.name.eq_ignore_ascii_case(named))
                    {
                        guard.workspace = found;
                    } else {
                        return Err(format!("workspace '{target}' not found"));
                    }
                }
            }
        }
        self.publish_snapshot();
        Ok(())
    }

    /// Toggle whether console presses inject live OS actions or report-only for editing.
    pub fn set_keys_live(&self, live: bool) -> Result<(), String> {
        {
            let mut guard = self
                .inner
                .lock()
                .map_err(|_| "console lock poisoned".to_string())?;
            guard.keys_live = live;
        }
        self.publish_snapshot();
        Ok(())
    }

    /// Set console backlight brightness (`0..=100`).
    pub fn set_brightness(&self, percent: u8) -> Result<(), String> {
        let clamped = percent.min(100);
        {
            let mut guard = self
                .inner
                .lock()
                .map_err(|_| "console lock poisoned".to_string())?;
            guard.brightness = clamped;
            if let Some(ref tx) = guard.hw_tx {
                let _ = tx.send(HwCommand::SetBrightness(clamped));
            }
        }
        self.publish_snapshot();
        Ok(())
    }

    /// Trigger a haptic pattern on the console (and log when no hardware is connected).
    pub fn trigger_haptic(&self, waveform: u8) -> Result<(), String> {
        let pattern = VibratePattern::from_byte(waveform);
        let guard = self
            .inner
            .lock()
            .map_err(|_| "console lock poisoned".to_string())?;
        if !guard.config.haptics {
            return Ok(());
        }
        if let Some(ref tx) = guard.hw_tx {
            let _ = tx.send(HwCommand::SetVibration(pattern));
        }
        debug!(
            ?pattern,
            connected = guard.connected_serial.is_some(),
            "console haptic requested"
        );
        Ok(())
    }

    /// Import a `.lp5` archive into the unified OpenLogi console profile store.
    pub fn import_lp5(&self, path: &Path) -> Result<String, String> {
        let id = {
            let mut guard = self
                .inner
                .lock()
                .map_err(|_| "console lock poisoned".to_string())?;
            let profile = guard
                .store
                .import_lp5(path)
                .map_err(|e| format!("import .lp5 failed: {e}"))?;
            let id = profile.id.clone();
            guard.profiles = guard.store.list();
            if let Some(ref tx) = guard.hw_tx {
                let _ = tx.send(HwCommand::Redraw);
            }
            id
        };
        self.publish_snapshot();
        Ok(id)
    }

    /// Reload all console profiles from disk and immediately redraw connected hardware.
    pub fn reload_profiles(&self) -> Result<(), String> {
        {
            let mut guard = self
                .inner
                .lock()
                .map_err(|_| "console lock poisoned".to_string())?;
            let prev_id = guard
                .active_profile_idx
                .and_then(|i| guard.profiles.get(i))
                .map(|p| p.id.clone());
            guard.profiles = guard.store.list();
            let next_idx = prev_id
                .as_deref()
                .and_then(|id| guard.profiles.iter().position(|p| p.id == id))
                .or_else(|| guard.profiles.iter().position(|p| p.id == "studio"))
                .or_else(|| (!guard.profiles.is_empty()).then_some(0));
            guard.active_profile_idx = next_idx;
            if let Some(idx) = next_idx {
                let ws_count = guard.profiles[idx].workspaces.len().max(1);
                if guard.workspace >= ws_count {
                    guard.workspace = guard.profiles[idx].home_workspace.min(ws_count - 1);
                }
            } else {
                guard.workspace = 0;
            }
            if let Some(ref tx) = guard.hw_tx {
                let _ = tx.send(HwCommand::Redraw);
            }
        }
        self.publish_snapshot();
        Ok(())
    }

    /// Send an operation to a configured localhost TCP bridge (`blender`, `unrealeditor`, `prismfield`).
    pub fn invoke_bridge(&self, app: &str, op: &str, args_json: &str) -> Result<(), String> {
        let args: serde_json::Value = if args_json.trim().is_empty() {
            serde_json::json!({})
        } else {
            serde_json::from_str(args_json).map_err(|e| format!("invalid bridge args JSON: {e}"))?
        };
        let norm = normalize_app(app);
        {
            let mut guard = self
                .inner
                .lock()
                .map_err(|_| "console lock poisoned".to_string())?;
            let client = guard
                .bridges
                .get_mut(&norm)
                .ok_or_else(|| format!("no bridge configured for '{norm}'"))?;
            if !client.is_connected() {
                client
                    .connect()
                    .map_err(|e| format!("bridge '{norm}' unavailable: {e}"))?;
            }
            client
                .send_op(op, &args)
                .map_err(|e| format!("bridge '{norm}' send failed: {e}"))?;
            guard.last_action = format!("{norm}: {op}");
        }
        self.publish_snapshot();
        Ok(())
    }

    /// Poll ambient bridges (such as Prismfield `:47712`) and emit a unified haptic fan-out
    /// pulse when `needs_you` increases past the cooldown window.
    #[must_use]
    pub fn poll_ambient_alerts(&self, now: Instant) -> Option<HapticFanout> {
        let (fanout, changed) = {
            let Ok(mut guard) = self.inner.lock() else {
                return None;
            };
            let mut any_changed = false;
            let ambient_apps: Vec<String> = guard
                .config
                .bridges
                .iter()
                .filter(|(_, ep)| ep.ambient)
                .map(|(app, _)| app.clone())
                .collect();
            // What the active workspace's `live`/`lit` bindings read, before and
            // after this poll: a change means a tile now shows a different state
            // than the one it was drawn with. Only bound values count, so a
            // bridge chattering on keys no tile binds to never redraws.
            let workspace = guard
                .active_profile_idx
                .and_then(|i| guard.profiles.get(i))
                .and_then(|p| p.workspaces.get(guard.workspace))
                .cloned()
                .unwrap_or_default();
            let bindings = Self::bound_bindings(&workspace);
            let read_bound = |g: &ConsoleInner| -> Vec<Option<String>> {
                bindings
                    .iter()
                    .map(|binding| Self::live_state_in(g, Some(binding)))
                    .collect()
            };
            let bound_before = read_bound(&guard);
            for app in ambient_apps {
                if let Some(client) = guard.bridges.get_mut(&app) {
                    let was_connected = client.is_connected();
                    if !was_connected {
                        let _ = client.connect();
                    }
                    if client.is_connected() != was_connected {
                        any_changed = true;
                    }
                    if client.poll_state() {
                        any_changed = true;
                    }
                }
            }
            if read_bound(&guard) != bound_before {
                if let Some(tx) = &guard.hw_tx {
                    let _ = tx.send(HwCommand::Redraw);
                }
                any_changed = true;
            }
            let count = guard
                .bridges
                .get("prismfield")
                .and_then(|pf| pf.get_u64("needs_you"))
                .unwrap_or(0);
            let is_snapshot = guard.first_prismfield_poll;
            guard.first_prismfield_poll = false;
            if count != guard.prismfield_needs_you {
                guard.prismfield_needs_you = count;
                any_changed = true;
            }
            let should_buzz = guard.alert_buzzer.observe(count, is_snapshot, now);
            let fanout = if should_buzz && guard.config.haptics {
                Some(HapticFanout {
                    console_waveform: VibratePattern::Short as u8,
                    pulse_mouse: guard.config.haptic_fanout_to_mouse,
                })
            } else {
                None
            };
            (fanout, any_changed)
        };
        if changed {
            self.publish_snapshot();
        }
        fanout
    }

    /// Resolve a control's `live`/`lit` binding (`"<app>:<state-key>"`, or a bare
    /// state key for the profile's own app) against the latest bridge snapshots.
    ///
    /// Bindings name one key of a bridge's reported state, so a tile can show
    /// `playing` or `lighting_25d` as it changes. A binding whose bridge is not
    /// connected, or that names a key the bridge never reported, reads as `None`:
    /// the tile then keeps whatever it showed rather than claiming a state.
    #[must_use]
    pub fn live_state(&self, binding: Option<&str>) -> Option<String> {
        let guard = self.inner.lock().ok()?;
        Self::live_state_in(&guard, binding)
    }

    /// [`Self::live_state`] against the state already held in `guard`.
    fn live_state_in(guard: &ConsoleInner, binding: Option<&str>) -> Option<String> {
        let binding = binding?.trim();
        if binding.is_empty() {
            return None;
        }
        let (app, key) = binding
            .split_once(':')
            .map_or(("", binding), |(app, key)| (app, key));
        let key = key.trim();
        if key.is_empty() {
            return None;
        }
        let app = if app.trim().is_empty() {
            guard
                .active_profile_idx
                .and_then(|i| guard.profiles.get(i))
                .and_then(|p| p.apps.first().cloned())
                .unwrap_or_default()
        } else {
            normalize_app(app)
        };
        guard
            .bridges
            .get(&app)
            .filter(|client| client.is_connected())
            .and_then(|client| client.status().state.get(key).cloned())
    }

    /// Every `live` and `lit` binding of `ws`: the bridge values its tiles are drawn from.
    fn bound_bindings(ws: &WorkspaceDef) -> Vec<String> {
        let mut bindings = Vec::new();
        let mut take = |live: &Option<String>, lit: &Option<String>| {
            for binding in [live, lit].into_iter().flatten() {
                bindings.push(binding.clone());
            }
        };
        for cell in &ws.cells {
            take(&cell.live, &cell.lit);
        }
        for knob in &ws.knobs {
            take(&knob.live, &knob.lit);
        }
        take(&ws.wheel.live, &ws.wheel.lit);
        if let Some(strip) = &ws.strip {
            take(&strip.live, &strip.lit);
        }
        bindings
    }

    /// Translate a cross-device [`ConsoleStep`] into a native OpenLogi [`Action`] when applicable.
    #[must_use]
    pub fn step_to_openlogi_action(step: &ConsoleStep) -> Option<Action> {
        match step {
            ConsoleStep::Key {
                ctrl,
                alt,
                shift,
                meta,
                label,
                ..
            } => parse_console_key_combo(*ctrl, *alt, *shift, *meta, label)
                .map(Action::CustomShortcut),
            ConsoleStep::Text { text } => Some(Action::TypeText(text.clone())),
            ConsoleStep::Scroll { notches } if *notches < 0 => Some(Action::ScrollUp),
            ConsoleStep::Scroll { notches } if *notches > 0 => Some(Action::ScrollDown),
            ConsoleStep::Workspace { target } => Some(Action::ConsoleWorkspace(target.clone())),
            ConsoleStep::Profile { name } => Some(Action::ConsoleProfile(name.clone())),
            ConsoleStep::Bridge { app, op, args, .. } => Some(Action::BridgeCommand {
                app: app.clone(),
                op: op.clone(),
                args_json: args.to_string(),
            }),
            ConsoleStep::OpenLogi { action, param } => match action.as_str() {
                "cycle_dpi" => Some(Action::CycleDpiPresets),
                "set_dpi_preset" => param
                    .as_deref()
                    .and_then(|s| s.parse::<u8>().ok())
                    .map(Action::SetDpiPreset),
                "toggle_smartshift" => Some(Action::ToggleSmartShift),
                "show_actions_ring" => Some(Action::ShowActionsRing),
                "easy_switch_1" => Some(Action::EasySwitchChannel1),
                "easy_switch_2" => Some(Action::EasySwitchChannel2),
                "easy_switch_3" => Some(Action::EasySwitchChannel3),
                "play_pause" => Some(Action::PlayPause),
                "mute" => Some(Action::MuteVolume),
                "volume_up" => Some(Action::VolumeUp),
                "volume_down" => Some(Action::VolumeDown),
                _ => None,
            },
            _ => None,
        }
    }

    /// Record a simulated or physical console input event (used for press-to-select in GPUI).
    pub fn record_input(&self, input: ConsoleInputEvent) {
        {
            let Ok(mut guard) = self.inner.lock() else {
                return;
            };
            guard.input_seq = guard.input_seq.saturating_add(1);
            guard.last_input = Some(input);
        }
        self.publish_snapshot();
    }

    /// Spawn the background USB CDC serial discovery + event loop for attached Loupedeck/Razer
    /// consoles. Runs quietly with backoff when no hardware is plugged in, and updates
    /// [`ObservedConsole`] + dispatches mapped [`Action`]s as soon as a device connects.
    pub fn spawn_hardware_loop(&self, dispatcher: crate::runtime::ActionDispatcher) {
        let (hw_tx, hw_rx) = mpsc::channel::<HwCommand>();
        if let Ok(mut guard) = self.inner.lock() {
            guard.hw_tx = Some(hw_tx);
        }
        let controller = self.clone();
        std::thread::Builder::new()
            .name("openlogi-console-hw".into())
            .spawn(move || {
                use openlogi_console::commands::Command;
                use openlogi_console::device::{Device, DeviceError, Recv};
                use openlogi_console::serial::{SerialConnection, find_devices};

                loop {
                    let enabled = controller
                        .inner
                        .lock()
                        .map(|g| g.config.enabled)
                        .unwrap_or(false);
                    if !enabled {
                        std::thread::sleep(Duration::from_secs(2));
                        continue;
                    }
                    let Some(found) = find_devices().into_iter().next() else {
                        controller.set_hardware_connected(None, ConsoleModel::LoupedeckCt);
                        std::thread::sleep(Duration::from_secs(2));
                        continue;
                    };
                    let conn = SerialConnection::open(&found.port_name)
                        .or_else(|_| SerialConnection::open_direct(&found.port_name));
                    let Ok(conn) = conn else {
                        std::thread::sleep(Duration::from_secs(2));
                        continue;
                    };
                    let mut dev = Device::new(conn);
                    let _ = dev.send(Command::GetVersion);
                    let serial = found
                        .serial_number
                        .unwrap_or_else(|| found.port_name.clone());
                    info!(model = found.model.display_name(), %serial, "console connected");
                    controller.set_hardware_connected(Some(serial), found.model);
                    controller.draw_active_workspace(&mut dev);

                    loop {
                        while let Ok(cmd) = hw_rx.try_recv() {
                            let res = match cmd {
                                HwCommand::SetBrightness(pct) => {
                                    let level = map_ct_brightness(pct);
                                    dev.send(Command::SetBrightness(level))
                                }
                                HwCommand::SetVibration(pat) => {
                                    dev.send(Command::SetVibration(pat))
                                }
                                HwCommand::Redraw => {
                                    controller.draw_active_workspace(&mut dev);
                                    Ok(0)
                                }
                            };
                            if let Err(e) = res {
                                warn!(error = %e, "console outbound command failed");
                            }
                        }
                        match dev.recv() {
                            Ok(Recv::Event(ev)) => {
                                controller.handle_device_event(&ev, &dispatcher);
                            }
                            Ok(Recv::Ack { .. }) => {}
                            Err(DeviceError::Io(ref e))
                                if e.kind() == std::io::ErrorKind::WouldBlock =>
                            {
                                std::thread::sleep(Duration::from_millis(15));
                            }
                            Err(
                                DeviceError::EventParse(_)
                                | DeviceError::Decode(_)
                                | DeviceError::UnknownTransaction(_),
                            ) => {
                                // Ignore non-fatal status/keepalive frames (e.g. 0x73).
                            }
                            Err(e) => {
                                warn!(error = %e, "console serial link dropped; reconnecting");
                                break;
                            }
                        }
                    }
                    controller.set_hardware_connected(None, ConsoleModel::LoupedeckCt);
                    std::thread::sleep(Duration::from_secs(1));
                }
            })
            .ok();
    }

    fn draw_active_workspace<C: openlogi_console::transport::Connection>(
        &self,
        dev: &mut openlogi_console::device::Device<C>,
    ) {
        use openlogi_console::commands::Command;

        let snapshot = {
            let Ok(guard) = self.inner.lock() else {
                return;
            };
            let Some(idx) = guard.active_profile_idx else {
                return;
            };
            let Some(profile) = guard.profiles.get(idx).cloned() else {
                return;
            };
            let ws = profile
                .workspaces
                .get(guard.workspace)
                .cloned()
                .unwrap_or_default();
            // What each of the workspace's `live`/`lit` bindings reads right now,
            // so every control is drawn from one snapshot of the bridges.
            let states: BTreeMap<String, Option<String>> = Self::bound_bindings(&ws)
                .into_iter()
                .map(|binding| {
                    let value = Self::live_state_in(&guard, Some(&binding));
                    (binding, value)
                })
                .collect();
            (
                guard.store.clone(),
                profile,
                ws,
                states,
                guard.workspace,
                guard.brightness,
            )
        };
        let (store, profile, ws, states, ws_idx, brightness) = snapshot;

        Self::draw_main_display(dev, &store, &profile.id, &ws, &states);
        Self::draw_wheel(dev, &store, &profile.id, &ws, &states);

        // Page button LEDs 0x07..=0x0E
        let mut leds = Vec::with_capacity(8);
        for i in 0..8u8 {
            let (r, g, b) = if usize::from(i) == ws_idx {
                (255, 255, 255)
            } else if usize::from(i) < profile.workspaces.len() {
                (0, 40, 140)
            } else {
                (0, 0, 0)
            };
            leds.push((0x07 + i, r, g, b));
        }
        let _ = dev.send(Command::SetColour { buttons: leds });
        let _ = dev.send(Command::SetBrightness(map_ct_brightness(brightness)));
    }

    /// The CT main display: the 12 grid tiles and the 6 knob tiles.
    fn draw_main_display<C: openlogi_console::transport::Connection>(
        dev: &mut openlogi_console::device::Device<C>,
        store: &ConsoleStore,
        profile_id: &str,
        ws: &WorkspaceDef,
        states: &BTreeMap<String, Option<String>>,
    ) {
        use openlogi_console::commands::Command;
        use openlogi_console::display::DisplayQuad;
        use openlogi_console::events::MAIN_GRID_TOP_Y;

        // 12 central 80×80 LCD grid tiles (LE RGB565), drawn from
        // `MAIN_GRID_TOP_Y` down so the touch-strip band stays above them.
        for cell in 0..12usize {
            let x = u16::try_from(65 + (cell % 4) * 90).unwrap_or(65);
            let y = MAIN_GRID_TOP_Y + u16::try_from((cell / 4) * 90).unwrap_or(0);
            let pixels = face_pixels(
                store,
                profile_id,
                ws.cells.get(cell).map(|c| c as &dyn BoundFace),
                [80, 80],
                PixelEndian::Le,
                [18, 22, 32],
                states,
            );
            let _ = dev.send(Command::DrawFramebuffer {
                display: DisplayQuad::Main,
                x,
                y,
                width: 80,
                height: 80,
                pixels,
            });
        }

        // 6 side-strip knob tiles (60×90 LE RGB565)
        for k in 0..6usize {
            let x = if k < 3 { 0u16 } else { 420u16 };
            let y = u16::try_from((k % 3) * 90).unwrap_or(0);
            let pixels = face_pixels(
                store,
                profile_id,
                ws.knobs.get(k).map(|d| d as &dyn BoundFace),
                [60, 90],
                PixelEndian::Le,
                [12, 15, 22],
                states,
            );
            let _ = dev.send(Command::DrawFramebuffer {
                display: DisplayQuad::Main,
                x,
                y,
                width: 60,
                height: 90,
                pixels,
            });
        }
        let _ = dev.send(Command::RefreshDisplay {
            display: DisplayQuad::Main,
        });
    }

    /// The CT's circular touch wheel (240×240 BE RGB565).
    fn draw_wheel<C: openlogi_console::transport::Connection>(
        dev: &mut openlogi_console::device::Device<C>,
        store: &ConsoleStore,
        profile_id: &str,
        ws: &WorkspaceDef,
        states: &BTreeMap<String, Option<String>>,
    ) {
        use openlogi_console::commands::Command;
        use openlogi_console::display::DisplayQuad;

        let pixels = face_pixels(
            store,
            profile_id,
            Some(&ws.wheel as &dyn BoundFace),
            [240, 240],
            PixelEndian::Be,
            [16, 20, 30],
            states,
        );
        let _ = dev.send(Command::DrawFramebuffer {
            display: DisplayQuad::Wheel,
            x: 0,
            y: 0,
            width: 240,
            height: 240,
            pixels,
        });
        let _ = dev.send(Command::RefreshDisplay {
            display: DisplayQuad::Wheel,
        });
    }

    fn set_hardware_connected(&self, serial: Option<String>, model: ConsoleModel) {
        let changed = {
            let Ok(mut guard) = self.inner.lock() else {
                return;
            };
            if guard.connected_serial == serial && guard.connected_model == model {
                false
            } else {
                guard.connected_serial = serial;
                guard.connected_model = model;
                // A new link has no press still held from the old one.
                guard.press_started.clear();
                guard.held_buttons.clear();
                true
            }
        };
        if changed {
            self.publish_snapshot();
        }
    }

    /// Run `read` under the state lock; `None` when the lock is poisoned.
    fn with_state<T>(&self, read: impl FnOnce(&mut ConsoleInner) -> T) -> Option<T> {
        let mut guard = self.inner.lock().ok()?;
        Some(read(&mut guard))
    }

    /// The key a control's toggle latch is kept under: the latch belongs to the
    /// control of one workspace of one profile, not to the tile index alone.
    fn toggle_key(guard: &ConsoleInner, control: &str) -> String {
        let profile = guard
            .active_profile_idx
            .and_then(|i| guard.profiles.get(i))
            .map_or("", |p| p.id.as_str());
        format!("{profile}/{}/{}", guard.workspace, control)
    }

    /// Decide what one physical button event runs.
    ///
    /// A button's binding is resolved once, where the button goes down, and
    /// its release reuses it: a press can switch workspace or profile, and the
    /// release must not run what is bound to the same button there. A binding
    /// with `long` steps waits for the release: the press edge only starts the
    /// clock, and the release runs the binding as the long press it was held,
    /// or as a short press otherwise. A binding without `long` steps runs its
    /// short-press behaviour on the press edge exactly as before, and its
    /// release runs nothing.
    ///
    /// Page buttons (0x07..=0x0E) take a profile binding keyed `"page-1"`..`"page-8"`,
    /// workspace-level before profile-level. A binding with short-press steps
    /// replaces the default workspace switch; one with nothing for a short press
    /// leaves the switch in place. The lookup does not depend on `keys_live`: a
    /// report-only press on a bound page button does nothing rather than running
    /// the switch the binding replaced.
    fn button_press(&self, control: u8, down: bool) -> ButtonPress {
        self.with_state(|g| {
            let page = (0x07..=0x0E)
                .contains(&control)
                .then(|| usize::from(control - 0x07));
            if !down {
                let Some(held) = g.held_buttons.remove(&control) else {
                    return ButtonPress::Held;
                };
                return held.released(g.long_press_after);
            }
            if (1..=6).contains(&control) {
                // Knob presses have no long-press binding.
                return ButtonPress::Short;
            }
            let name = match page {
                Some(page) => page_button_name(control)
                    .map_or_else(|| format!("page-{}", page + 1), str::to_string),
                None => format!("button/{control}"),
            };
            let binding = match page {
                Some(_) => Self::page_button_binding(g, &name).cloned(),
                None => Self::round_button_binding(g, control).cloned(),
            };
            // Nothing bound for this page button here, where it went down:
            // the default workspace switch.
            let bound =
                binding.filter(|b| page.is_none() || !(b.steps.is_empty() && b.long.is_empty()));
            let Some(binding) = bound else {
                return page.map_or(ButtonPress::Held, ButtonPress::DefaultPage);
            };
            let toggle_key = Self::toggle_key(g, &name);
            if binding.long.is_empty() {
                return ButtonPress::Press {
                    binding: Box::new(binding),
                    toggle_key,
                    held: None,
                };
            }
            g.held_buttons.insert(
                control,
                HeldButton {
                    started: Instant::now(),
                    binding: Box::new(binding),
                    toggle_key,
                    page,
                },
            );
            ButtonPress::Held
        })
        .unwrap_or(if down {
            ButtonPress::Short
        } else {
            ButtonPress::Held
        })
    }

    /// The binding a round button resolves to.
    ///
    /// Round-button bindings are keyed by name in real profiles
    /// (`[buttons.fn-left]`); legacy profiles key them by the numeric control
    /// index, so the name is tried first, then the number: workspace name,
    /// workspace number, profile name, profile number.
    fn round_button_binding(guard: &ConsoleInner, control: u8) -> Option<&ControlDef> {
        let numeric = control.to_string();
        let key_id = button_name(control).unwrap_or(&numeric);
        let profile = guard
            .active_profile_idx
            .and_then(|i| guard.profiles.get(i))?;
        let ws = profile.workspaces.get(guard.workspace);
        ws.and_then(|w| w.buttons.get(key_id).or_else(|| w.buttons.get(&numeric)))
            .or_else(|| {
                profile
                    .buttons
                    .get(key_id)
                    .or_else(|| profile.buttons.get(&numeric))
            })
    }

    /// Run what a press of the control bound to `binding` does.
    ///
    /// A press held at least `long_press_after` (`held`) runs the binding's
    /// `long` steps when it has any. Every other press is a short press: for a
    /// `toggle` binding with `off_steps` it alternates between `steps` and
    /// `off_steps`, remembered under `toggle_key`; otherwise it runs `steps`.
    /// Nothing runs, and no toggle latch moves, while presses are report-only.
    fn run_press(
        &self,
        binding: PressBinding<'_>,
        toggle_key: &str,
        held: Option<Duration>,
        dispatcher: &crate::runtime::ActionDispatcher,
    ) {
        let steps: Option<Vec<ConsoleStep>> = {
            let Ok(mut g) = self.inner.lock() else {
                return;
            };
            if !g.keys_live {
                None
            } else if held.is_some_and(|h| h >= g.long_press_after) && !binding.long.is_empty() {
                Some(binding.long.to_vec())
            } else if binding.toggle && !binding.off_steps.is_empty() {
                if g.toggled_on.remove(toggle_key) {
                    Some(binding.off_steps.to_vec())
                } else {
                    g.toggled_on.insert(toggle_key.to_string());
                    Some(binding.steps.to_vec())
                }
            } else {
                Some(binding.steps.to_vec())
            }
        };
        if let Some(steps) = steps {
            self.execute_steps(&steps, dispatcher);
        }
    }

    /// The active profile's binding for a page button (`"page-1"`..`"page-8"`),
    /// workspace-level before profile-level.
    fn page_button_binding<'a>(guard: &'a ConsoleInner, page_name: &str) -> Option<&'a ControlDef> {
        let profile = guard
            .active_profile_idx
            .and_then(|i| guard.profiles.get(i))?;
        let ws = profile.workspaces.get(guard.workspace);
        ws.and_then(|w| w.buttons.get(page_name))
            .or_else(|| profile.buttons.get(page_name))
    }

    fn execute_steps(&self, steps: &[ConsoleStep], dispatcher: &crate::runtime::ActionDispatcher) {
        for step in steps {
            match step {
                ConsoleStep::Delay { ms } => {
                    std::thread::sleep(Duration::from_millis(u64::from((*ms).min(5_000))));
                }
                ConsoleStep::Workspace { target } => {
                    let _ = self.switch_workspace_target(target);
                }
                ConsoleStep::Profile { name } => {
                    let _ = self.pin_profile(Some(name.clone()));
                }
                ConsoleStep::Launch { target } => {
                    if !target.trim().is_empty() {
                        #[cfg(target_os = "macos")]
                        let _ = std::process::Command::new("open").arg(target).spawn();
                        #[cfg(target_os = "windows")]
                        let _ = std::process::Command::new("cmd")
                            .args(["/C", "start", "", target])
                            .spawn();
                        #[cfg(all(not(target_os = "macos"), not(target_os = "windows")))]
                        let _ = std::process::Command::new("xdg-open").arg(target).spawn();
                    }
                }
                ConsoleStep::Bridge {
                    app,
                    op,
                    args,
                    fallback,
                } => {
                    if self.invoke_bridge(app, op, &args.to_string()).is_err()
                        && !fallback.is_empty()
                    {
                        self.execute_steps(fallback, dispatcher);
                    }
                }
                other => {
                    if let Some(action) = Self::step_to_openlogi_action(other) {
                        dispatcher.dispatch(&action, None);
                    }
                }
            }
        }
    }

    fn handle_device_event(
        &self,
        event: &openlogi_console::events::DeviceEvent,
        dispatcher: &crate::runtime::ActionDispatcher,
    ) {
        use openlogi_console::events::{DeviceEvent, TouchPhase};

        match *event {
            DeviceEvent::Press { control, down } => {
                // A button with `long` steps acts when it is released (see
                // `button_press`); every other button acts on its press edge, as
                // it always has.
                let press = self.button_press(control, down);
                if (0x07..=0x0E).contains(&control) {
                    if down {
                        self.record_input(ConsoleInputEvent {
                            kind: "page".into(),
                            index: usize::from(control - 0x07),
                            how: "press".into(),
                        });
                    }
                    match press {
                        // Nothing bound for this page button: the default workspace switch.
                        ButtonPress::DefaultPage(page) => {
                            let _ = self.set_workspace(page);
                        }
                        ButtonPress::Press {
                            binding,
                            toggle_key,
                            held,
                        } => {
                            self.run_press(
                                PressBinding::from(binding.as_ref()),
                                &toggle_key,
                                held,
                                dispatcher,
                            );
                        }
                        ButtonPress::Short | ButtonPress::Held => {}
                    }
                } else if (1..=6).contains(&control) {
                    let idx = usize::from(control - 1);
                    if down {
                        self.record_input(ConsoleInputEvent {
                            kind: "knob".into(),
                            index: idx,
                            how: "press".into(),
                        });
                    }
                    if matches!(press, ButtonPress::Short) {
                        let steps = self
                            .inner
                            .lock()
                            .ok()
                            .filter(|g| g.keys_live)
                            .and_then(|g| {
                                let p = g.active_profile_idx.and_then(|i| g.profiles.get(i))?;
                                let ws = p.workspaces.get(g.workspace)?;
                                ws.knobs.get(idx).map(|k| k.press.clone())
                            })
                            .unwrap_or_default();
                        self.execute_steps(&steps, dispatcher);
                    }
                } else {
                    if down {
                        self.record_input(ConsoleInputEvent {
                            kind: "button".into(),
                            index: usize::from(control),
                            how: "press".into(),
                        });
                    }
                    match press {
                        ButtonPress::Press {
                            binding,
                            toggle_key,
                            held,
                        } => {
                            self.run_press(
                                PressBinding::from(binding.as_ref()),
                                &toggle_key,
                                held,
                                dispatcher,
                            );
                        }
                        ButtonPress::Short | ButtonPress::Held | ButtonPress::DefaultPage(_) => {}
                    }
                }
            }
            DeviceEvent::Rotate { control, delta } => {
                let kind = if control == 0 { "wheel" } else { "knob" };
                let idx = usize::from(control.saturating_sub(1));
                let how = if delta < 0 { "left" } else { "right" };
                self.record_input(ConsoleInputEvent {
                    kind: kind.into(),
                    index: idx,
                    how: how.into(),
                });
                // One turn of a dial runs its steps once; an accelerating dial
                // (`accel`) repeats them by how far the turn went.
                let (steps, accel): (Vec<ConsoleStep>, bool) = self
                    .inner
                    .lock()
                    .ok()
                    .filter(|g| g.keys_live)
                    .and_then(|g| {
                        let p = g.active_profile_idx.and_then(|i| g.profiles.get(i))?;
                        let ws = p.workspaces.get(g.workspace)?;
                        let dial = if control == 0 {
                            &ws.wheel
                        } else {
                            ws.knobs.get(idx)?
                        };
                        let steps = if delta < 0 {
                            dial.left.clone()
                        } else {
                            dial.right.clone()
                        };
                        Some((steps, dial.accel == Some(true)))
                    })
                    .unwrap_or_default();
                let repeats = if accel { accel_repeats(delta) } else { 1 };
                for _ in 0..repeats {
                    self.execute_steps(&steps, dispatcher);
                }
            }
            DeviceEvent::Touch {
                phase: TouchPhase::End,
                wheel: true,
                ..
            } => {
                self.record_input(ConsoleInputEvent {
                    kind: "wheel".into(),
                    index: 0,
                    how: "press".into(),
                });
                let steps = self
                    .inner
                    .lock()
                    .ok()
                    .filter(|g| g.keys_live)
                    .and_then(|g| {
                        let p = g.active_profile_idx.and_then(|i| g.profiles.get(i))?;
                        let ws = p.workspaces.get(g.workspace)?;
                        Some(ws.wheel.press.clone())
                    })
                    .unwrap_or_default();
                self.execute_steps(&steps, dispatcher);
            }
            DeviceEvent::Touch {
                phase: TouchPhase::Move,
                wheel: false,
                id,
                ..
            } => {
                // A touch's first move is it going down: the moment a long press
                // on a tile is measured from.
                self.with_state(|g| {
                    g.press_started
                        .entry(PressKey::Touch(id))
                        .or_insert_with(Instant::now);
                });
            }
            DeviceEvent::Touch {
                phase: TouchPhase::End,
                wheel: false,
                x,
                y,
                id,
            } => {
                let col = usize::from(x / 90).min(3);
                let row = usize::from(y / 90).min(2);
                let cell = row * 4 + col;
                self.record_input(ConsoleInputEvent {
                    kind: "cell".into(),
                    index: cell,
                    how: "press".into(),
                });
                let pressed = self
                    .with_state(|g| {
                        // The release of touch `id`, wherever it lifts: a
                        // touch that went down in the strip band and lifts
                        // here takes that start with it.
                        g.press_started.remove(&PressKey::Strip(id));
                        let held = take_held(g, PressKey::Touch(id));
                        let tile = g
                            .active_profile_idx
                            .and_then(|i| g.profiles.get(i))
                            .and_then(|p| p.workspaces.get(g.workspace))
                            .and_then(|ws| ws.cells.get(cell))
                            .cloned();
                        tile.map(|tile| (tile, held, Self::toggle_key(g, &format!("cell/{cell}"))))
                    })
                    .flatten();
                if let Some((tile, held, toggle_key)) = pressed {
                    self.run_press(PressBinding::from(&tile), &toggle_key, held, dispatcher);
                }
            }
            DeviceEvent::TouchStrip {
                phase: TouchPhase::Move,
                id,
                ..
            } => {
                self.with_state(|g| {
                    g.press_started
                        .entry(PressKey::Strip(id))
                        .or_insert_with(Instant::now);
                });
            }
            DeviceEvent::TouchStrip {
                phase: TouchPhase::End,
                x,
                id,
            } => {
                self.record_input(ConsoleInputEvent {
                    kind: "strip".into(),
                    index: usize::from(x / 90).min(3),
                    how: "press".into(),
                });
                let pressed = self
                    .with_state(|g| {
                        // And a touch that went down on a tile and lifts here
                        // takes its tile start with it.
                        g.press_started.remove(&PressKey::Touch(id));
                        let held = take_held(g, PressKey::Strip(id));
                        let strip = g
                            .active_profile_idx
                            .and_then(|i| g.profiles.get(i))
                            .and_then(|p| p.workspaces.get(g.workspace))
                            .and_then(|ws| ws.strip.clone());
                        strip.map(|strip| (strip, held, Self::toggle_key(g, "strip")))
                    })
                    .flatten();
                if let Some((strip, held, toggle_key)) = pressed {
                    self.run_press(PressBinding::from(&strip), &toggle_key, held, dispatcher);
                }
            }
            _ => {}
        }
    }

    /// Publish the current console state into [`ObservableState`].
    pub fn publish_snapshot(&self) {
        let snapshot = {
            let Ok(guard) = self.inner.lock() else {
                return;
            };
            let desc = descriptor_for(guard.connected_model);
            let caps = desc.capabilities();
            let active_profile = guard.active_profile_idx.and_then(|i| guard.profiles.get(i));
            let workspace_name = active_profile
                .and_then(|p| p.workspaces.get(guard.workspace))
                .map(|w| w.name.clone())
                .unwrap_or_default();
            let bridges = guard
                .bridges
                .values()
                .map(|b| {
                    let st = b.status();
                    ConsoleBridgeSnapshot {
                        app: st.app,
                        port: st.port,
                        connected: st.connected,
                        state: st.state,
                    }
                })
                .collect();
            ObservedConsole {
                serial: guard
                    .connected_serial
                    .clone()
                    .unwrap_or_else(|| "loupedeck-ct-local".into()),
                model: desc.name.to_string(),
                display_name: desc.name.to_string(),
                connected: guard.connected_serial.is_some(),
                capabilities: ConsoleCapabilities {
                    grid_cols: caps.grid_cols,
                    grid_rows: caps.grid_rows,
                    side_strips: caps.side_strips,
                    encoders: caps.encoders,
                    has_wheel: caps.has_wheel,
                    has_touch_strip: caps.has_touch_strip,
                    rgb_buttons: caps.rgb_buttons,
                    haptics: caps.haptics,
                },
                profile_id: active_profile.map(|p| p.id.clone()),
                profile_name: active_profile.map(|p| p.name.clone()).unwrap_or_default(),
                pinned: guard.pinned_profile_id.is_some(),
                workspace: guard.workspace,
                workspace_name,
                keys_live: guard.keys_live,
                brightness: guard.brightness,
                last_input: guard.last_input.clone(),
                input_seq: guard.input_seq,
                last_action: guard.last_action.clone(),
                bridges,
                prismfield_needs_you: guard.prismfield_needs_you,
            }
        };
        self.observable.set_consoles(vec![snapshot]);
    }
}

fn map_ct_brightness(percent: u8) -> u8 {
    let clamped = u16::from(percent.min(100));
    u8::try_from(((clamped + 5) / 10).clamp(1, 10)).unwrap_or(8)
}

fn parse_console_key_combo(
    ctrl: bool,
    alt: bool,
    shift: bool,
    meta: bool,
    label: &str,
) -> Option<openlogi_core::binding::KeyCombo> {
    let key = label.trim();
    if key.is_empty() {
        return None;
    }
    let mut parts: Vec<String> = Vec::new();
    if meta {
        parts.push("Cmd".to_string());
    }
    if ctrl {
        parts.push("Ctrl".to_string());
    }
    if alt {
        parts.push("Alt".to_string());
    }
    if shift {
        parts.push("Shift".to_string());
    }
    let lower = key.to_ascii_lowercase();
    let mapped_key = match lower.as_str() {
        "esc" | "escape" => "Escape",
        "ret" | "return" | "enter" => "Enter",
        "bs" | "backspace" => "Backspace",
        "del" | "delete" => "Delete",
        "pgup" | "pageup" => "PageUp",
        "pgdn" | "pagedown" => "PageDown",
        "minus" => "-",
        "equal" | "equals" => "=",
        "lbracket" => "[",
        "rbracket" => "]",
        "backslash" => "\\",
        "semicolon" => ";",
        "quote" | "apostrophe" => "'",
        "grave" | "backtick" => "`",
        "comma" => ",",
        "period" | "dot" => ".",
        "slash" => "/",
        _ => key,
    };
    parts.push(mapped_key.to_string());
    parts.join("+").parse().ok()
}

fn resolve_profiles_dir(config: &ConsoleConfig) -> PathBuf {
    if let Some(ref custom) = config.profiles_dir {
        return PathBuf::from(custom);
    }
    let home = std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map_or_else(|| PathBuf::from("."), PathBuf::from);
    home.join(".config")
        .join("openlogi")
        .join("console")
        .join("profiles")
}

fn legacy_ct_studio_profiles_dir() -> Option<PathBuf> {
    let home = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE"))?;
    #[cfg(target_os = "macos")]
    let path = PathBuf::from(home)
        .join("Library")
        .join("Application Support")
        .join("com.palmhealthtech.ctstudio")
        .join("profiles");
    #[cfg(target_os = "windows")]
    let path = std::env::var_os("APPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(home))
        .join("com.palmhealthtech.ctstudio")
        .join("profiles");
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    let path = PathBuf::from(home)
        .join(".local")
        .join("share")
        .join("com.palmhealthtech.ctstudio")
        .join("profiles");
    path.is_dir().then_some(path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use openlogi_console::profile::ControlDef;

    /// A dispatcher whose button worker runs but whose actions go nowhere.
    fn test_action_runtime() -> crate::runtime::ActionRuntime {
        let (_signal, device_io) = openlogi_hid::device_io_channel();
        let (requests, _received) = tokio::sync::mpsc::unbounded_channel();
        crate::runtime::ActionRuntime::new(
            Arc::default(),
            Arc::default(),
            crate::hardware::DeviceAccess {
                channel: openlogi_hid::CaptureChannelSlot::default(),
                registry: openlogi_hid::ChannelRegistry::default(),
                receiver_access: crate::receiver_access::ReceiverAccess::default(),
                device_io,
                transport_turns: crate::hardware::TransportTurns::default(),
            },
            requests,
        )
        .expect("the button worker must start")
    }

    /// A two-workspace profile whose round buttons live at profile or workspace level.
    fn round_button_profile(
        profile_buttons: BTreeMap<String, ControlDef>,
        workspace_buttons: BTreeMap<String, ControlDef>,
    ) -> ConsoleProfile {
        ConsoleProfile {
            id: "round-fn".into(),
            name: "Round Fn".into(),
            home_workspace: 0,
            workspaces: vec![
                openlogi_console::profile::WorkspaceDef {
                    name: "One".into(),
                    buttons: workspace_buttons,
                    ..Default::default()
                },
                openlogi_console::profile::WorkspaceDef {
                    name: "Two".into(),
                    ..Default::default()
                },
            ],
            buttons: profile_buttons,
            ..Default::default()
        }
    }

    fn control_with_steps(steps: Vec<ConsoleStep>) -> ControlDef {
        ControlDef {
            steps,
            ..Default::default()
        }
    }

    fn controller_with_profile(
        profile: &ConsoleProfile,
    ) -> (ConsoleController, Arc<ObservableState>, tempfile::TempDir) {
        let tmp = tempfile::tempdir().unwrap();
        ConsoleStore::new(tmp.path()).save(profile).unwrap();
        let obs = Arc::new(ObservableState::new("0.9.0-test".into()));
        let cfg = ConsoleConfig {
            profiles_dir: Some(tmp.path().to_string_lossy().to_string()),
            ..Default::default()
        };
        let ctrl = ConsoleController::new(cfg, Arc::clone(&obs));
        ctrl.pin_profile(Some(profile.id.clone())).unwrap();
        (ctrl, obs, tmp)
    }

    /// [`controller_with_profile`] with the `prismforge` bridge pointed at a stub.
    fn controller_with_bridges(
        profile: &ConsoleProfile,
        stub: &PrismforgeBridgeStub,
    ) -> (ConsoleController, Arc<ObservableState>, tempfile::TempDir) {
        let tmp = tempfile::tempdir().unwrap();
        ConsoleStore::new(tmp.path()).save(profile).unwrap();
        let obs = Arc::new(ObservableState::new("0.9.0-test".into()));
        let mut bridges = BTreeMap::new();
        bridges.insert(
            "prismforge".to_string(),
            openlogi_core::config::ConsoleBridgeEndpoint {
                port: stub.port,
                ambient: true,
            },
        );
        let cfg = ConsoleConfig {
            profiles_dir: Some(tmp.path().to_string_lossy().to_string()),
            bridges,
            ..Default::default()
        };
        let ctrl = ConsoleController::new(cfg, Arc::clone(&obs));
        ctrl.pin_profile(Some(profile.id.clone())).unwrap();
        (ctrl, obs, tmp)
    }

    #[test]
    fn cross_device_steps_map_to_native_openlogi_actions() {
        assert_eq!(
            ConsoleController::step_to_openlogi_action(&ConsoleStep::OpenLogi {
                action: "easy_switch_2".into(),
                param: None,
            }),
            Some(Action::EasySwitchChannel2)
        );
        assert_eq!(
            ConsoleController::step_to_openlogi_action(&ConsoleStep::OpenLogi {
                action: "show_actions_ring".into(),
                param: None,
            }),
            Some(Action::ShowActionsRing)
        );
        assert_eq!(
            ConsoleController::step_to_openlogi_action(&ConsoleStep::OpenLogi {
                action: "set_dpi_preset".into(),
                param: Some("1".into()),
            }),
            Some(Action::SetDpiPreset(1))
        );
        assert_eq!(
            ConsoleController::step_to_openlogi_action(&ConsoleStep::Bridge {
                app: "prismfield".into(),
                op: "focus_prismfield".into(),
                args: serde_json::json!({}),
                fallback: vec![],
            }),
            Some(Action::BridgeCommand {
                app: "prismfield".into(),
                op: "focus_prismfield".into(),
                args_json: "{}".into(),
            })
        );
    }

    #[test]
    fn controller_publishes_console_state_and_switches_profiles() {
        let tmp = tempfile::tempdir().unwrap();
        let store = ConsoleStore::new(tmp.path());
        store
            .save(&ConsoleProfile {
                id: "blender".into(),
                name: "Blender CT".into(),
                apps: vec!["blender".into()],
                home_workspace: 0,
                workspaces: vec![
                    openlogi_console::profile::WorkspaceDef {
                        name: "Layout".into(),
                        ..Default::default()
                    },
                    openlogi_console::profile::WorkspaceDef {
                        name: "Sculpt".into(),
                        ..Default::default()
                    },
                ],
                ..Default::default()
            })
            .unwrap();

        let obs = Arc::new(ObservableState::new("0.9.0-test".into()));
        let cfg = ConsoleConfig {
            profiles_dir: Some(tmp.path().to_string_lossy().to_string()),
            ..Default::default()
        };
        let ctrl = ConsoleController::new(cfg, Arc::clone(&obs));

        // Foreground switch selects Blender profile
        ctrl.on_foreground_change(Some(&ForegroundApp {
            id: "org.blenderfoundation.blender".into(),
            display_name: "Blender".into(),
        }));
        let snap = obs.snapshot();
        assert_eq!(snap.consoles.len(), 1);
        assert_eq!(snap.consoles[0].profile_id.as_deref(), Some("blender"));
        assert_eq!(snap.consoles[0].workspace_name, "Layout");

        // Workspace switch updates snapshot
        ctrl.switch_workspace_target("Sculpt").unwrap();
        assert_eq!(obs.snapshot().consoles[0].workspace_name, "Sculpt");

        // Input recording increments sequence for GPUI press-to-select
        ctrl.record_input(ConsoleInputEvent {
            kind: "cell".into(),
            index: 3,
            how: "press".into(),
        });
        assert_eq!(obs.snapshot().consoles[0].input_seq, 1);
    }

    #[test]
    fn round_button_press_resolves_the_named_binding() {
        let mut buttons = BTreeMap::new();
        buttons.insert(
            "fn-left".into(),
            control_with_steps(vec![ConsoleStep::Workspace {
                target: "next".into(),
            }]),
        );
        let (ctrl, obs, _tmp) =
            controller_with_profile(&round_button_profile(buttons, BTreeMap::new()));
        let runtime = test_action_runtime();

        ctrl.handle_device_event(
            &openlogi_console::events::DeviceEvent::Press {
                control: 0x14,
                down: true,
            },
            &runtime.dispatcher(),
        );

        assert_eq!(ctrl.inner.lock().unwrap().workspace, 1);
        assert_eq!(obs.snapshot().consoles[0].workspace_name, "Two");
    }

    #[test]
    fn round_button_press_falls_back_to_the_numeric_key() {
        let mut buttons = BTreeMap::new();
        buttons.insert(
            "20".into(),
            control_with_steps(vec![ConsoleStep::Workspace {
                target: "next".into(),
            }]),
        );
        let (ctrl, _obs, _tmp) =
            controller_with_profile(&round_button_profile(BTreeMap::new(), buttons));
        let runtime = test_action_runtime();

        ctrl.handle_device_event(
            &openlogi_console::events::DeviceEvent::Press {
                control: 0x14,
                down: true,
            },
            &runtime.dispatcher(),
        );

        assert_eq!(ctrl.inner.lock().unwrap().workspace, 1);
    }

    /// A prismforge-shaped profile whose bridge reports the state its tiles bind to.
    fn prismforge_profile() -> ConsoleProfile {
        ConsoleProfile {
            id: "prismforge".into(),
            name: "PrismForge".into(),
            apps: vec!["prismforge".into()],
            home_workspace: 0,
            workspaces: vec![openlogi_console::profile::WorkspaceDef {
                name: "Director".into(),
                cells: vec![
                    ControlDef {
                        label: "Play / Pause".into(),
                        live: Some("prismforge:playing".into()),
                        lit: Some("prismforge:playing".into()),
                        steps: vec![ConsoleStep::Bridge {
                            app: "prismforge".into(),
                            op: "play_pause".into(),
                            args: serde_json::json!({}),
                            fallback: vec![ConsoleStep::Key {
                                ctrl: false,
                                alt: false,
                                shift: false,
                                meta: false,
                                vk: 32,
                                label: "Space".into(),
                            }],
                        }],
                        ..Default::default()
                    },
                    ControlDef {
                        label: "2.5D Light".into(),
                        lit: Some("prismforge:lighting_25d".into()),
                        ..Default::default()
                    },
                ],
                ..Default::default()
            }],
            ..Default::default()
        }
    }

    #[test]
    fn live_bindings_read_bridge_state_for_tile_lit_and_live() {
        // A loopback stand-in for `PrismForgeBridgeServer`, on the port the
        // controller's prismforge bridge is configured to dial.
        let stub = PrismforgeBridgeStub::spawn();
        let (ctrl, _obs, _tmp) = controller_with_bridges(&prismforge_profile(), &stub);
        let runtime = test_action_runtime();

        // No bridge ever connected: bindings resolve to nothing rather than a guess.
        assert_eq!(ctrl.live_state(Some("prismforge:playing")), None);
        assert_eq!(ctrl.live_state(Some("prismforge:lighting_25d")), None);
        assert_eq!(ctrl.live_state(None), None);
        assert_eq!(ctrl.live_state(Some("   ")), None);
        assert_eq!(ctrl.live_state(Some("prismforge:")), None);

        {
            let mut guard = ctrl.inner.lock().unwrap();
            let client = guard
                .bridges
                .get_mut("prismforge")
                .expect("the prismforge bridge is configured by default");
            client
                .connect()
                .expect("the stub bridge accepts a connection");
            client
                .send_op("play_pause", &serde_json::json!({}))
                .expect("the stub bridge accepts an op");
            client.poll_state();
        }
        let client = ctrl
            .inner
            .lock()
            .unwrap()
            .bridges
            .get("prismforge")
            .expect("the prismforge bridge is configured by default")
            .status();
        assert!(client.connected);
        assert_eq!(
            client.state.get("playing").map(String::as_str),
            Some("false")
        );

        // `live`/`lit` now carry the reported state, and a bare key reads the
        // active profile's own app.
        assert_eq!(
            ctrl.live_state(Some("prismforge:playing")).as_deref(),
            Some("false")
        );
        assert_eq!(
            ctrl.live_state(Some("playing")).as_deref(),
            Some("false"),
            "a bare state key resolves against the active profile's app"
        );
        assert_eq!(
            ctrl.live_state(Some("prismforge:lighting_25d")).as_deref(),
            Some("true")
        );
        assert_eq!(
            ctrl.live_state(Some("prismforge:puppet_25d")).as_deref(),
            Some("false")
        );
        assert_eq!(ctrl.live_state(Some("prismfield:needs_you")), None);

        // The tile's bridge step reaches the same bridge, and the keystroke
        // fallback stays intact for when it cannot.
        ctrl.execute_steps(
            &prismforge_profile().workspaces[0].cells[0].steps,
            &runtime.dispatcher(),
        );
        assert_eq!(
            ctrl.inner.lock().unwrap().last_action,
            "prismforge: play_pause"
        );
    }

    /// `count` workspaces named `w0..`, so that with `next` steps a workspace
    /// index doubles as a count of the steps that ran.
    fn step_count_workspaces(count: usize) -> Vec<openlogi_console::profile::WorkspaceDef> {
        (0..count)
            .map(|i| openlogi_console::profile::WorkspaceDef {
                name: format!("w{i}"),
                ..Default::default()
            })
            .collect()
    }

    /// A profile with `count` workspaces whose first workspace holds `cells`.
    fn tile_profile(count: usize, cells: Vec<ControlDef>) -> ConsoleProfile {
        let mut workspaces = step_count_workspaces(count);
        workspaces[0].cells = cells;
        ConsoleProfile {
            id: "press-test".into(),
            name: "Press Test".into(),
            home_workspace: 0,
            workspaces,
            ..Default::default()
        }
    }

    fn set_long_press_after(ctrl: &ConsoleController, after: Duration) {
        ctrl.inner.lock().unwrap().long_press_after = after;
    }

    /// A bridge step to the `prismforge` test bridge, so that which of a
    /// control's steps ran is read straight off the controller's `last_action`
    /// without moving off the workspace the control lives on.
    fn bridge_op(op: &str) -> ConsoleStep {
        ConsoleStep::Bridge {
            app: "prismforge".into(),
            op: op.into(),
            args: serde_json::json!({}),
            fallback: vec![],
        }
    }

    /// A toggle tile whose on- and off-steps are distinct bridge ops.
    fn toggle_cell() -> ControlDef {
        ControlDef {
            toggle: true,
            steps: vec![bridge_op("on")],
            off_steps: vec![bridge_op("off")],
            ..Default::default()
        }
    }

    fn last_action(ctrl: &ConsoleController) -> String {
        ctrl.inner.lock().unwrap().last_action.clone()
    }

    #[test]
    fn toggle_tile_alternates_between_its_on_and_off_steps() {
        let stub = PrismforgeBridgeStub::spawn();
        let profile = tile_profile(4, vec![toggle_cell()]);
        let (ctrl, _obs, _tmp) = controller_with_bridges(&profile, &stub);
        let runtime = test_action_runtime();

        // On, off, on.
        for expected in ["prismforge: on", "prismforge: off", "prismforge: on"] {
            ctrl.handle_device_event(&touch_end_event(80, 40), &runtime.dispatcher());
            assert_eq!(last_action(&ctrl), expected);
        }
    }

    #[test]
    fn toggle_latch_is_per_control_and_untouched_by_report_only_presses() {
        let stub = PrismforgeBridgeStub::spawn();
        let profile = tile_profile(4, vec![toggle_cell(), toggle_cell()]);
        let (ctrl, _obs, _tmp) = controller_with_bridges(&profile, &stub);
        let runtime = test_action_runtime();
        let (tile0, tile1) = (touch_end_event(80, 40), touch_end_event(170, 40));

        // Tile 0 goes on.
        ctrl.handle_device_event(&tile0, &runtime.dispatcher());
        assert_eq!(last_action(&ctrl), "prismforge: on");

        // A report-only press runs nothing and leaves tile 1's latch off.
        ctrl.set_keys_live(false).unwrap();
        ctrl.handle_device_event(&tile1, &runtime.dispatcher());
        assert_eq!(last_action(&ctrl), "prismforge: on");

        // So tile 1's first live press is still its on-steps, and tile 0 is
        // still on: its next press is its off-steps.
        ctrl.set_keys_live(true).unwrap();
        ctrl.handle_device_event(&tile1, &runtime.dispatcher());
        assert_eq!(last_action(&ctrl), "prismforge: on");
        ctrl.handle_device_event(&tile0, &runtime.dispatcher());
        assert_eq!(last_action(&ctrl), "prismforge: off");
    }

    #[test]
    fn toggle_without_off_steps_runs_its_steps_on_every_press() {
        let stub = PrismforgeBridgeStub::spawn();
        let cell = ControlDef {
            toggle: true,
            steps: vec![bridge_op("on")],
            ..Default::default()
        };
        let profile = tile_profile(4, vec![cell]);
        let (ctrl, _obs, _tmp) = controller_with_bridges(&profile, &stub);
        let runtime = test_action_runtime();

        for _ in 0..2 {
            ctrl.handle_device_event(&touch_end_event(80, 40), &runtime.dispatcher());
            assert_eq!(last_action(&ctrl), "prismforge: on");
        }
    }

    #[test]
    fn long_only_tile_runs_its_long_steps_only_when_held() {
        let cell = ControlDef {
            long: go("next"),
            ..Default::default()
        };
        let runtime = test_action_runtime();

        // Held past the long-press threshold: the long steps run.
        let (ctrl, _obs, _tmp) = controller_with_profile(&tile_profile(4, vec![cell.clone()]));
        set_long_press_after(&ctrl, Duration::ZERO);
        ctrl.handle_device_event(&touch_move_event(80, 40), &runtime.dispatcher());
        ctrl.handle_device_event(&touch_end_event(80, 40), &runtime.dispatcher());
        assert_eq!(
            ctrl.inner.lock().unwrap().workspace,
            1,
            "a long press must run the long steps"
        );

        // A tap: a long-only tile has nothing to run.
        let (ctrl, _obs, _tmp) = controller_with_profile(&tile_profile(4, vec![cell]));
        set_long_press_after(&ctrl, Duration::from_secs(3600));
        ctrl.handle_device_event(&touch_move_event(80, 40), &runtime.dispatcher());
        ctrl.handle_device_event(&touch_end_event(80, 40), &runtime.dispatcher());
        assert_eq!(
            ctrl.inner.lock().unwrap().workspace,
            0,
            "a tap must not run the long steps"
        );
    }

    #[test]
    fn tile_with_long_steps_runs_long_when_held_and_short_on_a_tap() {
        let stub = PrismforgeBridgeStub::spawn();
        let cell = ControlDef {
            steps: vec![bridge_op("short")],
            long: vec![bridge_op("long")],
            ..Default::default()
        };
        let profile = tile_profile(4, vec![cell]);
        let (ctrl, _obs, _tmp) = controller_with_bridges(&profile, &stub);
        let runtime = test_action_runtime();

        set_long_press_after(&ctrl, Duration::ZERO);
        ctrl.handle_device_event(&touch_move_event(80, 40), &runtime.dispatcher());
        ctrl.handle_device_event(&touch_end_event(80, 40), &runtime.dispatcher());
        assert_eq!(last_action(&ctrl), "prismforge: long", "a long press");

        set_long_press_after(&ctrl, Duration::from_secs(3600));
        ctrl.handle_device_event(&touch_move_event(80, 40), &runtime.dispatcher());
        ctrl.handle_device_event(&touch_end_event(80, 40), &runtime.dispatcher());
        assert_eq!(last_action(&ctrl), "prismforge: short", "a tap");
    }

    #[test]
    fn button_with_long_steps_acts_on_release_by_how_long_it_was_held() {
        let buttons = BTreeMap::from([(
            "fn-left".into(),
            ControlDef {
                steps: go("next"),
                long: go("home"),
                ..Default::default()
            },
        )]);
        let profile = ConsoleProfile {
            id: "long-button".into(),
            name: "Long Button".into(),
            home_workspace: 0,
            workspaces: step_count_workspaces(4),
            buttons,
            ..Default::default()
        };
        let runtime = test_action_runtime();
        let press = |ctrl: &ConsoleController, down: bool| {
            ctrl.handle_device_event(
                &openlogi_console::events::DeviceEvent::Press {
                    control: 0x14,
                    down,
                },
                &runtime.dispatcher(),
            );
        };

        // Held past the threshold: only the long steps, once it is released.
        let (ctrl, _obs, _tmp) = controller_with_profile(&profile);
        set_long_press_after(&ctrl, Duration::ZERO);
        ctrl.set_workspace(2).unwrap();
        press(&ctrl, true);
        assert_eq!(
            ctrl.inner.lock().unwrap().workspace,
            2,
            "a button with long steps waits for its release"
        );
        press(&ctrl, false);
        assert_eq!(ctrl.inner.lock().unwrap().workspace, 0, "long steps");

        // Released before the threshold: the short steps.
        let (ctrl, _obs, _tmp) = controller_with_profile(&profile);
        set_long_press_after(&ctrl, Duration::from_secs(3600));
        ctrl.set_workspace(2).unwrap();
        press(&ctrl, true);
        press(&ctrl, false);
        assert_eq!(ctrl.inner.lock().unwrap().workspace, 3, "short steps");
    }

    #[test]
    fn long_only_page_button_binding_switches_pages_on_a_tap() {
        let buttons = BTreeMap::from([(
            "page-3".into(),
            ControlDef {
                long: go("home"),
                ..Default::default()
            },
        )]);
        let profile = ConsoleProfile {
            id: "page-long".into(),
            name: "Page Long".into(),
            home_workspace: 0,
            workspaces: step_count_workspaces(3),
            buttons,
            ..Default::default()
        };
        let runtime = test_action_runtime();
        let press = |ctrl: &ConsoleController, down: bool| {
            ctrl.handle_device_event(
                &openlogi_console::events::DeviceEvent::Press {
                    control: 0x09,
                    down,
                },
                &runtime.dispatcher(),
            );
        };

        // A tap is a short press: the binding has no short-press steps, so the
        // default workspace switch runs.
        let (ctrl, _obs, _tmp) = controller_with_profile(&profile);
        set_long_press_after(&ctrl, Duration::from_secs(3600));
        ctrl.set_workspace(1).unwrap();
        press(&ctrl, true);
        press(&ctrl, false);
        assert_eq!(ctrl.inner.lock().unwrap().workspace, 2, "default switch");

        // Held: the binding's long steps.
        let (ctrl, _obs, _tmp) = controller_with_profile(&profile);
        set_long_press_after(&ctrl, Duration::ZERO);
        ctrl.set_workspace(1).unwrap();
        press(&ctrl, true);
        press(&ctrl, false);
        assert_eq!(ctrl.inner.lock().unwrap().workspace, 0, "long steps");
    }

    #[test]
    fn accel_knob_repeats_its_steps_by_how_far_it_is_turned() {
        use openlogi_console::profile::DialDef;
        let mut workspaces = step_count_workspaces(16);
        workspaces[0].knobs = vec![
            DialDef {
                right: go("next"),
                accel: Some(true),
                ..Default::default()
            },
            DialDef {
                right: go("next"),
                ..Default::default()
            },
        ];
        let profile = ConsoleProfile {
            id: "accel".into(),
            name: "Accel".into(),
            home_workspace: 0,
            workspaces,
            ..Default::default()
        };
        let runtime = test_action_runtime();
        let turn = |control: u8, delta: i8| {
            let (ctrl, _obs, _tmp) = controller_with_profile(&profile);
            ctrl.handle_device_event(
                &openlogi_console::events::DeviceEvent::Rotate { control, delta },
                &runtime.dispatcher(),
            );
            ctrl.inner.lock().unwrap().workspace
        };

        // One detent is one step, accelerating or not.
        assert_eq!(turn(1, 1), 1);
        assert_eq!(turn(2, 1), 1);
        // A hard turn on the accelerating knob covers one step per further 16 of delta.
        assert_eq!(turn(1, 127), 8);
        // Without acceleration a turn is one step however far it goes.
        assert_eq!(turn(2, 127), 1);
    }

    /// A scriptable loopback stand-in for `PrismForgeBridgeServer`: it answers
    /// every client line with the CT state snapshot it holds, pushes that state
    /// again whenever the test changes it (as the real bridge's broadcast does),
    /// and — like the real server rejecting a token it does not recognise — can
    /// close the connection after `hello` without answering.
    struct PrismforgeBridgeStub {
        port: u16,
        state: Arc<Mutex<serde_json::Value>>,
    }

    impl PrismforgeBridgeStub {
        fn spawn() -> Self {
            Self::spawn_with(true)
        }

        /// Like the real server rejecting a token it does not recognise: the
        /// connection is closed after the client's `hello`, without a reply.
        fn spawn_rejecting() -> Self {
            Self::spawn_with(false)
        }

        /// Change the state the bridge reports. It is pushed to the connected
        /// client.
        fn set_state(&self, state: serde_json::Value) {
            *self.state.lock().unwrap() = state;
        }

        fn spawn_with(answer: bool) -> Self {
            let listener =
                std::net::TcpListener::bind("127.0.0.1:0").expect("bind an ephemeral port");
            let port = listener.local_addr().expect("the bound port").port();
            let state = Arc::new(Mutex::new(serde_json::json!({
                "mode": "setup",
                "playing": false,
                "lighting_25d": true,
                "puppet_25d": false,
            })));
            let pushed = Arc::new(Mutex::new(serde_json::Value::Null));
            let thread_state = Arc::clone(&state);
            let thread_pushed = Arc::clone(&pushed);
            std::thread::Builder::new()
                .name("prismforge-bridge-stub".into())
                .spawn(move || {
                    use std::io::{BufRead, BufReader, Write};

                    let Ok((stream, _)) = listener.accept() else {
                        return;
                    };
                    if stream
                        .set_read_timeout(Some(Duration::from_millis(5)))
                        .is_err()
                    {
                        return;
                    }
                    let Ok(mut writer) = stream.try_clone() else {
                        return;
                    };
                    let mut reader = BufReader::new(stream);
                    let mut line = String::new();
                    loop {
                        line.clear();
                        // Answer a client line; between lines, push whenever the
                        // state has moved on from what this client last received.
                        let answer_now = match reader.read_line(&mut line) {
                            Ok(0) => break,
                            Ok(_) => {
                                if line.trim().is_empty() {
                                    continue;
                                }
                                if !answer && line.contains("\"hello\"") {
                                    return;
                                }
                                true
                            }
                            Err(e)
                                if matches!(
                                    e.kind(),
                                    std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                                ) =>
                            {
                                *thread_state.lock().unwrap() != *thread_pushed.lock().unwrap()
                            }
                            Err(_) => break,
                        };
                        if answer_now {
                            let current = thread_state.lock().unwrap().clone();
                            let sent = writeln!(writer, "{{\"state\":{current}}}")
                                .and_then(|()| writer.flush());
                            if sent.is_err() {
                                break;
                            }
                            *thread_pushed.lock().unwrap() = current;
                        }
                    }
                })
                .expect("the stub bridge thread starts");
            Self { port, state }
        }
    }

    impl Drop for PrismforgeBridgeStub {
        fn drop(&mut self) {
            let _ = std::net::TcpStream::connect(("127.0.0.1", self.port));
        }
    }

    /// A console link that records every packet sent to it and never answers.
    #[derive(Clone, Default)]
    struct RecordingLink {
        sent: Arc<Mutex<Vec<Vec<u8>>>>,
    }

    impl openlogi_console::transport::Connection for RecordingLink {
        fn send(&mut self, data: &[u8]) -> std::io::Result<()> {
            self.sent.lock().unwrap().push(data.to_vec());
            Ok(())
        }

        fn recv(&mut self) -> std::io::Result<Vec<u8>> {
            Err(std::io::Error::new(
                std::io::ErrorKind::WouldBlock,
                "the recording link never answers",
            ))
        }
    }

    /// Draw the active workspace onto a fresh link and return the packets it
    /// received, in the order they were sent: the 12 tiles, the 6 knobs, a
    /// refresh, the wheel, a refresh, the page button LEDs, the brightness.
    fn framebuffer_packets(ctrl: &ConsoleController) -> Vec<Vec<u8>> {
        let link = RecordingLink::default();
        let mut dev = openlogi_console::device::Device::new(link.clone());
        ctrl.draw_active_workspace(&mut dev);
        drop(dev);
        Arc::try_unwrap(link.sent)
            .expect("the device released its link")
            .into_inner()
            .unwrap()
    }

    /// The RGB565 pixels of one framebuffer packet. A packet is
    /// `[len][cmd][txn]`, then `display, x, y, width, height` (10 bytes), then
    /// the pixels; the transaction byte differs from packet to packet, so only
    /// the pixels say what a tile shows.
    fn drawn_pixels(packet: &[u8]) -> &[u8] {
        &packet[13..]
    }

    /// Whether two framebuffer packets show the same pixels. Compared through
    /// a helper so that a mismatch reports one line, not two 12 KB buffers.
    fn shows_the_same(a: &[u8], b: &[u8]) -> bool {
        drawn_pixels(a) == drawn_pixels(b)
    }

    /// Poll the ambient bridges until `done` holds, giving up after about a
    /// second. Returns whether `done` ever held.
    fn poll_until(ctrl: &ConsoleController, mut done: impl FnMut() -> bool) -> bool {
        for _ in 0..100 {
            let _ = ctrl.poll_ambient_alerts(Instant::now());
            if done() {
                return true;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        false
    }

    /// Assert that `rx` holds exactly `expected` hardware commands and that
    /// they are all redraws.
    fn assert_only_redraws(rx: &mpsc::Receiver<HwCommand>, expected: usize) {
        let mut redraws = 0;
        while let Ok(command) = rx.try_recv() {
            assert!(
                matches!(command, HwCommand::Redraw),
                "the ambient poll requests only redraws"
            );
            redraws += 1;
        }
        assert_eq!(redraws, expected);
    }

    /// The state the stub starts with, with `playing` and `lighting_25d` flipped.
    fn playing_no_lighting() -> serde_json::Value {
        serde_json::json!({
            "mode": "setup",
            "playing": true,
            "lighting_25d": false,
            "puppet_25d": false,
        })
    }

    #[test]
    fn framebuffer_reflects_bound_bridge_state() {
        let stub = PrismforgeBridgeStub::spawn();
        let (ctrl, _obs, _tmp) = controller_with_bridges(&prismforge_profile(), &stub);
        let playing = |ctrl: &ConsoleController| ctrl.live_state(Some("prismforge:playing"));
        assert!(
            poll_until(&ctrl, || playing(&ctrl).is_some()),
            "the bridge connects and reports its state"
        );

        // playing = false, lighting_25d = true, then the reverse.
        let before = framebuffer_packets(&ctrl);
        assert_eq!(before.len(), 23);
        stub.set_state(playing_no_lighting());
        assert!(
            poll_until(&ctrl, || playing(&ctrl).as_deref() == Some("true")),
            "the bridge's new state is adopted"
        );
        let after = framebuffer_packets(&ctrl);

        assert!(
            !shows_the_same(&before[0], &after[0]),
            "the Play / Pause tile is bound live and lit to `playing`"
        );
        assert!(
            !shows_the_same(&before[1], &after[1]),
            "the 2.5D Light tile is bound lit to `lighting_25d`"
        );
        for tile in 2..12 {
            assert!(
                shows_the_same(&before[tile], &after[tile]),
                "tile {tile} has no binding and must not change"
            );
        }
    }

    #[test]
    fn unconnected_bridge_leaves_bound_tiles_as_they_were() {
        // A binding whose bridge is not connected resolves to nothing: the tile
        // is drawn exactly as an unbound one.
        let stub = PrismforgeBridgeStub::spawn();
        let (ctrl, _obs, _tmp) = controller_with_bridges(&prismforge_profile(), &stub);

        let packets = framebuffer_packets(&ctrl);
        assert!(shows_the_same(&packets[0], &packets[2]));
        assert!(shows_the_same(&packets[1], &packets[2]));
    }

    #[test]
    fn a_change_to_a_bound_bridge_value_requests_a_redraw() {
        let stub = PrismforgeBridgeStub::spawn();
        let (ctrl, _obs, _tmp) = controller_with_bridges(&prismforge_profile(), &stub);
        let (tx, rx) = mpsc::channel();
        ctrl.inner.lock().unwrap().hw_tx = Some(tx);
        let playing = |ctrl: &ConsoleController| ctrl.live_state(Some("prismforge:playing"));

        // The first snapshot gives the bound tiles a state to show.
        assert!(poll_until(&ctrl, || playing(&ctrl).is_some()));
        assert_only_redraws(&rx, 1);

        // A change to a bound value: one redraw, however many polls it took to arrive.
        stub.set_state(playing_no_lighting());
        assert!(poll_until(&ctrl, || playing(&ctrl).as_deref() == Some("true")));
        assert_only_redraws(&rx, 1);

        // A change to a value no tile is bound to leaves the display alone.
        let mut unrelated = playing_no_lighting();
        unrelated["unrelated"] = serde_json::json!(1);
        stub.set_state(unrelated);
        let adopted = |ctrl: &ConsoleController| {
            ctrl.inner.lock().unwrap().bridges["prismforge"].get_u64("unrelated") == Some(1)
        };
        assert!(poll_until(&ctrl, || adopted(&ctrl)));
        let _ = ctrl.poll_ambient_alerts(Instant::now());
        assert_only_redraws(&rx, 0);
    }

    /// A keyboard step, as the shipped profiles write their keystroke fallbacks.
    fn key(vk: u16, label: &str) -> ConsoleStep {
        ConsoleStep::Key {
            ctrl: false,
            alt: false,
            shift: false,
            meta: false,
            vk,
            label: label.into(),
        }
    }

    #[test]
    fn bridge_hello_rejection_runs_the_keystroke_fallback() {
        // The real server closes the connection after `hello` when it does not
        // recognise the token. The tile's bridge step must then fail, so that its
        // keystroke fallback runs exactly as it does when nothing is listening.
        let stub = PrismforgeBridgeStub::spawn_rejecting();
        let profile = ConsoleProfile {
            id: "prismforge".into(),
            name: "PrismForge".into(),
            apps: vec!["prismforge".into()],
            workspaces: vec![
                openlogi_console::profile::WorkspaceDef {
                    name: "One".into(),
                    cells: vec![ControlDef {
                        label: "Play / Pause".into(),
                        steps: vec![ConsoleStep::Bridge {
                            app: "prismforge".into(),
                            op: "play_pause".into(),
                            args: serde_json::json!({}),
                            // The keystroke first, as the shipped profile writes
                            // it, then a step whose effect the test can see.
                            fallback: vec![
                                key(32, "Space"),
                                ConsoleStep::Workspace {
                                    target: "next".into(),
                                },
                            ],
                        }],
                        ..Default::default()
                    }],
                    ..Default::default()
                },
                openlogi_console::profile::WorkspaceDef {
                    name: "Two".into(),
                    ..Default::default()
                },
            ],
            ..Default::default()
        };
        let (ctrl, _obs, _tmp) = controller_with_bridges(&profile, &stub);
        let runtime = test_action_runtime();

        ctrl.handle_device_event(&touch_end_event(80, 40), &runtime.dispatcher());

        let guard = ctrl.inner.lock().unwrap();
        assert_eq!(
            guard.workspace, 1,
            "the keystroke fallback must run when hello is rejected"
        );
        assert_ne!(
            guard.last_action, "prismforge: play_pause",
            "an op the bridge rejected is not a completed op"
        );
    }

    /// Helper to create a profile with a touch strip binding.
    fn touch_strip_profile() -> ConsoleProfile {
        ConsoleProfile {
            id: "strip-test".into(),
            name: "Strip Test".into(),
            home_workspace: 0,
            workspaces: vec![
                openlogi_console::profile::WorkspaceDef {
                    name: "One".into(),
                    strip: Some(openlogi_console::profile::TouchStripDef {
                        label: "Strip".into(),
                        steps: vec![ConsoleStep::Workspace {
                            target: "next".into(),
                        }],
                        ..Default::default()
                    }),
                    ..Default::default()
                },
                openlogi_console::profile::WorkspaceDef {
                    name: "Two".into(),
                    ..Default::default()
                },
            ],
            ..Default::default()
        }
    }

    /// Helper to create a profile with page button overrides.
    fn page_button_override_profile() -> ConsoleProfile {
        ConsoleProfile {
            id: "page-btn-test".into(),
            name: "Page Button Test".into(),
            home_workspace: 0,
            workspaces: vec![
                openlogi_console::profile::WorkspaceDef {
                    name: "One".into(),
                    buttons: {
                        let mut b = BTreeMap::new();
                        b.insert(
                            "page-1".into(),
                            control_with_steps(vec![ConsoleStep::Workspace {
                                target: "home".into(),
                            }]),
                        );
                        b
                    },
                    ..Default::default()
                },
                openlogi_console::profile::WorkspaceDef {
                    name: "Two".into(),
                    ..Default::default()
                },
            ],
            ..Default::default()
        }
    }

    #[test]
    fn touch_strip_press_dispatches_configured_steps() {
        let (ctrl, obs, _tmp) = controller_with_profile(&touch_strip_profile());
        let runtime = test_action_runtime();

        // Touch strip at x=100 (page 1) triggers the configured workspace switch
        ctrl.handle_device_event(
            &openlogi_console::events::DeviceEvent::TouchStrip {
                phase: openlogi_console::events::TouchPhase::End,
                x: 100,
                id: 1,
            },
            &runtime.dispatcher(),
        );

        // Workspace should have switched from 0 to 1
        assert_eq!(ctrl.inner.lock().unwrap().workspace, 1);
        assert_eq!(obs.snapshot().consoles[0].workspace_name, "Two");
    }

    #[test]
    fn touch_strip_noop_when_unconfigured() {
        let profile = ConsoleProfile {
            id: "no-strip".into(),
            name: "No Strip".into(),
            home_workspace: 0,
            workspaces: vec![openlogi_console::profile::WorkspaceDef {
                name: "Main".into(),
                strip: None, // No strip configured
                ..Default::default()
            }],
            ..Default::default()
        };
        let (ctrl, _obs, _tmp) = controller_with_profile(&profile);
        let runtime = test_action_runtime();
        let initial_workspace = ctrl.inner.lock().unwrap().workspace;

        // Touch strip press with no configuration should be a no-op
        ctrl.handle_device_event(
            &openlogi_console::events::DeviceEvent::TouchStrip {
                phase: openlogi_console::events::TouchPhase::End,
                x: 100,
                id: 1,
            },
            &runtime.dispatcher(),
        );

        assert_eq!(ctrl.inner.lock().unwrap().workspace, initial_workspace);
    }

    /// A real `0x6D` (touch end) frame payload for a main-display touch, run
    /// through the production parser.
    fn touch_end_event(x: u16, y: u16) -> openlogi_console::events::DeviceEvent {
        let payload = [
            0x00,
            u8::try_from(x >> 8).unwrap(),
            u8::try_from(x & 0xFF).unwrap(),
            u8::try_from(y >> 8).unwrap(),
            u8::try_from(y & 0xFF).unwrap(),
            0x05,
        ];
        openlogi_console::events::DeviceEvent::parse(0x6D, &payload).unwrap()
    }

    /// A profile whose twelve tiles each switch to the next workspace.
    fn every_tile_switches_workspace_profile() -> ConsoleProfile {
        ConsoleProfile {
            id: "top-row".into(),
            name: "Top Row".into(),
            home_workspace: 0,
            workspaces: vec![
                openlogi_console::profile::WorkspaceDef {
                    name: "One".into(),
                    cells: vec![
                        control_with_steps(vec![ConsoleStep::Workspace {
                            target: "next".into(),
                        }]);
                        12
                    ],
                    ..Default::default()
                },
                openlogi_console::profile::WorkspaceDef {
                    name: "Two".into(),
                    ..Default::default()
                },
            ],
            ..Default::default()
        }
    }

    #[test]
    fn touches_anywhere_in_the_top_tile_row_fire_the_tile() {
        let profile = every_tile_switches_workspace_profile();
        let runtime = test_action_runtime();

        // Tiles 0-3 are drawn at y 5..85. A touch anywhere in that band, in each
        // tile's touch column, must run the tile's steps; none of it is strip.
        for (cell, x) in [80u16, 200, 300, 400].iter().enumerate() {
            for y in [5u16, 20, 39, 84] {
                let (ctrl, _obs, _tmp) = controller_with_profile(&profile);
                ctrl.handle_device_event(&touch_end_event(*x, y), &runtime.dispatcher());
                assert_eq!(
                    ctrl.inner.lock().unwrap().workspace,
                    1,
                    "tile {cell} at x={x} y={y} must fire"
                );
            }
        }
    }

    #[test]
    fn only_the_undrawn_margin_above_the_top_tile_row_is_strip() {
        let profile = every_tile_switches_workspace_profile();
        let runtime = test_action_runtime();

        // y 0..4 is the margin above the drawn top tile row: the strip band.
        let (ctrl, _obs, _tmp) = controller_with_profile(&profile);
        ctrl.handle_device_event(&touch_end_event(80, 4), &runtime.dispatcher());
        assert_eq!(ctrl.inner.lock().unwrap().workspace, 0);

        // y = 5 is the first drawn row of the tile and already belongs to it.
        let (ctrl, _obs, _tmp) = controller_with_profile(&profile);
        ctrl.handle_device_event(&touch_end_event(80, 5), &runtime.dispatcher());
        assert_eq!(ctrl.inner.lock().unwrap().workspace, 1);
    }

    #[test]
    fn page_button_override_precedence_over_default_workspace_switch() {
        let (ctrl, obs, _tmp) = controller_with_profile(&page_button_override_profile());
        let runtime = test_action_runtime();

        // Start on workspace 1 (index 1)
        ctrl.set_workspace(1).unwrap();
        assert_eq!(ctrl.inner.lock().unwrap().workspace, 1);
        assert_eq!(obs.snapshot().consoles[0].workspace_name, "Two");

        // Press page-1 (control 0x07) which has an override to go to "home" (workspace 0)
        ctrl.handle_device_event(
            &openlogi_console::events::DeviceEvent::Press {
                control: 0x07,
                down: true,
            },
            &runtime.dispatcher(),
        );

        // Override should win: workspace goes to 0 (home), not stay at 1
        assert_eq!(ctrl.inner.lock().unwrap().workspace, 0);
        assert_eq!(obs.snapshot().consoles[0].workspace_name, "One");
    }

    #[test]
    fn page_button_falls_back_to_default_when_no_override() {
        let profile = ConsoleProfile {
            id: "page-btn-fallback".into(),
            name: "Page Button Fallback".into(),
            home_workspace: 0,
            workspaces: vec![
                openlogi_console::profile::WorkspaceDef {
                    name: "One".into(),
                    ..Default::default()
                },
                openlogi_console::profile::WorkspaceDef {
                    name: "Two".into(),
                    ..Default::default()
                },
                openlogi_console::profile::WorkspaceDef {
                    name: "Three".into(),
                    ..Default::default()
                },
            ],
            ..Default::default()
        };
        let (ctrl, obs, _tmp) = controller_with_profile(&profile);
        let runtime = test_action_runtime();

        // Start on workspace 0
        assert_eq!(ctrl.inner.lock().unwrap().workspace, 0);
        assert_eq!(obs.snapshot().consoles[0].workspace_name, "One");

        // Press page-2 (control 0x08) with no override -> default workspace switch to index 1
        ctrl.handle_device_event(
            &openlogi_console::events::DeviceEvent::Press {
                control: 0x08,
                down: true,
            },
            &runtime.dispatcher(),
        );

        assert_eq!(ctrl.inner.lock().unwrap().workspace, 1);
        assert_eq!(obs.snapshot().consoles[0].workspace_name, "Two");
    }

    /// Three workspaces, and a profile-level binding for `page-3` (visible from
    /// every workspace) that goes home, so the binding's target (One) differs
    /// from the default switch's (Three).
    fn page_button_override_to_home_profile(override_steps: Vec<ConsoleStep>) -> ConsoleProfile {
        ConsoleProfile {
            id: "page-btn-home".into(),
            name: "Page Button Home".into(),
            home_workspace: 0,
            workspaces: vec![
                openlogi_console::profile::WorkspaceDef {
                    name: "One".into(),
                    ..Default::default()
                },
                openlogi_console::profile::WorkspaceDef {
                    name: "Two".into(),
                    ..Default::default()
                },
                openlogi_console::profile::WorkspaceDef {
                    name: "Three".into(),
                    ..Default::default()
                },
            ],
            buttons: BTreeMap::from([("page-3".into(), control_with_steps(override_steps))]),
            ..Default::default()
        }
    }

    fn go_home() -> Vec<ConsoleStep> {
        go("home")
    }

    /// One step: switch to the workspace `target` names.
    fn go(target: &str) -> Vec<ConsoleStep> {
        vec![ConsoleStep::Workspace {
            target: target.into(),
        }]
    }

    /// A real `0x4D` (touch move) frame payload for a main-display touch — the
    /// frame a touch's going down arrives in — through the production parser.
    /// It carries the same touch id as [`touch_end_event`].
    fn touch_move_event(x: u16, y: u16) -> openlogi_console::events::DeviceEvent {
        let payload = [
            0x00,
            u8::try_from(x >> 8).unwrap(),
            u8::try_from(x & 0xFF).unwrap(),
            u8::try_from(y >> 8).unwrap(),
            u8::try_from(y & 0xFF).unwrap(),
            0x05,
        ];
        openlogi_console::events::DeviceEvent::parse(0x4D, &payload).unwrap()
    }

    #[test]
    fn page_button_override_is_not_replaced_by_the_default_switch_when_keys_are_report_only() {
        let profile = page_button_override_to_home_profile(go_home());
        let runtime = test_action_runtime();

        // Presses are report-only: the binding does not run, and the button it
        // replaced does not fall through to the default switch either.
        let (ctrl, obs, _tmp) = controller_with_profile(&profile);
        ctrl.set_workspace(1).unwrap();
        ctrl.set_keys_live(false).unwrap();
        ctrl.handle_device_event(
            &openlogi_console::events::DeviceEvent::Press {
                control: 0x09,
                down: true,
            },
            &runtime.dispatcher(),
        );
        assert_eq!(ctrl.inner.lock().unwrap().workspace, 1);
        assert_eq!(obs.snapshot().consoles[0].workspace_name, "Two");

        // The same button with presses live runs the binding, not the default.
        let (ctrl, obs, _tmp) = controller_with_profile(&profile);
        ctrl.set_workspace(1).unwrap();
        ctrl.handle_device_event(
            &openlogi_console::events::DeviceEvent::Press {
                control: 0x09,
                down: true,
            },
            &runtime.dispatcher(),
        );
        assert_eq!(ctrl.inner.lock().unwrap().workspace, 0);
        assert_eq!(obs.snapshot().consoles[0].workspace_name, "One");

        // A page button without a binding keeps its default switch, report-only or not.
        let (ctrl, obs, _tmp) = controller_with_profile(&profile);
        ctrl.set_keys_live(false).unwrap();
        ctrl.handle_device_event(
            &openlogi_console::events::DeviceEvent::Press {
                control: 0x08,
                down: true,
            },
            &runtime.dispatcher(),
        );
        assert_eq!(ctrl.inner.lock().unwrap().workspace, 1);
        assert_eq!(obs.snapshot().consoles[0].workspace_name, "Two");
    }

    #[test]
    fn page_button_override_with_no_short_press_steps_keeps_the_default_switch() {
        // A binding that has nothing to run on a short press must not turn the
        // page button into a dead button.
        let profile = page_button_override_to_home_profile(Vec::new());
        let (ctrl, obs, _tmp) = controller_with_profile(&profile);
        let runtime = test_action_runtime();
        ctrl.set_workspace(1).unwrap();

        ctrl.handle_device_event(
            &openlogi_console::events::DeviceEvent::Press {
                control: 0x09,
                down: true,
            },
            &runtime.dispatcher(),
        );

        assert_eq!(ctrl.inner.lock().unwrap().workspace, 2);
        assert_eq!(obs.snapshot().consoles[0].workspace_name, "Three");
    }

    /// A physical button (`control`) going down or being released, as the
    /// device reports it.
    fn button_event(control: u8, down: bool) -> openlogi_console::events::DeviceEvent {
        openlogi_console::events::DeviceEvent::Press { control, down }
    }

    #[test]
    fn a_button_release_runs_only_the_binding_its_press_resolved() {
        // `page-3` is unbound in `w0`, bound with long steps in `w1`, and
        // bound with short steps to `w1` and long steps to `w0` in `w2`.
        let mut workspaces = step_count_workspaces(3);
        workspaces[1].buttons = BTreeMap::from([(
            "page-3".into(),
            ControlDef {
                long: go("w1"),
                ..Default::default()
            },
        )]);
        workspaces[2].buttons = BTreeMap::from([(
            "page-3".into(),
            ControlDef {
                steps: go("w1"),
                long: go("w0"),
                ..Default::default()
            },
        )]);
        let profile = ConsoleProfile {
            id: "page-release".into(),
            name: "Page Release".into(),
            home_workspace: 0,
            workspaces,
            ..Default::default()
        };
        let runtime = test_action_runtime();
        let workspace = |ctrl: &ConsoleController| ctrl.inner.lock().unwrap().workspace;
        let press = |ctrl: &ConsoleController, down: bool| {
            ctrl.handle_device_event(&button_event(0x09, down), &runtime.dispatcher());
        };

        // A tap from `w0`, where the button is unbound: the press switches to
        // page three, and the release runs nothing of what is bound there.
        let (ctrl, _obs, _tmp) = controller_with_profile(&profile);
        set_long_press_after(&ctrl, Duration::from_secs(3600));
        press(&ctrl, true);
        assert_eq!(workspace(&ctrl), 2, "an unbound page button switches pages");
        press(&ctrl, false);
        assert_eq!(
            workspace(&ctrl),
            2,
            "the release must not run the binding the switch just exposed"
        );

        // A held press from `w2` while another control moves to `w1` before
        // the release: the long steps are those of the binding the press
        // resolved to, not `w1`'s.
        let (ctrl, _obs, _tmp) = controller_with_profile(&profile);
        set_long_press_after(&ctrl, Duration::ZERO);
        ctrl.set_workspace(2).unwrap();
        press(&ctrl, true);
        ctrl.set_workspace(1).unwrap();
        press(&ctrl, false);
        assert_eq!(
            workspace(&ctrl),
            0,
            "the release runs the long steps resolved at the press"
        );
    }

    #[test]
    fn held_button_long_steps_run_nothing_while_presses_are_report_only() {
        // The round button `fn-left` and the page button `page-1`, each with
        // long steps that go to the next workspace.
        let buttons = BTreeMap::from([
            (
                "fn-left".into(),
                ControlDef {
                    long: go("next"),
                    ..Default::default()
                },
            ),
            (
                "page-1".into(),
                ControlDef {
                    long: go("next"),
                    ..Default::default()
                },
            ),
        ]);
        let profile = ConsoleProfile {
            id: "long-report-only".into(),
            name: "Long Report Only".into(),
            home_workspace: 0,
            workspaces: step_count_workspaces(2),
            buttons,
            ..Default::default()
        };
        let runtime = test_action_runtime();
        let workspace = |ctrl: &ConsoleController| ctrl.inner.lock().unwrap().workspace;

        for (control, kind) in [
            (0x14u8, "round button fn-left"),
            (0x07, "page button page-1"),
        ] {
            let hold = |ctrl: &ConsoleController| {
                ctrl.handle_device_event(&button_event(control, true), &runtime.dispatcher());
                ctrl.handle_device_event(&button_event(control, false), &runtime.dispatcher());
            };

            // The control: with presses live, the hold runs the long steps.
            let (ctrl, _obs, _tmp) = controller_with_profile(&profile);
            set_long_press_after(&ctrl, Duration::ZERO);
            hold(&ctrl);
            assert_eq!(
                workspace(&ctrl),
                1,
                "the control, {kind}: a held button runs its long steps"
            );

            ctrl.set_workspace(0).unwrap();
            ctrl.set_keys_live(false).unwrap();
            hold(&ctrl);
            assert_eq!(
                workspace(&ctrl),
                0,
                "{kind}: a held button runs nothing while presses are report-only"
            );
        }
    }

    #[test]
    fn a_touch_that_lifts_on_the_other_surface_takes_its_start_with_it() {
        use openlogi_console::events::{DeviceEvent, TouchPhase};

        // Tile 2 (third of the top row) and the strip each run their short
        // steps on a tap and their long steps when held.
        let cell = ControlDef {
            steps: go("w1"),
            long: go("w2"),
            ..Default::default()
        };
        let strip = openlogi_console::profile::TouchStripDef {
            steps: go("w1"),
            long: go("w2"),
            ..Default::default()
        };
        let mut workspaces = step_count_workspaces(3);
        workspaces[0].cells = vec![ControlDef::default(), ControlDef::default(), cell];
        workspaces[0].strip = Some(strip);
        let profile = ConsoleProfile {
            id: "crossed-touch".into(),
            name: "Crossed Touch".into(),
            home_workspace: 0,
            workspaces,
            ..Default::default()
        };
        let runtime = test_action_runtime();
        // Past this a press is long; the taps below take far less.
        let long_press_after = Duration::from_secs(1);
        let workspace = |ctrl: &ConsoleController| ctrl.inner.lock().unwrap().workspace;
        // A touch going down and lifting, as a pair of device events. Tile
        // 2's touch column is x 180..270: y 40 is on the tile, y 2 is in the
        // strip band above it. Every event carries touch id 5.
        let on_tile = (touch_move_event(200, 40), touch_end_event(200, 40));
        let in_strip = (
            DeviceEvent::TouchStrip {
                phase: TouchPhase::Move,
                x: 200,
                id: 5,
            },
            touch_end_event(200, 2),
        );
        let tap = |ctrl: &ConsoleController, touch: &(DeviceEvent, DeviceEvent)| {
            ctrl.handle_device_event(&touch.0, &runtime.dispatcher());
            ctrl.handle_device_event(&touch.1, &runtime.dispatcher());
        };
        let crossed = |ctrl: &ConsoleController,
                       down: &(DeviceEvent, DeviceEvent),
                       up: &(DeviceEvent, DeviceEvent)| {
            ctrl.handle_device_event(&down.0, &runtime.dispatcher());
            ctrl.handle_device_event(&up.1, &runtime.dispatcher());
        };

        let (tiles, _obs_tiles, _tmp_tiles) = controller_with_profile(&profile);
        let (strip, _obs_strip, _tmp_strip) = controller_with_profile(&profile);
        set_long_press_after(&tiles, long_press_after);
        set_long_press_after(&strip, long_press_after);

        // Down on tile 2 and lifted in the strip band; and down in the strip
        // band and lifted on tile 2.
        crossed(&tiles, &on_tile, &in_strip);
        crossed(&strip, &in_strip, &on_tile);
        // Each ran the short steps of the surface it lifted on. Back to `w0`,
        // so the taps below show what they ran.
        tiles.set_workspace(0).unwrap();
        strip.set_workspace(0).unwrap();

        // Well past the long-press threshold, each surface gets a quick tap.
        std::thread::sleep(long_press_after + Duration::from_millis(100));
        tap(&tiles, &on_tile);
        assert_eq!(
            workspace(&tiles),
            1,
            "a tap on tile 2 after a touch lifted from it into the strip band is a short press"
        );
        tap(&strip, &in_strip);
        assert_eq!(
            workspace(&strip),
            1,
            "a tap on the strip after a touch lifted from it onto tile 2 is a short press"
        );
    }
}
