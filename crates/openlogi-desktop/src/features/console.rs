//! Full Loupedeck CT Studio workspace inside OpenLogi (`DetailTab::Console` &
//! `DetailTab::ConsoleHardware`).
//!
//! Two-column Studio layout matching `MouseModelView`:
//! - Top Profile & Workspace Scope Bar: profile switcher, `+ New Profile`,
//!   `Rename Profile`, `Follow Apps / Pinned`, `Import .lp5…`, and workspace
//!   tabs (`+ Workspace`, `Rename WS`, `★ Home`, `Delete WS`).
//! - Center stage: realistic Loupedeck CT hardware mockup with live `faces/*.png`.
//! - Right inspector: Label, Pure-Rust Face/Icon Designer, and Action/Step Editor.
//!
//! Hardware & Bridges (`DetailTab::ConsoleHardware`) renders as a companion
//! [`ConsoleHardwarePanel`] using OpenLogi's native `PanelCard`, `SliderRow`,
//! `Toggle`/`toggle_row`, and live localhost bridge status cards.

mod catalog;
mod inspector;
mod mockup;
pub(crate) mod visual;

use std::path::PathBuf;

use gpui::{
    AppContext as _, Context, Entity, InteractiveElement as _, IntoElement, ParentElement as _,
    PathPromptOptions, Render, StatefulInteractiveElement as _, Styled, Subscription, Window, div,
    prelude::FluentBuilder as _, px, rgb,
};
use gpui_kit::component::{
    Icon, Selectable as _, WindowExt as _,
    button::ButtonVariants as _,
    h_flex,
    input::InputState,
    scroll::ScrollableElement as _,
    slider::Slider,
    v_flex,
};
use openlogi_console::face_render::{
    CellFaceSpec, icon_svg_body, render_cell_face, render_knob_face, render_wheel_face,
};
use openlogi_console::profile::{
    ConsoleProfile, ConsoleStep, ConsoleStore, ControlDef, DialDef, WorkspaceDef, sanitize_id,
};
use openlogi_ipc::ConsoleBridgeSnapshot;

