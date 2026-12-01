//! `openlogi console` — inspect and control Loupedeck / creative consoles and app bridges.

use anyhow::{Result, anyhow};
use clap::{Args, Subcommand};
use tarpc::context;

use crate::agent;

#[derive(Debug, Subcommand)]
pub enum ConsoleCmd {
    /// Show attached consoles, active profile/workspace, and localhost bridge health.
    Status,
    /// Pin a console profile by ID/name, or pass `auto` to follow the foreground app.
    Profile(ProfileArgs),
    /// Switch the active workspace index on the console.
    Workspace(WorkspaceArgs),
    /// Set console display backlight brightness (0-100).
    Brightness(BrightnessArgs),
    /// Trigger a haptic vibration waveform byte (e.g. `1` = Short, `10` = Medium).
    Haptic(HapticArgs),
    /// Import a `.lp5` profile archive into OpenLogi's console profile store.
    Import(ImportArgs),
    /// Send a JSON-line operation to a localhost app bridge (blender, unrealeditor, prismfield).
    Bridge(BridgeArgs),
}

#[derive(Debug, Args)]
pub struct ProfileArgs {
    /// Profile ID/name, or `auto` to unpin and follow foreground apps.
    pub target: String,
    #[arg(long, default_value = "loupedeck-ct-local")]
    pub serial: String,
}

#[derive(Debug, Args)]
pub struct WorkspaceArgs {
    /// Zero-based workspace index.
    pub index: usize,
    #[arg(long, default_value = "loupedeck-ct-local")]
    pub serial: String,
}

#[derive(Debug, Args)]
pub struct BrightnessArgs {
    /// Brightness percentage (0-100).
    #[arg(value_parser = clap::value_parser!(u8).range(0..=100))]
    pub percent: u8,
    #[arg(long, default_value = "loupedeck-ct-local")]
    pub serial: String,
}

#[derive(Debug, Args)]
pub struct HapticArgs {
    /// Loupedeck vibration waveform byte (default `1` = Short).
    #[arg(default_value_t = 0x01)]
    pub waveform: u8,
    #[arg(long, default_value = "loupedeck-ct-local")]
    pub serial: String,
}

#[derive(Debug, Args)]
pub struct ImportArgs {
    /// Path to a `.lp5` Loupedeck profile archive.
    pub path: String,
}

#[derive(Debug, Args)]
pub struct BridgeArgs {
    /// Bridge app name (`blender`, `unrealeditor`, `prismfield`).
    pub app: String,
    /// Operation name (e.g. `focus_prismfield`, `toggle`, `adjust`).
    pub op: String,
    /// Optional JSON arguments object.
    #[arg(long, default_value = "{}")]
    pub args: String,
}

impl ConsoleCmd {
    pub async fn run(self) -> Result<()> {
        match self {
            Self::Status => status().await,
            Self::Profile(args) => {
                let client = agent::connect().await?;
                let target = if args.target.eq_ignore_ascii_case("auto") {
                    None
                } else {
                    Some(args.target)
                };
                agent::call(client.console_pin_profile(context::current(), args.serial, target))
                    .await
                    .map_err(|e| anyhow!("agent call failed: {e:?}"))?
                    .map_err(|e| anyhow!("{e}"))?;
                println!("Console profile updated.");
                Ok(())
            }
            Self::Workspace(args) => {
                let client = agent::connect().await?;
                agent::call(client.console_set_workspace(
                    context::current(),
                    args.serial,
                    args.index,
                ))
                .await
                .map_err(|e| anyhow!("agent call failed: {e:?}"))?
                .map_err(|e| anyhow!("{e}"))?;
                println!("Console workspace set to {}.", args.index);
                Ok(())
            }
            Self::Brightness(args) => {
                let client = agent::connect().await?;
                agent::call(client.console_set_brightness(
                    context::current(),
                    args.serial,
                    args.percent,
                ))
                .await
                .map_err(|e| anyhow!("agent call failed: {e:?}"))?
                .map_err(|e| anyhow!("{e}"))?;
                println!("Console brightness set to {}%.", args.percent);
                Ok(())
            }
            Self::Haptic(args) => {
                let client = agent::connect().await?;
                agent::call(client.console_trigger_haptic(
                    context::current(),
                    args.serial,
                    args.waveform,
                ))
                .await
                .map_err(|e| anyhow!("agent call failed: {e:?}"))?
                .map_err(|e| anyhow!("{e}"))?;
                println!("Console haptic 0x{:02x} triggered.", args.waveform);
                Ok(())
            }
            Self::Import(args) => {
                let client = agent::connect().await?;
                let id = agent::call(client.console_import_lp5(context::current(), args.path))
                    .await
                    .map_err(|e| anyhow!("agent call failed: {e:?}"))?
                    .map_err(|e| anyhow!("{e}"))?;
                println!("Imported console profile '{id}'.");
                Ok(())
            }
            Self::Bridge(args) => {
                let client = agent::connect().await?;
                agent::call(client.console_invoke_bridge(
                    context::current(),
                    args.app.clone(),
                    args.op.clone(),
                    args.args,
                ))
                .await
                .map_err(|e| anyhow!("agent call failed: {e:?}"))?
                .map_err(|e| anyhow!("{e}"))?;
                println!("Sent bridge op '{}:{}'.", args.app, args.op);
                Ok(())
            }
        }
    }
}

async fn status() -> Result<()> {
    if let Ok(client) = agent::connect().await
        && let Ok(snap) = agent::call(client.snapshot(context::current())).await
    {
        if snap.consoles.is_empty() {
            println!("No creative consoles reported by agent.");
            return Ok(());
        }
        for c in &snap.consoles {
            println!(
                "{} [{}] — {} | profile: {} ({}) | workspace: {} ({}) | brightness: {}% | keys_live: {}",
                c.display_name,
                c.serial,
                if c.connected { "connected" } else { "offline" },
                if c.profile_name.is_empty() {
                    "(none)"
                } else {
                    &c.profile_name
                },
                if c.pinned { "pinned" } else { "auto" },
                c.workspace,
                if c.workspace_name.is_empty() {
                    "-"
                } else {
                    &c.workspace_name
                },
                c.brightness,
                c.keys_live
            );
            for b in &c.bridges {
                println!(
                    "  bridge {} (127.0.0.1:{}): {}",
                    b.app,
                    b.port,
                    if b.connected { "linked" } else { "offline" }
                );
            }
            if c.prismfield_needs_you > 0 {
                println!("  prismfield needs_you: {}", c.prismfield_needs_you);
            }
        }
        return Ok(());
    }

    // Direct serial fallback when agent is not running.
    let found = openlogi_console::serial::find_devices();
    if found.is_empty() {
        println!("Agent offline; no USB serial creative consoles detected.");
    } else {
        for dev in found {
            println!(
                "{} on {} (serial: {})",
                dev.model.display_name(),
                dev.port_name,
                dev.serial_number.as_deref().unwrap_or("unknown")
            );
        }
    }
    Ok(())
}
