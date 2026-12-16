//! Other computers a desktop works with: where their hubs are, and the tokens to talk to them.
//!
//! The list is part of the desktop's settings ([`crate::Settings::computers`]) and holds no
//! secret. The tokens of computers added by link live apart, in a file only this user can read
//! ([`Tokens`]); a computer reached over SSH needs none (the desktop reads it from the hub's own
//! `hub.json` each time it connects). The desktop has no keyring dependency, so a private file
//! in the data folder is what it uses.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// A computer added to the desktop.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SavedComputer {
    /// Stable; the key of its token.
    pub id: String,
    /// What the switcher calls it.
    pub name: String,
    pub via: Via,
    /// The id of its hub ([`crate::screen::hub_id`]), when known: how a computer found nearby
    /// is told apart from one added already.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hub_id: Option<String>,
}

impl SavedComputer {
    pub fn new(name: impl Into<String>, via: Via) -> Self {
        Self { id: uuid::Uuid::new_v4().to_string(), name: name.into(), via, hub_id: None }
    }
}

/// How to reach a computer's hub.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Via {
    /// A pairing link (Tailscale, a LAN address, a Dev Tunnel): `http(s)://host[:port]`, with
    /// the token kept in [`Tokens`].
    Link { url: String },
    /// The system's `ssh`: Mothr starts the hub there and forwards its port.
    Ssh(SshTarget),
}

/// Which machine `ssh` should log in to.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct SshTarget {
    /// `host`, `user@host` or a `Host` of `~/.ssh/config`.
    pub host: String,
    pub port: Option<u16>,
    /// A key to offer (`-i`); otherwise the agent, `~/.ssh/config` and the default keys decide.
    pub identity: Option<PathBuf>,
}

impl SshTarget {
    /// What to call the computer when its owner didn't say: the host without the user.
    pub fn short_name(&self) -> String {
        self.host.rsplit('@').next().unwrap_or(&self.host).to_string()
    }
}

/// The tokens of the computers added by link, by [`SavedComputer::id`].
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Tokens {
    tokens: BTreeMap<String, String>,
}

const TOKENS_FILE: &str = "computer-tokens.json";

impl Tokens {
    pub fn path() -> PathBuf {
        crate::data_dir().join(TOKENS_FILE)
    }

    pub fn load() -> Self {
        Self::load_from(&Self::path())
    }

    pub fn load_from(path: &Path) -> Self {
        std::fs::read(path).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
    }

    pub fn get(&self, id: &str) -> Option<&str> {
        self.tokens.get(id).map(String::as_str)
    }

    pub fn set(&mut self, id: &str, token: &str) {
        self.tokens.insert(id.to_string(), token.to_string());
    }

    pub fn forget(&mut self, id: &str) -> bool {
        self.tokens.remove(id).is_some()
    }

    /// Drop the tokens of computers that are no longer saved.
    pub fn retain_saved(&mut self, saved: &[SavedComputer]) {
        self.tokens.retain(|id, _| saved.iter().any(|c| c.id == *id));
    }

    pub fn save(&self) -> anyhow::Result<()> {
        self.save_to(&Self::path())
    }

    /// Write the file, readable by this user only.
    pub fn save_to(&self, path: &Path) -> anyhow::Result<()> {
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
        std::fs::rename(&tmp, path)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saved_computers_round_trip_through_settings_files() {
        let list = vec![
            SavedComputer::new("Dev box", Via::Ssh(SshTarget { host: "me@devbox".into(), port: Some(2222), identity: None })),
            SavedComputer::new("Office", Via::Link { url: "https://office.tail1.ts.net".into() }),
        ];
        let settings = crate::Settings { computers: list.clone(), ..Default::default() };
        let text = toml::to_string_pretty(&settings).unwrap();
        let back: crate::Settings = toml::from_str(&text).unwrap();
        assert_eq!(back.computers, list);
        // Files from before computers existed have none.
        let old: crate::Settings = toml::from_str("theme = \"dark\"").unwrap();
        assert!(old.computers.is_empty());
    }

    #[test]
    fn ssh_targets_get_a_short_name() {
        assert_eq!(SshTarget { host: "me@devbox".into(), ..Default::default() }.short_name(), "devbox");
        assert_eq!(SshTarget { host: "devbox".into(), ..Default::default() }.short_name(), "devbox");
    }

    #[test]
    fn tokens_are_kept_per_computer_pruned_and_private() {
        let a = SavedComputer::new("A", Via::Link { url: "http://a:1".into() });
        let mut t = Tokens::default();
        t.set(&a.id, "secret-a");
        t.set("gone", "secret-b");
        t.retain_saved(std::slice::from_ref(&a));
        assert_eq!(t.get(&a.id), Some("secret-a"));
        assert_eq!(t.get("gone"), None);

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("data").join("tokens.json");
        t.save_to(&path).unwrap();
        assert_eq!(Tokens::load_from(&path), t);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            assert_eq!(std::fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
        }
        assert!(t.forget(&a.id));
        assert!(!t.forget(&a.id));
    }
}
