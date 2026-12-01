//! Curated action, bridge, button, and color catalogs for the Loupedeck CT Studio editor.

/// Standard CT Studio background color swatches for the Face Designer.
pub(super) const BG_SWATCHES: &[(&str, u32)] = &[
    ("#161b26", 0x0016_1b26),
    ("#1d3557", 0x001d_3557),
    ("#1b4332", 0x001b_4332),
    ("#3c1642", 0x003c_1642),
    ("#4a1c1c", 0x004a_1c1c),
    ("#4a3410", 0x004a_3410),
    ("#0f4c5c", 0x000f_4c5c),
    ("#2b2d42", 0x002b_2d42),
    ("#000000", 0x0000_0000),
];

/// Standard CT Studio foreground / icon color swatches.
pub(super) const FG_SWATCHES: &[(&str, u32)] = &[
    ("#f0f5ff", 0x00f0_f5ff),
    ("#4f9dff", 0x004f_9dff),
    ("#34d399", 0x0034_d399),
    ("#fbbf24", 0x00fb_bf24),
    ("#f87171", 0x00f8_7171),
    ("#c084fc", 0x00c0_84fc),
    ("#38bdf8", 0x0038_bdf8),
];

/// The 12 physical round buttons on the Loupedeck CT (`(control_byte, glyph, name)`).
pub(super) const LEFT_ROUND_BUTTONS: &[(u8, &str, &str)] = &[
    (0x00, "⌂", "Home"),
    (0x0f, "↶", "Undo"),
    (0x10, "⌨", "Keyboard"),
    (0x11, "⏎", "Enter"),
    (0x12, "Save", "Save"),
    (0x13, "Fn", "Left Fn"),
];

pub(super) const RIGHT_ROUND_BUTTONS: &[(u8, &str, &str)] = &[
    (0x14, "↑", "Up"),
    (0x15, "←", "Left"),
    (0x16, "Fn", "Right Fn"),
    (0x17, "↓", "Down"),
    (0x18, "→", "Right"),
    (0x19, "•", "Circle"),
];

/// Cross-device OpenLogi actions available directly inside the CT action editor.
pub(super) const OPENLOGI_ACTIONS: &[(&str, &str)] = &[
    ("show_actions_ring", "Actions Ring"),
    ("cycle_dpi", "Cycle Mouse DPI"),
    ("toggle_smartshift", "Toggle SmartShift"),
    ("easy_switch_1", "Easy-Switch Ch 1"),
    ("easy_switch_2", "Easy-Switch Ch 2"),
    ("easy_switch_3", "Easy-Switch Ch 3"),
    ("play_pause", "Play / Pause"),
    ("mute", "Mute Audio"),
    ("volume_up", "Volume Up"),
    ("volume_down", "Volume Down"),
];

/// Curated direct TCP bridge actions matching CT Studio's `app.js` catalog.
pub(super) const BRIDGE_ACTIONS: &[(&str, &str, &str)] = &[
    ("prismfield", "focus_prismfield", "Focus"),
    ("prismfield", "next_approval", "Next Approval"),
    ("prismfield", "approve", "Approve"),
    ("prismfield", "reject", "Reject"),
    ("blender", "toggle_play", "Play / Pause"),
    ("blender", "toggle_snap", "Toggle Snap"),
    ("blender", "frame_selected", "Frame Selected"),
    ("blender", "save", "Save File"),
    ("unrealeditor", "pie_toggle", "Play in Editor"),
    ("unrealeditor", "save_all", "Save All"),
    ("unrealeditor", "build_lighting", "Build Lighting"),
    ("unrealeditor", "focus_selected", "Focus Selected"),
    ("prismforge", "focus_prismforge", "Focus Window"),
    ("prismforge", "toggle_mode", "Build / Animate"),
    ("prismforge", "play_pause", "Play / Pause"),
    ("prismforge", "prev_frame", "Previous Frame"),
    ("prismforge", "next_frame", "Next Frame"),
    ("prismforge", "one_click_rig", "One-Click Rig"),
    ("prismforge", "export", "Open Export"),
    ("prismforge", "toggle_lighting_25d", "2.5D Lighting"),
    ("prismforge", "toggle_puppet_25d", "2.5D Puppet"),
];