use crate::state::{AppState, StateEvent};
use crate::ui::commit_slider::{CommitSlider, SliderRange};
use crate::ui::components::{
    PanelCard, Toggle, control_button, control_input, save_cancel_footer, toggle_row,
};
use crate::ui::slider_row::SliderRow;
use crate::ui::theme::{self, FocusRingStyle as _, PressableStyle as _, SelectableStyle as _, Typography as _};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum SelectedControl {
    Cell(usize),
    Knob(usize),
    Wheel,
    Button(u8),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum DialDirection {
    Left,
    Right,
    Press,
}

/// Interactive CT Studio GPUI panel rendered inside `DetailTab::Console`.
pub struct ConsolePanel {
    store: ConsoleStore,
    profiles: Vec<ConsoleProfile>,
    active_profile_id: Option<String>,
    workspace_idx: usize,
    pub(super) selected: SelectedControl,
    pub(super) dial_dir: DialDirection,
    swap_mode: bool,
    swap_source_cell: Option<usize>,
    last_seen_input_seq: u64,
    label_sync_needed: bool,
    pub(super) label_input: Entity<InputState>,
    pub(super) shortcut_input: Entity<InputState>,
    pub(super) face_bg_hex: String,
    pub(super) face_fg_hex: String,
    pub(super) face_icon: Option<String>,
    status_notice: Option<String>,
    #[expect(dead_code, reason = "held to keep the AppState subscription alive")]
    state_obs: Subscription,
}

impl ConsolePanel {
    /// Create the Loupedeck CT Studio panel backed by `~/.config/openlogi/console/profiles`.
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let store = ConsoleStore::new(default_profiles_dir());
        let profiles = store.list();
        let active_profile_id = profiles
            .iter()
            .find(|p| p.id == "studio")
            .or_else(|| profiles.first())
            .map(|p| p.id.clone());

        let label_input = cx.new(|cx| InputState::new(window, cx).placeholder("Control label…"));
        let shortcut_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder("Cmd+S, Shift+A, F5, or text/path…")
        });
        let state_obs = AppState::repaint_on(cx, |event| {
            matches!(
                event,
                StateEvent::InventoryChanged | StateEvent::AgentChanged
            )
        });

        let mut panel = Self {
            store,
            profiles,
            active_profile_id,
            workspace_idx: 0,
            selected: SelectedControl::Cell(0),
            dial_dir: DialDirection::Press,
            swap_mode: false,
            swap_source_cell: None,
            last_seen_input_seq: 0,
            label_sync_needed: false,
            label_input,
            shortcut_input,
            face_bg_hex: "#1d3557".into(),
            face_fg_hex: "#f0f5ff".into(),
            face_icon: Some("sparkles".into()),
            status_notice: None,
            state_obs,
        };
        panel.sync_label_input_from_selection(window, cx);
        panel
    }

    fn reload_local_profiles(&mut self) {
        self.profiles = self.store.list();
        if let Some(ref active) = self.active_profile_id
            && !self.profiles.iter().any(|p| p.id == *active)
        {
            self.active_profile_id = self.profiles.first().map(|p| p.id.clone());
            self.workspace_idx = 0;
        }
        if self.active_profile_id.is_none() {
            self.active_profile_id = self.profiles.first().map(|p| p.id.clone());
        }
    }

    fn active_profile(&self) -> Option<&ConsoleProfile> {
        let id = self.active_profile_id.as_deref()?;
        self.profiles.iter().find(|p| p.id == id)
    }

    fn active_profile_mut(&mut self) -> Option<&mut ConsoleProfile> {
        let id = self.active_profile_id.clone()?;
        self.profiles.iter_mut().find(|p| p.id == id)
    }

    /// Whether the active console profile has haptics enabled.
    pub(crate) fn active_profile_haptics(&self) -> bool {
        self.active_profile().is_none_or(|p| p.haptics)
    }

    /// Update the active profile's haptics flag, save, and push to the agent.
    pub(crate) fn set_active_profile_haptics(&mut self, enabled: bool, cx: &mut Context<Self>) {
        if let Some(profile) = self.active_profile_mut() {
            profile.haptics = enabled;
        }
        self.save_active_and_reload_agent(cx);
    }

    fn save_active_and_reload_agent(&mut self, cx: &mut Context<Self>) {
        if let Some(profile) = self.active_profile().cloned() {
            match self.store.save(&profile) {
                Ok(()) => {
                    if let Some(state) = AppState::try_read(cx) {
                        state.console_reload_profiles();
                    }
                    self.status_notice = Some(format!("Saved '{}' & updated CT", profile.name));
                }
                Err(e) => {
                    self.status_notice = Some(format!("Save error: {e}"));
                }
            }
        }
        cx.notify();
    }

    pub(super) fn select_control(
        &mut self,
        control: SelectedControl,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.selected = control;
        self.sync_label_input_from_selection(window, cx);
        cx.notify();
    }

    /// Swap two touch cells (`0..12`) in the active workspace and push to the CT.
    pub(super) fn swap_cells(&mut self, src: usize, dst: usize, cx: &mut Context<Self>) {
        if src == dst || src >= 12 || dst >= 12 {
            return;
        }
        let ws_idx = self.workspace_idx;
        if let Some(profile) = self.active_profile_mut()
            && let Some(ws) = profile.workspaces.get_mut(ws_idx)
        {
            if ws.cells.len() < 12 {
                ws.cells.resize_with(12, ControlDef::default);
            }
            ws.cells.swap(src, dst);
        } else {
            return;
        }
        self.selected = SelectedControl::Cell(dst);
        self.label_sync_needed = true;
        self.status_notice = Some(format!("Swapped Cell #{} ↔ Cell #{}", src + 1, dst + 1));
        self.save_active_and_reload_agent(cx);
    }

    /// Clear a touch cell's face image and/or action steps and push to the CT.
    pub(super) fn clear_cell(
        &mut self,
        idx: usize,
        clear_face: bool,
        clear_steps: bool,
        cx: &mut Context<Self>,
    ) {
        if idx >= 12 || (!clear_face && !clear_steps) {
            return;
        }
        let ws_idx = self.workspace_idx;
        if let Some(profile) = self.active_profile_mut()
            && let Some(ws) = profile.workspaces.get_mut(ws_idx)
            && let Some(cell) = ws.cells.get_mut(idx)
        {
            if clear_face {
                cell.face = None;
            }
            if clear_steps {
                cell.steps.clear();
            }
        } else {
            return;
        }
        self.save_active_and_reload_agent(cx);
    }

    /// Duplicate a touch cell into the next empty cell in the active workspace.
    pub(super) fn duplicate_cell_to_next_empty(&mut self, idx: usize, cx: &mut Context<Self>) {
        if idx >= 12 {
            return;
        }
        let ws_idx = self.workspace_idx;
        let dst = if let Some(profile) = self.active_profile_mut()
            && let Some(ws) = profile.workspaces.get_mut(ws_idx)
        {
            if ws.cells.len() < 12 {
                ws.cells.resize_with(12, ControlDef::default);
            }
            let src_cell = ws.cells[idx].clone();
            let empty_dst = (1..12).map(|offset| (idx + offset) % 12).find(|&i| {
                let c = &ws.cells[i];
                c.label.trim().is_empty() && c.face.is_none() && c.steps.is_empty()
            });
            if let Some(target) = empty_dst {
                ws.cells[target] = src_cell;
                Some(target)
            } else {
                None
            }
        } else {
            None
        };

        if let Some(target) = dst {
            self.selected = SelectedControl::Cell(target);
            self.label_sync_needed = true;
            self.status_notice = Some(format!(
                "Duplicated Cell #{} → Cell #{}",
                idx + 1,
                target + 1
            ));
            self.save_active_and_reload_agent(cx);
        } else {
            self.status_notice = Some("No empty cell available in this workspace".into());
            cx.notify();
        }
    }

    /// Load a PNG from `path`, store it in the active profile's `faces/` folder,
    /// assign it to the currently selected control, and push to the CT.
    #[expect(
        clippy::needless_pass_by_value,
        reason = "shared ConsolePanel helper signature for inspector face upload"
    )]
    pub(super) fn upload_face_png(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        if matches!(self.selected, SelectedControl::Button(_)) {
            return;
        }
        let Ok(png_bytes) = std::fs::read(&path) else {
            self.status_notice = Some(format!("Failed to read {}", path.display()));
            cx.notify();
            return;
        };
        let Some(profile_id) = self.active_profile_id.clone() else {
            return;
        };
        let Ok(filename) = self.store.save_face_png(&profile_id, &png_bytes) else {
            self.status_notice = Some("Failed to save uploaded face PNG".into());
            cx.notify();
            return;
        };

        let ws_idx = self.workspace_idx;
        let sel = self.selected;
        if let Some(profile) = self.active_profile_mut()
            && let Some(ws) = profile.workspaces.get_mut(ws_idx)
        {
            match sel {
                SelectedControl::Cell(i) if i < 12 => {
                    if ws.cells.len() <= i {
                        ws.cells.resize_with(12, ControlDef::default);
                    }
                    ws.cells[i].face = Some(filename);
                }
                SelectedControl::Knob(i) if i < 6 => {
                    if ws.knobs.len() <= i {
                        ws.knobs.resize_with(6, DialDef::default);
                    }
                    ws.knobs[i].face = Some(filename);
                }
                SelectedControl::Wheel => {
                    ws.wheel.face = Some(filename);
                }
                _ => {}
            }
        }
        self.save_active_and_reload_agent(cx);
    }

    /// Append a recorded keyboard shortcut step to the currently selected control.
    #[expect(
        clippy::needless_pass_by_value,
        clippy::fn_params_excessive_bools,
        reason = "shared ConsolePanel helper signature matching ConsoleStep::Key modifier flags"
    )]
    pub(super) fn record_shortcut_step(
        &mut self,
        ctrl: bool,
        alt: bool,
        shift: bool,
        meta: bool,
        label: String,
        cx: &mut Context<Self>,
    ) {
        let trimmed = label.trim().to_string();
        if trimmed.is_empty() {
            return;
        }
        self.append_step(
            ConsoleStep::Key {
                ctrl,
                alt,
                shift,
                meta,
                vk: 0,
                label: trimmed,
            },
            cx,
        );
    }

    pub(super) fn on_cell_clicked(
        &mut self,
        idx: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.swap_mode {
            if let Some(src) = self.swap_source_cell.take() {
                self.swap_mode = false;
                if src != idx {
                    self.swap_cells(src, idx, cx);
                }
                self.select_control(SelectedControl::Cell(idx), window, cx);
            } else {
                self.swap_source_cell = Some(idx);
                self.status_notice = Some(format!(
                    "Click destination tile to swap with Cell #{}",
                    idx + 1
                ));
                cx.notify();
            }
        } else {
            self.select_control(SelectedControl::Cell(idx), window, cx);
        }
    }

    pub(super) fn select_workspace(
        &mut self,
        idx: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let ws_count = self
            .active_profile()
            .map_or(0, |p| p.workspaces.len());
        if idx >= ws_count {
            return;
        }
        self.workspace_idx = idx;
        if let Some(serial) = active_console_serial(cx)
            && let Some(state) = AppState::try_read(cx)
        {
            state.console_set_workspace(serial, idx);
        }
        self.sync_label_input_from_selection(window, cx);
        cx.notify();
    }

    fn sync_label_input_from_selection(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.label_sync_needed = false;
        let label = self
            .active_profile()
            .and_then(|p| {
                let ws = p.workspaces.get(self.workspace_idx)?;
                Some(match self.selected {
                    SelectedControl::Cell(i) => {
                        ws.cells.get(i).map(|c| c.label.clone()).unwrap_or_default()
                    }
                    SelectedControl::Knob(i) => {
                        ws.knobs.get(i).map(|k| k.label.clone()).unwrap_or_default()
                    }
                    SelectedControl::Wheel => ws.wheel.label.clone(),
                    SelectedControl::Button(code) => {
                        let key = code.to_string();
                        ws.buttons
                            .get(&key)
                            .or_else(|| p.buttons.get(&key))
                            .map(|b| b.label.clone())
                            .unwrap_or_default()
                    }
                })
            })
            .unwrap_or_default();

        self.label_input
            .update(cx, |input, cx| input.set_value(label, window, cx));
    }

    pub(super) fn apply_label_from_input(
        &mut self,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let text = self.label_input.read(cx).value().trim().to_string();
        let ws_idx = self.workspace_idx;
        let sel = self.selected;
        if let Some(profile) = self.active_profile_mut()
            && let Some(ws) = profile.workspaces.get_mut(ws_idx)
        {
            match sel {
                SelectedControl::Cell(i) if i < 12 => {
                    if ws.cells.len() <= i {
                        ws.cells.resize_with(12, ControlDef::default);
                    }
                    ws.cells[i].label = text;
                }
                SelectedControl::Knob(i) if i < 6 => {
                    if ws.knobs.len() <= i {
                        ws.knobs.resize_with(6, DialDef::default);
                    }
                    ws.knobs[i].label = text;
                }
                SelectedControl::Wheel => {
                    ws.wheel.label = text;
                }
                SelectedControl::Button(code) => {
                    let entry = ws.buttons.entry(code.to_string()).or_default();
                    entry.label = text;
                }
                _ => {}
            }
        }
        self.save_active_and_reload_agent(cx);
    }

    pub(super) fn render_and_apply_face(
        &mut self,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let label = self.label_input.read(cx).value().trim().to_string();
        let icon_body = self.face_icon.as_deref().and_then(icon_svg_body);
        let bg = self.face_bg_hex.clone();
        let fg = self.face_fg_hex.clone();

        let png_result = match self.selected {
            SelectedControl::Cell(_) => render_cell_face(&CellFaceSpec {
                label: &label,
                bg_hex: &bg,
                fg_hex: &fg,
                icon_svg_body: icon_body,
            }),
            SelectedControl::Knob(_) => render_knob_face(&label, &bg, &fg, "-", "+"),
            SelectedControl::Wheel => render_wheel_face(&label, &bg, &fg, icon_body),
            SelectedControl::Button(_) => return,
        };

        let Ok(png_bytes) = png_result else {
            self.status_notice = Some("Face render failed".into());
            cx.notify();
            return;
        };

        let Some(profile_id) = self.active_profile_id.clone() else {
            return;
        };
        let Ok(filename) = self.store.save_face_png(&profile_id, &png_bytes) else {
            self.status_notice = Some("Failed to write face PNG".into());
            cx.notify();
            return;
        };

        let ws_idx = self.workspace_idx;
        let sel = self.selected;
        if let Some(profile) = self.active_profile_mut()
            && let Some(ws) = profile.workspaces.get_mut(ws_idx)
        {
            match sel {
                SelectedControl::Cell(i) if i < 12 => {
                    if ws.cells.len() <= i {
                        ws.cells.resize_with(12, ControlDef::default);
                    }
                    ws.cells[i].label = label;
                    ws.cells[i].face = Some(filename);
                }
                SelectedControl::Knob(i) if i < 6 => {
                    if ws.knobs.len() <= i {
                        ws.knobs.resize_with(6, DialDef::default);
                    }
                    ws.knobs[i].label = label;
                    ws.knobs[i].face = Some(filename);
                }
                SelectedControl::Wheel => {
                    ws.wheel.label = label;
                    ws.wheel.face = Some(filename);
                }
                _ => {}
            }
        }
        self.save_active_and_reload_agent(cx);
    }

    pub(super) fn clear_selected_face(&mut self, cx: &mut Context<Self>) {
        let ws_idx = self.workspace_idx;
        let sel = self.selected;
        if let Some(profile) = self.active_profile_mut()
            && let Some(ws) = profile.workspaces.get_mut(ws_idx)
        {
            match sel {
                SelectedControl::Cell(i) => {
                    if let Some(cell) = ws.cells.get_mut(i) {
                        cell.face = None;
                    }
                }
                SelectedControl::Knob(i) => {
                    if let Some(knob) = ws.knobs.get_mut(i) {
                        knob.face = None;
                    }
                }
                SelectedControl::Wheel => {
                    ws.wheel.face = None;
                }
                SelectedControl::Button(_) => {}
            }
        }
        self.save_active_and_reload_agent(cx);
    }

    pub(super) fn append_step(&mut self, step: ConsoleStep, cx: &mut Context<Self>) {
        let ws_idx = self.workspace_idx;
        let sel = self.selected;
        let dir = self.dial_dir;
        if let Some(profile) = self.active_profile_mut()
            && let Some(ws) = profile.workspaces.get_mut(ws_idx)
        {
            match sel {
                SelectedControl::Cell(i) if i < 12 => {
                    if ws.cells.len() <= i {
                        ws.cells.resize_with(12, ControlDef::default);
                    }
                    ws.cells[i].steps.push(step);
                }
                SelectedControl::Knob(i) if i < 6 => {
                    if ws.knobs.len() <= i {
                        ws.knobs.resize_with(6, DialDef::default);
                    }
                    let knob = &mut ws.knobs[i];
                    match dir {
                        DialDirection::Left => knob.left.push(step),
                        DialDirection::Right => knob.right.push(step),
                        DialDirection::Press => knob.press.push(step),
                    }
                }
                SelectedControl::Wheel => match dir {
                    DialDirection::Left => ws.wheel.left.push(step),
                    DialDirection::Right => ws.wheel.right.push(step),
                    DialDirection::Press => ws.wheel.press.push(step),
                },
                SelectedControl::Button(code) => {
                    let entry = ws
                        .buttons
                        .entry(code.to_string())
                        .or_insert_with(ControlDef::default);
                    entry.steps.push(step);
                }
                _ => {}
            }
        }
        self.save_active_and_reload_agent(cx);
    }

    pub(super) fn remove_step(&mut self, index: usize, cx: &mut Context<Self>) {
        let ws_idx = self.workspace_idx;
        let sel = self.selected;
        let dir = self.dial_dir;
        if let Some(profile) = self.active_profile_mut()
            && let Some(ws) = profile.workspaces.get_mut(ws_idx)
        {
            let target: Option<&mut Vec<ConsoleStep>> = match sel {
                SelectedControl::Cell(i) => ws.cells.get_mut(i).map(|c| &mut c.steps),
                SelectedControl::Knob(i) => ws.knobs.get_mut(i).map(|k| match dir {
                    DialDirection::Left => &mut k.left,
                    DialDirection::Right => &mut k.right,
                    DialDirection::Press => &mut k.press,
                }),
                SelectedControl::Wheel => Some(match dir {
                    DialDirection::Left => &mut ws.wheel.left,
                    DialDirection::Right => &mut ws.wheel.right,
                    DialDirection::Press => &mut ws.wheel.press,
                }),
                SelectedControl::Button(code) => {
                    ws.buttons.get_mut(&code.to_string()).map(|b| &mut b.steps)
                }
            };
            if let Some(list) = target
                && index < list.len()
            {
                list.remove(index);
            }
        }
        self.save_active_and_reload_agent(cx);
    }

    pub(super) fn clear_selected_steps(&mut self, cx: &mut Context<Self>) {
        let ws_idx = self.workspace_idx;
        let sel = self.selected;
        let dir = self.dial_dir;
        if let Some(profile) = self.active_profile_mut()
            && let Some(ws) = profile.workspaces.get_mut(ws_idx)
        {
            match sel {
                SelectedControl::Cell(i) => {
                    if let Some(c) = ws.cells.get_mut(i) {
                        c.steps.clear();
                    }
                }
                SelectedControl::Knob(i) => {
                    if let Some(k) = ws.knobs.get_mut(i) {
                        match dir {
                            DialDirection::Left => k.left.clear(),
                            DialDirection::Right => k.right.clear(),
                            DialDirection::Press => k.press.clear(),
                        }
                    }
                }
                SelectedControl::Wheel => match dir {
                    DialDirection::Left => ws.wheel.left.clear(),
                    DialDirection::Right => ws.wheel.right.clear(),
                    DialDirection::Press => ws.wheel.press.clear(),
                },
                SelectedControl::Button(code) => {
                    if let Some(b) = ws.buttons.get_mut(&code.to_string()) {
                        b.steps.clear();
                    }
                }
            }
        }
        self.save_active_and_reload_agent(cx);
    }

    pub(super) fn add_shortcut_step_from_input(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let raw = self.shortcut_input.read(cx).value().trim().to_string();
        if raw.is_empty() {
            return;
        }
        let parts: Vec<String> = raw
            .split('+')
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect();
        if parts.is_empty() {
            return;
        }
        let mut ctrl = false;
        let mut alt = false;
        let mut shift = false;
        let mut meta = false;
        let key = parts.last().cloned().unwrap_or_default();
        for m in &parts[..parts.len().saturating_sub(1)] {
            match m.to_ascii_lowercase().as_str() {
                "ctrl" | "control" => ctrl = true,
                "alt" | "opt" | "option" => alt = true,
                "shift" => shift = true,
                "cmd" | "command" | "meta" | "super" | "win" => meta = true,
                _ => {}
            }
        }
        self.shortcut_input
            .update(cx, |i, cx| i.set_value(String::new(), window, cx));
        self.record_shortcut_step(ctrl, alt, shift, meta, key, cx);
    }

    pub(super) fn add_text_step_from_input(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let text = self.shortcut_input.read(cx).value().to_string();
        if text.is_empty() {
            return;
        }
        self.shortcut_input
            .update(cx, |i, cx| i.set_value(String::new(), window, cx));
        self.append_step(ConsoleStep::Text { text }, cx);
    }

    pub(super) fn add_launch_step_from_input(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let target = self.shortcut_input.read(cx).value().trim().to_string();
        if target.is_empty() {
            return;
        }
        self.shortcut_input
            .update(cx, |i, cx| i.set_value(String::new(), window, cx));
        self.append_step(ConsoleStep::Launch { target }, cx);
    }

    fn open_new_profile_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let default_name = format!("Profile {}", self.profiles.len() + 1);
        let input = cx.new(|cx| {
            let mut state = InputState::new(window, cx).placeholder("e.g. Blender, Video Edit…");
            state.set_value(default_name, window, cx);
            state
        });
        let panel = cx.entity();
        window.open_dialog(cx, move |dialog, window, cx| {
            input.update(cx, |state, cx| state.focus(window, cx));
            dialog
                .w(px(400.))
                .title("New Console Profile")
                .child(
                    v_flex().gap_2().child(control_input(&input)).child(
                        div()
                            .text_caption()
                            .text_color(theme::palette(cx).text_muted)
                            .child("Creates a new Loupedeck CT profile with one blank workspace."),
                    ),
                )
                .footer(save_cancel_footer())
                .on_ok({
                    let input = input.clone();
                    let panel = panel.clone();
                    move |_, window, cx| {
                        let name = input.read(cx).value().trim().to_string();
                        if name.is_empty() {
                            return false;
                        }
                        panel.update(cx, |this, cx| {
                            this.create_profile_named(&name, window, cx);
                        });
                        true
                    }
                })
        });
    }

    fn create_profile_named(&mut self, name: &str, window: &mut Window, cx: &mut Context<Self>) {
        let base_id = sanitize_id(name);
        let base_id = if base_id.is_empty() {
            format!("profile-{}", self.profiles.len() + 1)
        } else {
            base_id
        };
        let mut id = base_id.clone();
        let mut suffix = 2usize;
        while self.profiles.iter().any(|p| p.id == id) {
            id = format!("{base_id}-{suffix}");
            suffix += 1;
        }
        let profile = ConsoleProfile {
            id: id.clone(),
            name: name.to_string(),
            haptics: true,
            workspaces: vec![WorkspaceDef {
                name: "Main".into(),
                ..Default::default()
            }],
            ..Default::default()
        };
        if self.store.save(&profile).is_ok() {
            self.reload_local_profiles();
            self.active_profile_id = Some(id.clone());
            self.workspace_idx = 0;
            if let Some(state) = AppState::try_read(cx) {
                state.console_reload_profiles();
                if let Some(serial) = state.consoles().first().map(|c| c.serial.clone()) {
                    state.console_pin_profile(serial, Some(id));
                }
            }
            self.status_notice = Some(format!("Created profile '{name}'"));
            self.sync_label_input_from_selection(window, cx);
        }
        cx.notify();
    }

    fn open_rename_profile_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(current_name) = self.active_profile().map(|p| p.name.clone()) else {
            return;
        };
        let input = cx.new(|cx| {
            let mut state = InputState::new(window, cx).placeholder("Profile name…");
            state.set_value(current_name, window, cx);
            state
        });
        let panel = cx.entity();
        window.open_dialog(cx, move |dialog, window, cx| {
            input.update(cx, |state, cx| state.focus(window, cx));
            dialog
                .w(px(400.))
                .title("Rename Profile")
                .child(
                    v_flex().gap_2().child(control_input(&input)).child(
                        div()
                            .text_caption()
                            .text_color(theme::palette(cx).text_muted)
                            .child("Updates the display name of the active console profile."),
                    ),
                )
                .footer(save_cancel_footer())
                .on_ok({
                    let input = input.clone();
                    let panel = panel.clone();
                    move |_, _, cx| {
                        let name = input.read(cx).value().trim().to_string();
                        if name.is_empty() {
                            return false;
                        }
                        panel.update(cx, |this, cx| {
                            if let Some(profile) = this.active_profile_mut() {
                                profile.name = name;
                            }
                            this.save_active_and_reload_agent(cx);
                        });
                        true
                    }
                })
        });
    }

    fn open_rename_workspace_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let ws_idx = self.workspace_idx;
        let Some(current_name) = self
            .active_profile()
            .and_then(|p| p.workspaces.get(ws_idx))
            .map(|w| w.name.clone())
        else {
            return;
        };
        let input = cx.new(|cx| {
            let mut state = InputState::new(window, cx).placeholder("Workspace name…");
            state.set_value(current_name, window, cx);
            state
        });
        let panel = cx.entity();
        window.open_dialog(cx, move |dialog, window, cx| {
            input.update(cx, |state, cx| state.focus(window, cx));
            dialog
                .w(px(400.))
                .title("Rename Workspace")
                .child(
                    v_flex().gap_2().child(control_input(&input)).child(
                        div()
                            .text_caption()
                            .text_color(theme::palette(cx).text_muted)
                            .child("Renames the currently selected workspace page."),
                    ),
                )
                .footer(save_cancel_footer())
                .on_ok({
                    let input = input.clone();
                    let panel = panel.clone();
                    move |_, _, cx| {
                        let name = input.read(cx).value().trim().to_string();
                        if name.is_empty() {
                            return false;
                        }
                        panel.update(cx, |this, cx| {
                            if let Some(profile) = this.active_profile_mut()
                                && let Some(ws) = profile.workspaces.get_mut(ws_idx)
                            {
                                ws.name = name;
                            }
                            this.save_active_and_reload_agent(cx);
                        });
                        true
                    }
                })
        });
    }

    fn prompt_import_lp5(cx: &mut Context<Self>) {
        let rx = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Import Loupedeck .lp5 Profile".into()),
        });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = rx.await else {
                return;
            };
            let Some(path) = paths.into_iter().next() else {
                return;
            };
            let path_str = path.to_string_lossy().to_string();
            let _ = this.update(cx, |panel, cx| {
                if let Some(state) = AppState::try_read(cx) {
                    state.console_import_lp5(path_str.clone());
                }
                panel.reload_local_profiles();
                panel.status_notice = Some(format!(
                    "Importing {}…",
                    path.file_name()
                        .and_then(|n| n.to_str())
                        .unwrap_or("profile.lp5")
                ));
                cx.notify();
            });
        })
        .detach();
    }

    fn add_workspace(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let next_idx = if let Some(profile) = self.active_profile_mut() {
            let n = profile.workspaces.len() + 1;
            profile.workspaces.push(WorkspaceDef {
                name: format!("Workspace {n}"),
                ..Default::default()
            });
            Some(profile.workspaces.len() - 1)
        } else {
            None
        };
        if let Some(idx) = next_idx {
            self.workspace_idx = idx;
            self.save_active_and_reload_agent(cx);
            self.sync_label_input_from_selection(window, cx);
        }
    }

    fn delete_current_workspace(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let ws_idx = self.workspace_idx;
        let removed = if let Some(profile) = self.active_profile_mut()
            && profile.workspaces.len() > 1
            && ws_idx < profile.workspaces.len()
        {
            profile.workspaces.remove(ws_idx);
            if profile.home_workspace >= profile.workspaces.len() {
                profile.home_workspace = 0;
            }
            true
        } else {
            false
        };
        if removed {
            self.workspace_idx = self.workspace_idx.saturating_sub(1);
            self.save_active_and_reload_agent(cx);
            self.sync_label_input_from_selection(window, cx);
        }
    }

    fn set_home_workspace(&mut self, cx: &mut Context<Self>) {
        let ws_idx = self.workspace_idx;
        if let Some(profile) = self.active_profile_mut() {
            profile.home_workspace = ws_idx;
        }
        self.save_active_and_reload_agent(cx);
    }

    fn sync_from_live_agent(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.label_sync_needed {
            self.sync_label_input_from_selection(window, cx);
        }
        let live = AppState::try_read(cx).and_then(|s| s.consoles().first().cloned());
        let Some(console) = live else {
            return;
        };
        if let Some(ref pid) = console.profile_id
            && !self.profiles.iter().any(|p| p.id == *pid)
        {
            self.reload_local_profiles();
        }
        if self.active_profile_id.is_none()
            && let Some(pid) = console.profile_id.clone()
        {
            self.active_profile_id = Some(pid);
            self.workspace_idx = console.workspace;
            self.sync_label_input_from_selection(window, cx);
        }
        if console.input_seq > self.last_seen_input_seq {
            self.last_seen_input_seq = console.input_seq;
            if let Some(ref ev) = console.last_input {
                match ev.kind.as_str() {
                    "cell" if ev.index < 12 => {
                        self.selected = SelectedControl::Cell(ev.index);
                        self.sync_label_input_from_selection(window, cx);
                    }
                    "knob" if ev.index < 6 => {
                        self.selected = SelectedControl::Knob(ev.index);
                        self.sync_label_input_from_selection(window, cx);
                    }
                    "wheel" => {
                        self.selected = SelectedControl::Wheel;
                        self.sync_label_input_from_selection(window, cx);
                    }
                    "button" => {
                        if let Ok(code) = u8::try_from(ev.index) {
                            self.selected = SelectedControl::Button(code);
                            self.sync_label_input_from_selection(window, cx);
                        }
                    }
                    "page" => {
                        self.workspace_idx = ev.index;
                        self.sync_label_input_from_selection(window, cx);
                    }
                    _ => {}
                }
            }
        }
    }
}

