//! The background hub: how the desktop finds it, and what it says about itself.
//!
//! The hub runs as its own process (`mothr-hubd`) so chats keep running when the desktop app
//! closes. It writes [`HubState`] to `hub.json` in the data folder once it listens, and holds a
//! lock on `hub.lock` for as long as it lives, so there is one hub per `MOTHR_HOME`. A client
//! reads the file, talks to the hub on the loopback address in it with the token in it, and asks
//! `/api/hub` for a [`HubInfo`].

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use crate::TunnelKind;
use std::path::PathBuf;

/// The version of what the desktop and the hub say to each other (the `/api/…` routes and the
/// types they carry). Raise it when a change would break a client that doesn't know it, and set
/// [`MIN_PROTOCOL`] to the oldest hub the new client still works with.
pub const PROTOCOL: u32 = 1;
/// The oldest hub protocol this build's clients can talk to.
pub const MIN_PROTOCOL: u32 = 1;

/// Written by the hub when it listens, removed when it exits.
pub const STATE_FILE: &str = "hub.json";
/// Locked by the hub while it runs.
pub const LOCK_FILE: &str = "hub.lock";
/// What the hub logs (it has no terminal).
pub const LOG_FILE: &str = "hub.log";

/// Where the hub is and how to reach it: `hub.json`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HubState {
    pub pid: u32,
    /// The loopback port of the hub's own endpoint (the one for this computer's desktop app,
    /// not the one phones use).
    pub port: u16,
    /// What a client presents on that endpoint.
    pub token: String,
    pub protocol: u32,
    /// The Mothr version of the hub's binary.
    pub version: String,
    pub started_at: DateTime<Utc>,
}

impl HubState {
    pub fn path() -> PathBuf {
        crate::data_dir().join(STATE_FILE)
    }

    pub fn lock_path() -> PathBuf {
        crate::data_dir().join(LOCK_FILE)
    }

    pub fn log_path() -> PathBuf {
        crate::data_dir().join(LOG_FILE)
    }

    /// What the running hub wrote, if there is a readable file.
    pub fn read() -> Option<Self> {
        serde_json::from_slice(&std::fs::read(Self::path()).ok()?).ok()
    }

    /// Write the file, readable by this user only (it holds the hub's token).
    pub fn write(&self) -> anyhow::Result<()> {
        let path = Self::path();
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let tmp = path.with_extension("tmp");
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create(true).truncate(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt as _;
            options.mode(0o600);
        }
        std::io::Write::write_all(&mut options.open(&tmp)?, &serde_json::to_vec_pretty(self)?)?;
        std::fs::rename(&tmp, &path)?;
        Ok(())
    }

    /// Remove the file, if it still describes `pid` (a newer hub may have replaced it).
    pub fn remove(pid: u32) {
        if Self::read().is_some_and(|s| s.pid == pid) {
            let _ = std::fs::remove_file(Self::path());
        }
    }

    pub fn base_url(&self) -> String {
        format!("http://127.0.0.1:{}", self.port)
    }
}

/// What the hub tells a client about itself (`GET /api/hub`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HubInfo {
    pub pid: u32,
    pub protocol: u32,
    pub version: String,
    pub started_at: DateTime<Utc>,
    /// Chats that are working or waiting for an answer: what keeps the hub alive.
    pub live_chats: usize,
    /// Desktop apps connected to the hub's own endpoint.
    pub clients: usize,
    /// Whether the phone / web remote server is running.
    pub remote_running: bool,
    /// Where the hub keeps its data and skill library (on its own computer).
    pub data_dir: PathBuf,
    pub skills_dir: PathBuf,
    /// Projects the hub has indexed.
    pub project_count: usize,
}

/// Observable state of the remote server, for the settings UI.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct RemoteStatus {
    pub running: bool,
    /// URL reachable from this machine or the LAN: `http://<lan-ip>:<port>/` when bound to an
    /// unspecified address (0.0.0.0 / ::), otherwise `http://<bind>:<port>/`.
    pub local_url: Option<String>,
    /// Tailnet or tunnel URL once established.
    pub public_url: Option<String>,
    pub tunnel: TunnelKind,
    /// Last error (connection failures never stop the server; they land here).
    pub error: Option<String>,
    /// Something that may keep a phone from connecting, or a state worth waiting on.
    pub warning: Option<String>,
    pub connected_clients: usize,
}