/// Display sections for grouping [`BRIDGE_ACTIONS`] in the App Bridges tab.
pub(super) const BRIDGE_APP_GROUPS: &[(&str, &str)] = &[
    ("prismforge", "PrismForge"),
    ("prismfield", "Prismfield"),
    ("blender", "Blender"),
    ("unrealeditor", "Unreal Editor"),
];

/// Segmented category tabs for the Inspector's "Add Action" card.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum ActionCategory {
    #[default]
    Shortcut,
    OpenLogi,
    Bridges,
}

impl ActionCategory {
    pub(super) const ALL: [Self; 3] = [Self::Shortcut, Self::OpenLogi, Self::Bridges];

    pub(super) const fn label(self) -> &'static str {
        match self {
            Self::Shortcut => "Shortcut / Macro",
            Self::OpenLogi => "OpenLogi",
            Self::Bridges => "App Bridges",
        }
    }
}

/// Format a kebab-case Lucide icon name (e.g. `"layout-grid"`) into a compact display label.
pub(super) fn icon_display_label(name: &str) -> String {
    name.split('-')
        .filter(|part| !part.is_empty())
        .map(|part| {
            let mut chars = part.chars();
            match chars.next() {
                Some(first) => {
                    let mut s = first.to_uppercase().to_string();
                    s.push_str(chars.as_str());
                    s
                }
                None => String::new(),
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// Case-insensitive substring match against both the raw Lucide name and formatted label.
pub(super) fn icon_matches_query(name: &str, query: &str) -> bool {
    let q = query.trim().to_ascii_lowercase();
    if q.is_empty() {
        return true;
    }
    name.to_ascii_lowercase().contains(&q)
        || icon_display_label(name).to_ascii_lowercase().contains(&q)
}

/// Human-readable one-line summary of a [`openlogi_console::profile::ConsoleStep`].
pub(super) fn summarize_step(step: &openlogi_console::profile::ConsoleStep) -> String {
    use openlogi_console::profile::ConsoleStep;
    match step {
        ConsoleStep::Key {
            ctrl,
            alt,
            shift,
            meta,
            label,
            ..
        } => {
            let mut parts: Vec<&str> = Vec::new();
            if *meta {
                parts.push("Cmd");
            }
            if *ctrl {
                parts.push("Ctrl");
            }
            if *alt {
                parts.push("Alt");
            }
            if *shift {
                parts.push("Shift");
            }
            if !label.is_empty() {
                parts.push(label.as_str());
            }
            format!("Key: {}", parts.join("+"))
        }
        ConsoleStep::Text { text } => format!("Text: \"{text}\""),
        ConsoleStep::Delay { ms } => format!("Delay: {ms} ms"),
        ConsoleStep::Scroll { notches } => {
            if *notches < 0 {
                format!("Scroll Up ({})", notches.abs())
            } else {
                format!("Scroll Down ({notches})")
            }
        }
        ConsoleStep::Launch { target } => format!("Launch: {target}"),
        ConsoleStep::Workspace { target } => format!("Workspace -> {target}"),
        ConsoleStep::Profile { name } => format!("Profile -> {name}"),
        ConsoleStep::Bridge { app, op, .. } => format!("Bridge: {app}.{op}"),
        ConsoleStep::OpenLogi { action, param } => match param {
            Some(p) => format!("OpenLogi: {action} ({p})"),
            None => format!("OpenLogi: {action}"),
        },
        ConsoleStep::Unsupported { what } => format!("Unsupported: {what}"),
    }
}
