//! A virtual display for each stream: an output of its own, at the viewer's size and rate, that
//! exists only while someone watches. The stream process makes it before it captures
//! ([`up`]) and removes it when the viewer leaves ([`down`]). What can make an output:
//!
//! - Hyprland: `hyprctl output create headless`, sized through `keyword` or, with a Lua config,
//!   `eval`.
//! - sway (and other wlroots compositors with its IPC): `swaymsg create_output`.
//!
//! GNOME, KDE, X11, Windows and macOS have no way for another program to add an output, so there
//! the real screen is streamed.

use anyhow::{Context as _, bail};
use mothr_core::VirtualDisplay;
use serde::{Deserialize, Serialize};
use std::path::Path;
use std::process::Command;

/// The name Mothr gives its output where it can choose one.
pub const OUTPUT: &str = "MOTHR-SCREEN";
const STATE_FILE: &str = "display.json";

/// A compositor Mothr can add outputs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Compositor {
    Hyprland,
    Sway,
}

impl Compositor {
    /// The one this process runs under, from its environment. Only in a Wayland session: a
    /// program on an X server inside it (a nested one) may still have the compositor's variables.
    pub fn current() -> Option<Self> {
        let set = |k: &str| std::env::var_os(k).is_some_and(|v| !v.is_empty());
        if !set("WAYLAND_DISPLAY") && !std::env::var("XDG_SESSION_TYPE").is_ok_and(|t| t == "wayland") {
            None
        } else if set("HYPRLAND_INSTANCE_SIGNATURE") {
            Some(Compositor::Hyprland)
        } else if set("SWAYSOCK") {
            Some(Compositor::Sway)
        } else {
            None
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Compositor::Hyprland => "Hyprland",
            Compositor::Sway => "sway",
        }
    }
}

/// Whether this computer can make a display for a viewer.
pub fn support() -> VirtualDisplay {
    if cfg!(windows) || cfg!(target_os = "macos") {
        let system = if cfg!(windows) { "Windows" } else { "macOS" };
        return VirtualDisplay::Unsupported { why: format!("{system} doesn't let Mothr add a display, so the real screen is streamed.") };
    }
    match Compositor::current() {
        Some(c) => VirtualDisplay::Supported { how: format!("a {} headless output", c.name()) },
        None => {
            let desktop = std::env::var("XDG_CURRENT_DESKTOP").unwrap_or_default();
            let what = if std::env::var_os("WAYLAND_DISPLAY").is_none() && std::env::var_os("DISPLAY").is_some() {
                "X11".to_string()
            } else if desktop.is_empty() {
                "this desktop".to_string()
            } else {
                desktop
            };
            VirtualDisplay::Unsupported { why: format!("Virtual displays work on Hyprland and sway; on {what} the real screen is streamed.") }
        }
    }
}

/// The names of the outputs that are on.
pub fn outputs(c: Compositor) -> anyhow::Result<Vec<String>> {
    let json = match c {
        Compositor::Hyprland => run("hyprctl", &["monitors", "-j"])?,
        Compositor::Sway => run("swaymsg", &["-t", "get_outputs", "-r"])?,
    };
    parse_outputs(&json)
}

fn parse_outputs(json: &str) -> anyhow::Result<Vec<String>> {
    let list: Vec<serde_json::Value> = serde_json::from_str(json).context("the compositor's list of outputs")?;
    Ok(list
        .iter()
        // sway lists outputs that are off too.
        .filter(|o| o.get("active").and_then(|a| a.as_bool()).unwrap_or(true))
        .filter_map(|o| o.get("name").and_then(|n| n.as_str()).map(str::to_string))
        .collect())
}

/// What `up` made, for `down` to remove.
#[derive(Debug, Serialize, Deserialize)]
struct Made {
    compositor: Compositor,
    output: String,
}

