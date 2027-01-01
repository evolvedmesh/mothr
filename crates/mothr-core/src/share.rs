//! Public links to files a chat made. A shared file is a copy frozen when it was shared, behind an
//! address nobody can guess, with an end date and an optional password. The hub keeps the copies
//! (`mothr-hub`), a small server that knows nothing else hands them out (`mothr-remote`), and a
//! tunnel program puts that server on the internet while anything is shared.

use crate::{ArtifactKind, ChatFile, EntryId, SessionId, data_dir};
use chrono::{DateTime, Duration, Utc};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

/// The fewest characters a link's password may have.
pub const MIN_SHARE_PASSWORD: usize = 6;

/// How long a link works.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum ShareExpiry {
    Day,
    #[default]
    Week,
    Month,
    /// Until it is stopped.
    Never,
}

impl ShareExpiry {
    pub const ALL: [Self; 4] = [Self::Day, Self::Week, Self::Month, Self::Never];

    pub fn label(self) -> &'static str {
        match self {
            Self::Day => "1 day",
            Self::Week => "7 days",
            Self::Month => "30 days",
            Self::Never => "No end",
        }
    }

    /// When a link that starts at `now` stops working.
    pub fn from(self, now: DateTime<Utc>) -> Option<DateTime<Utc>> {
        let days = match self {
            Self::Day => 1,
            Self::Week => 7,
            Self::Month => 30,
            Self::Never => return None,
        };
        Some(now + Duration::days(days))
    }
}

/// The program that puts shared files on the internet.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum ShareVia {
    /// The first of the others that is installed.
    #[default]
    Auto,
    /// Tailscale Funnel: an address that stays the same.
    Tailscale,
    /// A Cloudflare quick tunnel: needs no account, and has a new address each time it starts.
    Cloudflare,
    /// Microsoft Dev Tunnels.
    DevTunnel,
}

impl ShareVia {
    pub const ALL: [Self; 4] = [Self::Auto, Self::Tailscale, Self::Cloudflare, Self::DevTunnel];

    pub fn label(self) -> &'static str {
        match self {
            Self::Auto => "Automatic",
            Self::Tailscale => "Tailscale Funnel",
            Self::Cloudflare => "Cloudflare",
            Self::DevTunnel => "Dev Tunnels",
        }
    }

    /// The command it runs.
    pub fn program(self) -> &'static str {
        match self {
            Self::Auto => "",
            Self::Tailscale => "tailscale",
            Self::Cloudflare => "cloudflared",
            Self::DevTunnel => "devtunnel",
        }
    }

    /// Its addresses change when the tunnel starts again, which breaks links sent before.
    pub fn is_temporary(self) -> bool {
        matches!(self, Self::Cloudflare | Self::DevTunnel)
    }
}

/// How files are shared (`[sharing]` in the settings).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct SharingSettings {
    pub via: ShareVia,
    /// How long a new link works unless said otherwise.
    pub expiry: ShareExpiry,
}

/// A file that has a public link.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Share {
    pub id: String,
    pub session: SessionId,
    pub entry: EntryId,
    pub title: String,
    pub kind: ArtifactKind,
    /// The file it is a copy of.
    pub path: PathBuf,
    /// The secret part of the address.
    pub token: String,
    pub created_at: DateTime<Utc>,
    /// When the copy was made.
    pub updated_at: DateTime<Utc>,
    #[serde(default)]
    pub expires_at: Option<DateTime<Utc>>,
    /// Asks for a password.
    #[serde(default)]
    pub password: bool,
    /// Offers the file to download, not just to look at.
    #[serde(default)]
    pub downloads: bool,
    /// How often it was opened.
    #[serde(default)]
    pub opens: u64,
    #[serde(default)]
    pub last_opened: Option<DateTime<Utc>>,
}

impl Share {
    pub fn is_of(&self, session: SessionId, entry: &str) -> bool {
        self.session == session && self.entry == entry
    }

    pub fn expired(&self, now: DateTime<Utc>) -> bool {
        self.expires_at.is_some_and(|at| at <= now)
    }

    /// The address to send, given where the server is reached.
    pub fn url(&self, base: &str) -> String {
        format!("{}/s/{}", base.trim_end_matches('/'), self.token)
    }

    /// The file changed after the copy was made.
    pub fn is_behind(&self, file: &ChatFile) -> bool {
        file.modified.is_some_and(|at| at > self.updated_at)
    }

    /// "Ends in 6 days", "Ends in 3 hours", "No end date".
    pub fn ends(&self, now: DateTime<Utc>) -> String {
        let Some(at) = self.expires_at else { return "No end date".into() };
        let left = at - now;
        let count = |n: i64, one: &str| format!("Ends in {n} {one}{}", if n == 1 { "" } else { "s" });
        if left.num_minutes() < 60 {
            count(left.num_minutes().max(1), "minute")
        } else if left.num_hours() < 48 {
            count(left.num_hours(), "hour")
        } else {
            count((left.num_hours() + 12) / 24, "day")
        }
    }

    /// "Not opened yet", "Opened 3 times".
    pub fn opened(&self) -> String {
        match self.opens {
            0 => "Not opened yet".into(),
            1 => "Opened once".into(),
            n => format!("Opened {n} times"),
        }
    }
}