/// The phone / web server of a hub, as the desktop's settings show it (`GET /api/hub/remote`).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct RemoteState {
    pub status: RemoteStatus,
    /// What the pairing QR code holds; None until the server (and its tunnel) is up.
    pub pairing_url: Option<String>,
    /// Starting or stopping.
    pub busy: bool,
    /// Computers asking to join, waiting on this computer's user.
    pub joins: Vec<crate::screen::JoinRequest>,
}

/// What a client does about a hub it found running.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Welcome {
    /// Use it.
    Connect,
    /// Not the version of this build, but it speaks the same protocol and has chats running:
    /// use it, and say a restart brings the update.
    ConnectOutdated,
    /// Stop it and start this build's: nothing is running in it.
    Replace,
    /// It can't be talked to and has chats running: ask the user before stopping it.
    NeedsRestart,
}

/// What to do about a hub with `info`, for a client of this build (`version`). `stale`: the hub's
/// binary on disk is newer than the process (an update, or a rebuild while developing).
pub fn welcome(info: &HubInfo, version: &str, stale: bool) -> Welcome {
    let compatible = (MIN_PROTOCOL..=PROTOCOL).contains(&info.protocol);
    let same = info.version == version && !stale;
    match (compatible, same, info.live_chats) {
        (true, true, _) => Welcome::Connect,
        // A hub from another build, doing nothing: take the chance to run this build's binary.
        (_, false, 0) | (false, _, 0) => Welcome::Replace,
        (true, false, _) => Welcome::ConnectOutdated,
        (false, _, _) => Welcome::NeedsRestart,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn info(protocol: u32, version: &str, live_chats: usize) -> HubInfo {
        HubInfo {
            pid: 1,
            protocol,
            version: version.into(),
            started_at: Utc::now(),
            live_chats,
            clients: 0,
            remote_running: false,
            data_dir: PathBuf::new(),
            skills_dir: PathBuf::new(),
            project_count: 0,
        }
    }

    #[test]
    fn a_hub_of_the_same_version_is_used() {
        assert_eq!(welcome(&info(PROTOCOL, "0.5.0", 3), "0.5.0", false), Welcome::Connect);
    }

    #[test]
    fn an_idle_hub_of_another_version_is_replaced() {
        assert_eq!(welcome(&info(PROTOCOL, "0.4.1", 0), "0.5.0", false), Welcome::Replace);
        assert_eq!(welcome(&info(PROTOCOL + 1, "0.9.0", 0), "0.5.0", false), Welcome::Replace);
    }

    #[test]
    fn a_hub_older_than_its_binary_is_replaced_when_idle_and_left_alone_when_busy() {
        assert_eq!(welcome(&info(PROTOCOL, "0.5.0", 0), "0.5.0", true), Welcome::Replace);
        assert_eq!(welcome(&info(PROTOCOL, "0.5.0", 1), "0.5.0", true), Welcome::ConnectOutdated);
    }

    #[test]
    fn a_busy_hub_that_speaks_our_protocol_is_used_as_it_is() {
        assert_eq!(welcome(&info(PROTOCOL, "0.4.1", 2), "0.5.0", false), Welcome::ConnectOutdated);
    }

    #[test]
    fn a_busy_hub_we_cannot_talk_to_needs_the_user() {
        assert_eq!(welcome(&info(PROTOCOL + 1, "0.9.0", 2), "0.5.0", false), Welcome::NeedsRestart);
    }

    #[test]
    fn the_state_file_round_trips_and_is_private() {
        let home = tempfile::tempdir().unwrap();
        // SAFETY: only this test in this binary reads or writes the environment.
        unsafe { std::env::set_var("MOTHR_HOME", home.path()) };
        let state = HubState { pid: 42, port: 9000, token: "t".repeat(43), protocol: PROTOCOL, version: "0.5.0".into(), started_at: Utc::now() };
        state.write().unwrap();
        assert_eq!(HubState::read(), Some(state.clone()));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            assert_eq!(std::fs::metadata(HubState::path()).unwrap().permissions().mode() & 0o077, 0);
        }
        // A newer hub's file isn't removed by an older one's cleanup.
        HubState::remove(7);
        assert!(HubState::read().is_some());
        HubState::remove(42);
        assert!(HubState::read().is_none());
        assert_eq!(state.base_url(), "http://127.0.0.1:9000");
    }
}