/// Make the output (before a stream), `width`×`height` at `fps`.
pub fn up(dir: &Path, width: u32, height: u32, fps: u32) -> anyhow::Result<String> {
    let Some(c) = Compositor::current() else { bail!("no compositor Mothr can add an output to") };
    // One left over from a stream that ended badly goes first.
    let _ = down(dir);
    let (width, height, fps) = (width.clamp(640, 7680), height.clamp(360, 4320), fps.clamp(24, 240));
    let output = match c {
        Compositor::Hyprland => {
            // One whose state file is gone (nothing else has this name).
            let _ = run("hyprctl", &["output", "remove", OUTPUT]);
            run("hyprctl", &["output", "create", "headless", OUTPUT])?;
            // `keyword` with a hyprland.conf; a hyprland.lua takes only `eval`.
            let sized = run("hyprctl", &["keyword", "monitor", &format!("{OUTPUT},{width}x{height}@{fps},auto,1")]).or_else(|_| run("hyprctl", &["eval", &hyprland_lua(width, height, fps)]));
            if let Err(e) = sized {
                let _ = run("hyprctl", &["output", "remove", OUTPUT]);
                return Err(e);
            }
            OUTPUT.to_string()
        }
        Compositor::Sway => {
            let before = outputs(c)?;
            run("swaymsg", &["create_output"])?;
            let after = outputs(c)?;
            let made = after.into_iter().find(|o| !before.contains(o)).context("sway made no new output")?;
            if let Err(e) = run("swaymsg", &["output", &made, "mode", &format!("{width}x{height}@{fps}Hz")]) {
                let _ = run("swaymsg", &["output", &made, "unplug"]);
                return Err(e);
            }
            made
        }
    };
    std::fs::create_dir_all(dir)?;
    std::fs::write(dir.join(STATE_FILE), serde_json::to_vec(&Made { compositor: c, output: output.clone() })?)?;
    Ok(output)
}

/// Hyprland's Lua for the output's size and rate.
fn hyprland_lua(width: u32, height: u32, fps: u32) -> String {
    format!(r#"hl.monitor({{ output = "{OUTPUT}", mode = "{width}x{height}@{fps}", position = "auto", scale = 1 }})"#)
}

/// Remove the output `up` made (after a stream).
pub fn down(dir: &Path) -> anyhow::Result<()> {
    let path = dir.join(STATE_FILE);
    let Ok(bytes) = std::fs::read(&path) else { return Ok(()) };
    let made: Made = serde_json::from_slice(&bytes)?;
    match made.compositor {
        Compositor::Hyprland => run("hyprctl", &["output", "remove", &made.output])?,
        Compositor::Sway => run("swaymsg", &["output", &made.output, "unplug"])?,
    };
    let _ = std::fs::remove_file(path);
    Ok(())
}

fn run(program: &str, args: &[&str]) -> anyhow::Result<String> {
    let mut cmd = Command::new(program);
    mothr_core::process::no_window(&mut cmd);
    let out = cmd.args(args).output().with_context(|| format!("couldn't run {program}"))?;
    let text = String::from_utf8_lossy(&out.stdout).to_string();
    // hyprctl answers "ok" or an error on stdout, with status 0 either way.
    if !out.status.success() || (program == "hyprctl" && args.first() != Some(&"monitors") && !text.trim().eq_ignore_ascii_case("ok") && !text.trim().is_empty()) {
        let err = String::from_utf8_lossy(&out.stderr);
        bail!("{program} {}: {}", args.join(" "), if err.trim().is_empty() { text.trim() } else { err.trim() });
    }
    Ok(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn outputs_skip_the_ones_that_are_off() {
        let sway = r#"[{"name":"eDP-1","active":true},{"name":"HDMI-A-1","active":false},{"name":"HEADLESS-1","active":true}]"#;
        assert_eq!(parse_outputs(sway).unwrap(), ["eDP-1", "HEADLESS-1"]);
        let hypr = r#"[{"id":0,"name":"DP-1"},{"id":1,"name":"DP-2"}]"#;
        assert_eq!(parse_outputs(hypr).unwrap(), ["DP-1", "DP-2"]);
    }

    #[test]
    fn hyprlands_lua_sets_the_mode() {
        assert_eq!(hyprland_lua(2560, 1440, 120), r#"hl.monitor({ output = "MOTHR-SCREEN", mode = "2560x1440@120", position = "auto", scale = 1 })"#);
    }

    #[test]
    fn down_without_up_does_nothing() {
        let dir = tempfile::tempdir().unwrap();
        down(dir.path()).unwrap();
    }
}