impl Render for ConsolePanel {
    #[expect(
        clippy::too_many_lines,
        reason = "renders the top scope bar, center CT mockup canvas, and right inspector together"
    )]
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.sync_from_live_agent(window, cx);
        let pal = theme::palette(cx);
        let accent = theme::accent();
        let live_console = AppState::try_read(cx).and_then(|s| s.consoles().first().cloned());
        let connected = live_console.as_ref().is_some_and(|c| c.connected);
        let serial = live_console
            .as_ref()
            .map_or_else(|| "loupedeck-ct-local".into(), |c| c.serial.clone());
        let pinned = live_console.as_ref().is_some_and(|c| c.pinned);
        let last_input = live_console.as_ref().and_then(|c| c.last_input.clone());

        let active_profile = self.active_profile().cloned();
        let ws_count = active_profile
            .as_ref()
            .map_or(1, |p| p.workspaces.len().max(1));
        let ws_idx = self.workspace_idx.min(ws_count - 1);
        let ws = active_profile
            .as_ref()
            .and_then(|p| p.workspaces.get(ws_idx))
            .cloned()
            .unwrap_or_default();
        let home_ws = active_profile.as_ref().map_or(0, |p| p.home_workspace);
        let workspace_tabs = active_profile
            .as_ref()
            .map(|p| p.workspaces.clone())
            .unwrap_or_default();

        // Top Profile & Workspace Scope Bar
        let profile_row = h_flex()
            .w_full()
            .flex_wrap()
            .items_center()
            .justify_between()
            .gap_2()
            .child(
                h_flex()
                    .flex_wrap()
                    .items_center()
                    .gap_1p5()
                    .child(
                        div()
                            .text_caption()
                            .text_color(pal.text_muted)
                            .mr_1()
                            .child("Profiles"),
                    )
                    .children(self.profiles.iter().enumerate().map(|(i, p)| {
                        let is_active = self.active_profile_id.as_deref() == Some(p.id.as_str());
                        let pid = p.id.clone();
                        let ser = serial.clone();
                        div()
                            .id(("ct-profile-pill", i))
                            .h(px(theme::CONTROL_H))
                            .px_2p5()
                            .rounded(pal.control_radius)
                            .cursor_pointer()
                            .flex()
                            .items_center()
                            .text_caption()
                            .text_color(pal.text_primary)
                            .border_1()
                            .border_color(if is_active { accent } else { pal.border })
                            .bg(if is_active {
                                theme::accent_tint()
                            } else {
                                pal.control
                            })
                            .pressable_fill(is_active, pal)
                            .focus_visible(move |s| s.focus_ring(pal))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.active_profile_id = Some(pid.clone());
                                this.workspace_idx = 0;
                                if let Some(state) = AppState::try_read(cx) {
                                    state.console_pin_profile(ser.clone(), Some(pid.clone()));
                                }
                                this.sync_label_input_from_selection(window, cx);
                                cx.notify();
                            }))
                            .child(p.name.clone())
                    }))
                    .child(
                        control_button("ct-new-profile")
                            .outline()
                            .label("+ New Profile")
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.open_new_profile_dialog(window, cx);
                            })),
                    )
                    .when(active_profile.is_some(), |row| {
                        row.child(
                            control_button("ct-rename-profile")
                                .ghost()
                                .label("Rename Profile")
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.open_rename_profile_dialog(window, cx);
                                })),
                        )
                    }),
            )
            .child(
                h_flex()
                    .flex_wrap()
                    .items_center()
                    .gap_1p5()
                    .child({
                        let ser = serial.clone();
                        let active_pid = self.active_profile_id.clone();
                        control_button("ct-follow-apps")
                            .outline()
                            .selected(pinned)
                            .selected_segment(pinned, cx)
                            .label(if pinned { "Pinned" } else { "Follow Apps" })
                            .on_click(cx.listener(move |_, _, _, cx| {
                                if let Some(state) = AppState::try_read(cx) {
                                    let target = if pinned { None } else { active_pid.clone() };
                                    state.console_pin_profile(ser.clone(), target);
                                }
                            }))
                    })
                    .child(
                        control_button("ct-import-lp5")
                            .outline()
                            .label("Import .lp5…")
                            .on_click(cx.listener(|_, _, _, cx| {
                                Self::prompt_import_lp5(cx);
                            })),
                    ),
            );

        let workspace_row = h_flex()
            .w_full()
            .flex_wrap()
            .items_center()
            .justify_between()
            .gap_2()
            .child(
                h_flex()
                    .flex_wrap()
                    .items_center()
                    .gap_1p5()
                    .child(
                        div()
                            .text_caption()
                            .text_color(pal.text_muted)
                            .mr_1()
                            .child("Workspaces"),
                    )
                    .children(workspace_tabs.iter().enumerate().map(|(i, w)| {
                        let active = i == ws_idx;
                        let star = if i == home_ws { "★ " } else { "" };
                        control_button(("ct-ws-tab", i))
                            .outline()
                            .selected(active)
                            .selected_segment(active, cx)
                            .label(format!("{star}{}", w.name))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.select_workspace(i, window, cx);
                            }))
                    }))
                    .child(
                        control_button("ct-ws-add")
                            .outline()
                            .label("+ Workspace")
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.add_workspace(window, cx);
                            })),
                    ),
            )
            .child(
                h_flex()
                    .flex_wrap()
                    .items_center()
                    .gap_1p5()
                    .child(
                        control_button("ct-ws-rename")
                            .ghost()
                            .label("Rename WS")
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.open_rename_workspace_dialog(window, cx);
                            })),
                    )
                    .child(
                        control_button("ct-ws-home")
                            .outline()
                            .label("★ Home")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.set_home_workspace(cx);
                            })),
                    )
                    .child(
                        control_button("ct-swap-mode")
                            .outline()
                            .selected(self.swap_mode)
                            .selected_segment(self.swap_mode, cx)
                            .label(if self.swap_mode {
                                "Cancel Swap"
                            } else {
                                "Swap Tiles"
                            })
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.swap_mode = !this.swap_mode;
                                this.swap_source_cell = None;
                                cx.notify();
                            })),
                    )
                    .when(workspace_tabs.len() > 1, |row| {
                        row.child(
                            control_button("ct-ws-del")
                                .ghost()
                                .label("Delete WS")
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.delete_current_workspace(window, cx);
                                })),
                        )
                    }),
            );

        let scope_bar = v_flex()
            .w_full()
            .flex_shrink_0()
            .px_4()
            .py_3()
            .gap_2()
            .bg(pal.panel)
            .border_b_1()
            .border_color(pal.border)
            .child(profile_row)
            .child(workspace_row);

        // Center Stage: Top Scope Bar + Scrollable Loupedeck CT Mockup + Status Footer
        let center_column = v_flex()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .h_full()
            .child(scope_bar)
            .child(
                v_flex()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .overflow_y_scrollbar()
                    .p_4()
                    .gap_4()
                    .items_center()
                    // Realistic Loupedeck CT hardware mockup
                    .child(mockup::render_ct_mockup(
                        &self.store,
                        active_profile.as_ref(),
                        &ws,
                        ws_idx,
                        ws_count,
                        self.selected,
                        self.swap_source_cell,
                        last_input.as_ref(),
                        connected,
                        cx,
                    ))
                    // Status / Live input footer
                    .child(
                        h_flex()
                            .w_full()
                            .max_w(px(690.))
                            .items_center()
                            .justify_between()
                            .gap_3()
                            .px_3()
                            .py_2()
                            .rounded(pal.control_radius)
                            .bg(pal.panel)
                            .border_1()
                            .border_color(pal.border)
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .text_xs()
                                    .text_color(pal.text_muted)
                                    .child(match last_input {
                                        Some(ref ev) => format!(
                                            "Live hardware input: {} #{} ({})",
                                            ev.kind,
                                            ev.index + 1,
                                            ev.how
                                        ),
                                        None => "Click or drag tiles on the CT mockup — or press any control on hardware.".to_string(),
                                    }),
                            )
                            .when_some(self.status_notice.clone(), |row, msg| {
                                row.child(
                                    div()
                                        .flex_shrink_0()
                                        .text_xs()
                                        .text_color(accent)
                                        .child(msg),
                                )
                            }),
                    ),
            );

        // Right Inspector
        let right_inspector = inspector::render_inspector(
            self,
            &self.store,
            active_profile.as_ref(),
            &ws,
            pal,
            cx,
        );

        // Spacious 2-column layout (Center Canvas + Right Inspector) matching MouseModelView
        h_flex()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .size_full()
            .items_stretch()
            .bg(pal.page)
            .child(center_column)
            .child(right_inspector)
    }
}

