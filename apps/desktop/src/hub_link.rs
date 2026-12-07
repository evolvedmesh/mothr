//! Finding, starting and leaving Mothr's background hub.
//!
//! The chats run in `mothr-hubd`, a process of its own that this app starts (detached) when none
//! is running and talks to through [`mothr_client::local`]. Quitting the app leaves the hub, and
//! the chats working in it, running unless "Keep chats running after Mothr closes" is off.

use mothr_client::local::{Feed, HubClient, Options, StartError};
use mothr_core::HubSnapshot;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::mpsc::UnboundedReceiver;

/// A connection to the hub and what it said first.
pub struct Linked {
    pub hub: Arc<HubClient>,
    pub snapshot: HubSnapshot,
    /// The chats are outlines (a hub on another computer): transcripts come when asked for.
    pub on_demand: bool,
    pub feed: UnboundedReceiver<Feed>,
}

/// This build's version, and where its hub program is.
pub fn options() -> Options {
    #[cfg(debug_assertions)]
    build_hub_for_development();
    Options::local(env!("CARGO_PKG_VERSION").to_string(), mothr_client::local::find_hub_binary())
}

/// Connect to the hub, starting it if none runs; `replace` also stops one that has chats running
/// and can't be talked to (the user asked for that).
pub async fn connect(rt: tokio::runtime::Handle, options: Options, replace: bool) -> Result<Linked, StartError> {
    let (hub, mut feed) = if replace { HubClient::replace(rt, options).await? } else { HubClient::start(rt, options).await? };
    // The hub sends everything as it is, first.
    let first = tokio::time::timeout(Duration::from_secs(30), async {
        while let Some(item) = feed.recv().await {
            if let Feed::Snapshot(snapshot, on_demand) = item {
                return Some((*snapshot, on_demand));
            }
        }
        None
    })
    .await;
    match first {
        Ok(Some((snapshot, on_demand))) => Ok(Linked { hub, snapshot, on_demand, feed }),
        _ => Err(StartError::Failed("the background hub didn't send its chats".into())),
    }
}

/// While developing (`cargo run` builds only the app): build the hub program too, so a change in
/// the hub shows without a separate command. A no-op when it is up to date.
#[cfg(debug_assertions)]
fn build_hub_for_development() {
    if std::env::var_os("MOTHR_HUBD").is_some() || std::env::var_os("MOTHR_HUB_NO_BUILD").is_some() {
        return;
    }
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let Some(profile_dir) = std::env::current_exe().ok().and_then(|e| e.parent().map(std::path::Path::to_path_buf)) else { return };
    if !root.join("Cargo.toml").is_file() || !profile_dir.ends_with("debug") {
        return;
    }
    let Some(target) = profile_dir.parent() else { return };
    let mut cmd = std::process::Command::new("cargo");
    cmd.args(["build", "--quiet", "-p", "mothr-hubd"]).current_dir(&root).env("CARGO_TARGET_DIR", target);
    mothr_core::process::no_window(&mut cmd);
    match cmd.status() {
        Ok(s) if s.success() => {}
        Ok(s) => tracing::warn!("building mothr-hubd failed ({s})"),
        Err(e) => tracing::warn!("couldn't run cargo to build mothr-hubd: {e}"),
    }
}

/// Tell the user, as the app goes away, that chats carry on without it: a notification of the
/// system, as there's no window left to show it in. Best effort: without the tool, nothing.
pub fn say_chats_keep_running(count: usize) {
    let text = if count == 1 { "1 chat keeps running in the background".to_string() } else { format!("{count} chats keep running in the background") };
    let mut cmd;
    #[cfg(target_os = "linux")]
    {
        cmd = std::process::Command::new("notify-send");
        cmd.args(["--app-name=Mothr", "--icon=dev.mothr.Mothr", "Mothr", &text]);
    }
    #[cfg(target_os = "macos")]
    {
        cmd = std::process::Command::new("osascript");
        cmd.args(["-e", &format!("display notification \"{text}\" with title \"Mothr\"")]);
    }
    #[cfg(windows)]
    {
        cmd = std::process::Command::new("powershell");
        cmd.args([
            "-NoProfile",
            "-Command",
            &format!(
                "Add-Type -AssemblyName System.Windows.Forms; $n = New-Object System.Windows.Forms.NotifyIcon; $n.Icon = [System.Drawing.SystemIcons]::Information; $n.Visible = $true; $n.ShowBalloonTip(6000, 'Mothr', '{text}', [System.Windows.Forms.ToolTipIcon]::Info); Start-Sleep 7; $n.Dispose()"
            ),
        ]);
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
    {
        let _ = text;
        return;
    }
    #[cfg(any(target_os = "linux", target_os = "macos", windows))]
    {
        mothr_core::process::no_window(&mut cmd);
        cmd.stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null());
        match cmd.spawn() {
            // It outlives this app (a notification takes a moment to show).
            Ok(mut child) => {
                std::thread::spawn(move || {
                    let _ = child.wait();
                });
            }
            Err(e) => tracing::debug!("couldn't show a notification: {e}"),
        }
    }
}
