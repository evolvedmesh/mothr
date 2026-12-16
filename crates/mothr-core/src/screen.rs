//! Seeing and controlling another computer's screen, and finding your other computers.
//!
//! Mothr streams screens itself (`mothr-screen`): the computer being viewed captures and encodes
//! its screen in a stream process its hub starts for each viewer, the computer viewing shows it
//! in a window and sends its mouse and keyboard back. A viewer asks the other computer's hub for
//! a stream over Mothr's own link ([`SessionRequest`]) and gets what it needs to connect and be
//! let in ([`SessionGrant`]); nothing else is paired or installed.
//!
//! Finding computers is [`Nearby`]: hubs on the same network announce themselves (mDNS), and
//! hubs on the same tailnet are asked directly. Joining one without a pairing link is a
//! [`JoinRequest`] the other computer approves, or, for a computer on your tailnet signed in to
//! the same Tailscale account, nothing at all (see [`crate::RemoteSettings::trust_tailnet`]).

use serde::{Deserialize, Serialize};

/// Sharing this computer's screen, and viewing others'.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ScreenSettings {
    /// Let your other computers see and control this screen. They need this computer's hub
    /// (Remote on, or reached over SSH) to ask for it.
    pub share: bool,
    /// Stream a display made for the viewer (its size and rate), where the system can make one;
    /// otherwise the real screen.
    pub virtual_display: bool,
    /// Which real display to stream, by name; `None`: the primary one.
    pub display: Option<String>,
    /// Viewer: frames a second to ask for.
    pub fps: u32,
    /// Viewer: kbps to ask for; 0 picks one from the size.
    pub bitrate_kbps: u32,
    /// Viewer: open the stream full screen.
    pub fullscreen: bool,
}

impl Default for ScreenSettings {
    fn default() -> Self {
        Self { share: false, virtual_display: true, display: None, fps: 60, bitrate_kbps: 0, fullscreen: false }
    }
}

/// Whether this computer can make a display just for a viewer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum VirtualDisplay {
    /// It can: `how` says with what ("Hyprland headless output").
    Supported { how: String },
    /// It can't, and why (and what would make it possible).
    Unsupported { why: String },
}

impl Default for VirtualDisplay {
    fn default() -> Self {
        VirtualDisplay::Unsupported { why: "Not checked yet".into() }
    }
}

impl VirtualDisplay {
    pub fn supported(&self) -> bool {
        matches!(self, VirtualDisplay::Supported { .. })
    }
}

/// How screen sharing is doing on a computer (`GET /api/screen`).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct ScreenStatus {
    /// How this computer captures its screen ("X11", "Hyprland screencopy"); `None` when it
    /// can't (then `error` says why).
    pub capture: Option<String>,
    /// Sharing is on and this computer can share.
    pub running: bool,
    pub virtual_display: VirtualDisplay,
    /// The computers looking at this screen now.
    pub watching: Vec<String>,
    /// The last viewer that asked to look, and when.
    pub last_session: Option<(String, chrono::DateTime<chrono::Utc>)>,
    /// What stops sharing (or a part of it) from working, phrased as what to do.
    pub error: Option<String>,
    /// Something that works, but not fully (no mouse and keyboard, say).
    pub warning: Option<String>,
}

/// What a viewer asks the host for (`POST /api/screen/session`).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct SessionRequest {
    /// The viewing computer's name, for the host to show.
    pub viewer: String,
    /// The largest picture the viewer can show, in pixels (0: the host decides).
    pub width: u32,
    pub height: u32,
    /// Frames a second (0: the host's setting).
    pub fps: u32,
    /// 0: from the size.
    pub bitrate_kbps: u32,
}

/// What the host answers: where its stream waits and how the viewer gets in.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct SessionGrant {
    /// The UDP port of the stream (QUIC), on the host's address.
    pub port: u16,
    /// The one-time token the viewer shows the stream.
    pub token: String,
    /// SHA-256 of the stream's certificate (hex): the viewer accepts no other.
    pub fingerprint: String,
}

/// How a nearby computer was found.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Found {
    /// Announced on this network (mDNS).
    Network,
    /// A device on the tailnet.
    Tailnet,
}

/// Another computer's hub, found without being added (`GET /api/nearby`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Nearby {
    /// Its hub's id ([`Hello::id`]).
    pub id: String,
    pub name: String,
    /// Where its phone server answers: `http://host:port/`.
    pub url: String,
    pub found: Found,
    pub version: String,
    /// It shares its screen.
    pub screen: bool,
    /// On a tailnet: signed in to the same account as this computer, so it lets this one join
    /// without asking (if it trusts the tailnet).
    pub same_owner: bool,
}

/// What a hub says about itself to anyone (`GET /api/hello`): enough to list it, nothing more.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Hello {
    /// Always "mothr".
    pub app: String,
    pub id: String,
    pub name: String,
    pub version: String,
    pub protocol: u32,
    pub screen: bool,
}

/// A computer asking to join (`POST /api/join`).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct JoinAsk {
    /// The asking hub's id.
    pub id: String,
    pub name: String,
}

/// The answer to a [`JoinAsk`], and to asking again how it went (`GET /api/join/{ticket}`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum JoinAnswer {
    /// Use this token (the same a pairing link carries).
    Approved { token: String, name: String, id: String },
    /// Someone at the other computer has to allow it: ask again with `ticket`.
    Waiting { ticket: String },
    Denied,
    /// Nothing is known of that ticket (it expired, or was answered already).
    Unknown,
}

/// A join waiting on this computer's user, as the desktop shows it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct JoinRequest {
    /// Not the ticket (that stays with the asker): what the desktop answers with.
    pub id: String,
    pub name: String,
    /// The address it asked from.
    pub from: String,
    pub at: chrono::DateTime<chrono::Utc>,
}

/// The stable id of this computer's hub (made on first use, kept in the data folder).
pub fn hub_id() -> String {
    let path = crate::data_dir().join("hub-id");
    if let Ok(id) = std::fs::read_to_string(&path) {
        let id = id.trim();
        if !id.is_empty() {
            return id.to_string();
        }
    }
    let id = uuid::Uuid::new_v4().to_string();
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let _ = std::fs::write(&path, &id);
    id
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn older_settings_get_screen_defaults() {
        let s: ScreenSettings = toml::from_str("share = true").unwrap();
        assert!(s.share);
        assert!(s.virtual_display);
        assert_eq!(s.fps, 60);
    }

    #[test]
    fn join_answers_are_tagged() {
        let a = JoinAnswer::Waiting { ticket: "t".into() };
        let text = serde_json::to_string(&a).unwrap();
        assert_eq!(text, r#"{"state":"waiting","ticket":"t"}"#);
        assert_eq!(serde_json::from_str::<JoinAnswer>(r#"{"state":"denied"}"#).unwrap(), JoinAnswer::Denied);
    }
}