/// Companion panel rendered inside `DetailTab::ConsoleHardware` ("Hardware & Bridges").
pub struct ConsoleHardwarePanel {
    console_panel: Entity<ConsolePanel>,
    brightness_slider: CommitSlider<u8>,
    #[expect(dead_code, reason = "held to keep the AppState subscription alive")]
    state_obs: Subscription,
    #[expect(dead_code, reason = "held to keep the ConsolePanel observation alive")]
    panel_obs: Subscription,
}

impl ConsoleHardwarePanel {
    /// Construct the Hardware & Bridges settings view for the active console.
    pub fn new(console_panel: Entity<ConsolePanel>, cx: &mut Context<Self>) -> Self {
        let initial_brightness = AppState::try_read(cx)
            .and_then(|s| s.consoles().first().map(|c| c.brightness))
            .unwrap_or(80)
            .clamp(10, 100);

        let brightness_slider = CommitSlider::new(
            SliderRange::new(10u8, 100u8).step(1.),
            initial_brightness,
            cx,
            |_this, percent, cx| {
                if let Some(state) = AppState::try_read(cx)
                    && let Some(serial) = state.consoles().first().map(|c| c.serial.clone())
                {
                    state.console_set_brightness(serial, percent);
                }
            },
        );

        let state_obs = AppState::repaint_on(cx, |event| {
            matches!(
                event,
                StateEvent::InventoryChanged | StateEvent::AgentChanged
            )
        });
        let panel_obs = cx.observe(&console_panel, |_, _, cx| cx.notify());

        Self {
            console_panel,
            brightness_slider,
            state_obs,
            panel_obs,
        }
    }
}