/// Whether links can be opened from the internet now.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum SharingPhase {
    /// Nothing is shared.
    #[default]
    Off,
    Starting,
    Online,
    Failed,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct SharingStatus {
    pub phase: SharingPhase,
    /// What carries it (never [`ShareVia::Auto`]).
    #[serde(default)]
    pub via: Option<ShareVia>,
    /// Where the server is reached, while online.
    #[serde(default)]
    pub base_url: Option<String>,
    /// Why it isn't online, and what to do about it.
    #[serde(default)]
    pub error: Option<String>,
    /// A page that fixes it.
    #[serde(default)]
    pub help_url: Option<String>,
}

/// Everything views know about sharing.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct Shares {
    /// Newest first.
    #[serde(default)]
    pub list: Vec<Share>,
    /// Files whose copies are being made.
    #[serde(default)]
    pub preparing: Vec<(SessionId, EntryId)>,
    #[serde(default)]
    pub status: SharingStatus,
    /// How long a new link works unless said otherwise (the setting).
    #[serde(default)]
    pub expiry: ShareExpiry,
}

impl Shares {
    pub fn of(&self, session: SessionId, entry: &str) -> Option<&Share> {
        self.list.iter().find(|s| s.is_of(session, entry))
    }

    pub fn is_preparing(&self, session: SessionId, entry: &str) -> bool {
        self.preparing.iter().any(|(s, e)| *s == session && e == entry)
    }

    /// The address of a shared file, while it can be opened.
    pub fn url(&self, share: &Share) -> Option<String> {
        self.status.base_url.as_deref().filter(|_| self.status.phase == SharingPhase::Online).map(|base| share.url(base))
    }
}

/// Whether a file can have a public link: a page on the web has an address of its own.
pub fn can_share(file: &ChatFile) -> bool {
    !file.is_link() && !file.missing
}

/// Where the copies of shared files are kept, a folder each.
pub fn shares_dir() -> PathBuf {
    data_dir().join("shares")
}

/// One file of a share, as the public server hands it out.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SharedFile {
    /// What the download button says ("PDF").
    pub label: String,
    /// The name it is saved as.
    pub name: String,
    pub mime: String,
    /// The copy, under [`shares_dir`].
    pub path: PathBuf,
    pub size: u64,
}

/// What the public server knows of a share.
#[derive(Debug, Clone, PartialEq)]
pub struct SharedPage {
    pub id: String,
    pub title: String,
    pub kind: ArtifactKind,
    /// What is shown on the page; `None` for a file that can only be downloaded.
    pub view: Option<SharedFile>,
    /// What is offered to download.
    pub downloads: Vec<SharedFile>,
    /// It asks for a password; a browser that gave it holds this value in a cookie.
    pub unlock: Option<String>,
    pub updated_at: DateTime<Utc>,
}

/// What the public server gets its pages from. It can't reach anything else of the hub.
pub trait ShareSource: Send + Sync + 'static {
    /// The share with this secret, unless it ended.
    fn page(&self, token: &str) -> Option<SharedPage>;
    /// Whether `password` opens the share. Slow on purpose: call it off the async threads.
    fn check_password(&self, id: &str, password: &str) -> bool;
    /// Someone opened it.
    fn opened(&self, id: &str);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn share(expires_at: Option<DateTime<Utc>>) -> Share {
        Share {
            id: "a".into(),
            session: SessionId::nil(),
            entry: "art-1".into(),
            title: "Report".into(),
            kind: ArtifactKind::Document,
            path: "/w/report.md".into(),
            token: "secret".into(),
            created_at: Utc::now(),
            updated_at: Utc::now(),
            expires_at,
            password: false,
            downloads: true,
            opens: 0,
            last_opened: None,
        }
    }

    #[test]
    fn links_end_when_they_say() {
        let now = Utc::now();
        assert_eq!(ShareExpiry::Never.from(now), None);
        let s = share(ShareExpiry::Week.from(now));
        assert_eq!(s.ends(now), "Ends in 7 days");
        assert!(!s.expired(now) && s.expired(now + Duration::days(7)));
        assert_eq!(share(ShareExpiry::Day.from(now)).ends(now), "Ends in 24 hours");
        assert_eq!(share(Some(now + Duration::seconds(61))).ends(now), "Ends in 1 minute");
        assert_eq!(share(None).ends(now), "No end date");
    }

    #[test]
    fn an_address_is_only_given_while_it_works() {
        let s = share(None);
        let mut all = Shares { list: vec![s.clone()], ..Default::default() };
        all.status.base_url = Some("https://pc.example.ts.net/".into());
        assert_eq!(all.url(&s), None);
        all.status.phase = SharingPhase::Online;
        assert_eq!(all.url(&s).as_deref(), Some("https://pc.example.ts.net/s/secret"));
        assert!(all.of(SessionId::nil(), "art-1").is_some() && all.of(SessionId::nil(), "art-2").is_none());
    }

    #[test]
    fn unknown_fields_and_missing_ones_load() {
        let s: Shares = serde_json::from_str("{}").unwrap();
        assert_eq!(s, Shares::default());
        let s: SharingSettings = toml::from_str("via = \"cloudflare\"").unwrap();
        assert_eq!((s.via, s.expiry), (ShareVia::Cloudflare, ShareExpiry::Week));
    }
}
