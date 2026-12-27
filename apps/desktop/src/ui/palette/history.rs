//! The commands used last, kept on this computer across restarts.

use std::path::PathBuf;

const KEEP: usize = 50;

/// The most recently used first.
#[derive(Default)]
pub struct History(Vec<String>);

fn path() -> PathBuf {
    mothr_core::config::data_dir().join("commands.json")
}

impl History {
    pub fn load() -> Self {
        // Missing or unreadable: it starts over, nothing depends on it.
        Self(std::fs::read(path()).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default())
    }

    pub fn ids(&self) -> &[String] {
        &self.0
    }

    pub fn used(&mut self, id: &str) {
        self.push(id);
        self.save();
    }

    pub fn clear(&mut self) {
        self.0.clear();
        self.save();
    }

    fn push(&mut self, id: &str) {
        self.0.retain(|h| h != id);
        self.0.insert(0, id.to_string());
        self.0.truncate(KEEP);
    }

    fn save(&self) {
        let saved = serde_json::to_vec(&self.0).map_err(anyhow::Error::from).and_then(|b| mothr_core::config::write_atomic(&path(), &b));
        if let Err(e) = saved {
            tracing::warn!("couldn't save the command history: {e:#}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_last_used_is_first_and_listed_once() {
        let mut h = History::default();
        for id in ["a", "b", "a"] {
            h.push(id);
        }
        assert_eq!(h.ids(), ["a", "b"]);
        for i in 0..80 {
            h.push(&i.to_string());
        }
        assert_eq!(h.ids().len(), KEEP);
        assert_eq!(h.ids()[0], "79");
    }
}