impl Render for ConsoleHardwarePanel {
    #[expect(
        clippy::too_many_lines,
        reason = "renders the console hardware card and live local bridge cards together"
    )]
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let pal = theme::palette(cx);
        let live_console = AppState::try_read(cx).and_then(|s| s.consoles().first().cloned());
        let connected = live_console.as_ref().is_some_and(|c| c.connected);
        let serial = live_console
            .as_ref()
            .map_or_else(|| "loupedeck-ct-local".into(), |c| c.serial.clone());
        let committed_brightness = live_console
            .as_ref()
            .map_or(80, |c| c.brightness)
            .clamp(10, 100);
        self.brightness_slider.sync(committed_brightness, window, cx);
        let shown_brightness = self.brightness_slider.shown(committed_brightness);
        let keys_live = live_console.as_ref().is_none_or(|c| c.keys_live);
        let haptics_enabled = self.console_panel.read(cx).active_profile_haptics();
        let needs_you = live_console.as_ref().map_or(0, |c| c.prismfield_needs_you);

        let bridges: Vec<ConsoleBridgeSnapshot> = live_console
            .as_ref()
            .map(|c| c.bridges.clone())
            .filter(|b| !b.is_empty())
            .unwrap_or_else(default_bridge_placeholders);

        let hardware_card = PanelCard::new(
            "Console Hardware",
            Icon::empty().path("action-icons/usb.svg"),
            v_flex()
                .gap_4()
                // Continuous 10-100% brightness slider well
                .child(
                    div()
                        .rounded(pal.control_radius)
                        .border_1()
                        .border_color(pal.border)
                        .bg(pal.muted)
                        .p_3()
                        .child(
                            SliderRow::new(
                                "Display Brightness",
                                Slider::new(self.brightness_slider.slider()).horizontal(),
                            )
                            .value(format!("{shown_brightness}%"), ["10%", "100%"])
                            .hint(h_flex().justify_between().child("10%").child("100%")),
                        ),
                )
                // Keys Live toggle
                .child(toggle_row(
                    "ct-hw-keys-live-row",
                    pal,
                    "Keys Live".into(),
                    "Send keystrokes and macros to foreground apps. Turn off for edit-only mode."
                        .into(),
                    Toggle::new("ct-hw-keys-live")
                        .selected(keys_live)
                        .on_change({
                            let ser = serial.clone();
                            move |enabled, _window, cx| {
                                if let Some(state) = AppState::try_read(cx) {
                                    state.console_set_keys_live(ser.clone(), *enabled);
                                }
                            }
                        }),
                ))
                // Haptics toggle
                .child(toggle_row(
                    "ct-hw-haptics-row",
                    pal,
                    "Haptics".into(),
                    "Play tactile feedback on touch cells, dials, and buttons for the active profile."
                        .into(),
                    Toggle::new("ct-hw-haptics")
                        .selected(haptics_enabled)
                        .on_change({
                            let panel = self.console_panel.clone();
                            move |enabled, _window, cx| {
                                panel.update(cx, |p, cx| {
                                    p.set_active_profile_haptics(*enabled, cx);
                                });
                            }
                        }),
                ))
                // Test Haptic button row
                .child(
                    h_flex()
                        .items_center()
                        .justify_between()
                        .gap_4()
                        .pt_2()
                        .border_t_1()
                        .border_color(pal.border)
                        .child(
                            v_flex()
                                .flex_1()
                                .min_w_0()
                                .child(
                                    div()
                                        .text_body()
                                        .text_color(pal.text_primary)
                                        .child("Haptic Motor"),
                                )
                                .child(
                                    div()
                                        .text_caption()
                                        .text_color(pal.text_muted)
                                        .child(if connected {
                                            "Send a short verification pulse to the Loupedeck CT."
                                        } else {
                                            "Connect the Loupedeck CT to test the haptic motor."
                                        }),
                                ),
                        )
                        .child(
                            control_button("ct-hw-test-haptic")
                                .outline()
                                .label("Test Haptic")
                                .on_click({
                                    let ser = serial.clone();
                                    cx.listener(move |_, _, _, cx| {
                                        if let Some(state) = AppState::try_read(cx) {
                                            state.console_trigger_haptic(ser.clone(), 0x01);
                                        }
                                    })
                                }),
                        ),
                ),
        );

        let bridges_card = PanelCard::new(
            "Local Bridges",
            Icon::empty().path("action-icons/bolt.svg"),
            v_flex()
                .gap_3()
                .child(
                    div()
                        .text_caption()
                        .text_color(pal.text_muted)
                        .child(
                            "Live localhost TCP bridges allow the Loupedeck CT to control creative apps directly without keystroke conflicts.",
                        ),
                )
                .children(bridges.into_iter().enumerate().map(|(i, b)| {
                    let is_prismfield = b.app.eq_ignore_ascii_case("prismfield");
                    let status_color = if b.connected {
                        theme::STATUS_CONNECTED
                    } else {
                        theme::STATUS_OFFLINE
                    };
                    let status_label = if b.connected { "Connected" } else { "Offline" };
                    let state_summary = if b.state.is_empty() {
                        None
                    } else {
                        Some(
                            b.state
                                .iter()
                                .map(|(k, v)| format!("{k}: {v}"))
                                .collect::<Vec<_>>()
                                .join(" · "),
                        )
                    };

                    h_flex()
                        .id(("ct-hw-bridge-card", i))
                        .w_full()
                        .items_center()
                        .justify_between()
                        .gap_3()
                        .px_3()
                        .py_2p5()
                        .rounded(pal.control_radius)
                        .border_1()
                        .border_color(pal.border)
                        .bg(pal.page)
                        .child(
                            v_flex()
                                .flex_1()
                                .min_w_0()
                                .gap_0p5()
                                .child(
                                    h_flex()
                                        .items_center()
                                        .gap_2()
                                        .child(
                                            div()
                                                .text_body()
                                                .text_color(pal.text_primary)
                                                .child(b.app.clone()),
                                        )
                                        .child(
                                            div()
                                                .text_caption()
                                                .text_color(pal.text_muted)
                                                .child(format!(":{}", b.port)),
                                        ),
                                )
                                .when_some(state_summary, |col, summary| {
                                    col.child(
                                        div()
                                            .text_caption()
                                            .text_color(pal.text_muted)
                                            .truncate()
                                            .child(summary),
                                    )
                                }),
                        )
                        .child(
                            h_flex()
                                .items_center()
                                .gap_2()
                                .flex_shrink_0()
                                .when(is_prismfield && needs_you > 0, |row| {
                                    row.child(
                                        div()
                                            .px_2()
                                            .py_0p5()
                                            .rounded(pal.control_radius)
                                            .border_1()
                                            .border_color(rgb(theme::STATUS_CONNECTING))
                                            .bg(pal.control)
                                            .text_caption()
                                            .text_color(pal.text_primary)
                                            .child(format!("{needs_you} Needs You")),
                                    )
                                })
                                .child(
                                    h_flex()
                                        .items_center()
                                        .gap_1p5()
                                        .text_caption()
                                        .text_color(pal.text_muted)
                                        .child(div().size_2().rounded_full().bg(rgb(status_color)))
                                        .child(status_label),
                                ),
                        )
                })),
        );

        v_flex()
            .w_full()
            .gap_4()
            .child(hardware_card)
            .child(bridges_card)
    }
}

fn default_bridge_placeholders() -> Vec<ConsoleBridgeSnapshot> {
    vec![
        ConsoleBridgeSnapshot {
            app: "Blender".into(),
            port: 47710,
            connected: false,
            state: std::collections::BTreeMap::new(),
        },
        ConsoleBridgeSnapshot {
            app: "Unreal".into(),
            port: 47711,
            connected: false,
            state: std::collections::BTreeMap::new(),
        },
        ConsoleBridgeSnapshot {
            app: "Prismfield".into(),
            port: 47712,
            connected: false,
            state: std::collections::BTreeMap::new(),
        },
    ]
}

fn active_console_serial(cx: &mut Context<ConsolePanel>) -> Option<String> {
    AppState::try_read(cx)
        .and_then(|s| s.consoles().first().map(|c| c.serial.clone()))
}

fn default_profiles_dir() -> PathBuf {
    let home = std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map_or_else(|| PathBuf::from("."), PathBuf::from);
    home.join(".config")
        .join("openlogi")
        .join("console")
        .join("profiles")
}
