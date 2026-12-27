//! Unsent new chats. Each draft is a JSON file under `<data>/drafts`, written as you type, so it
//! survives a quit, a crash or a restart until it is sent or deleted.

use crate::agent::AgentKind;
use crate::config::data_dir;
use crate::hub::ProjectRef;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

pub type DraftId = uuid::Uuid;

/// A commit dragged into the draft from a git graph.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DraftCommit {
    pub repo: PathBuf,
    pub hash: String,
    #[serde(default)]
    pub subject: String,
    #[serde(default)]
    pub author: String,
    #[serde(default)]
    pub date: String,
}

/// Everything the new-chat box holds. Every field but the id has a default, so files written by
/// older versions keep loading.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Draft {
    pub id: DraftId,
    #[serde(default)]
    pub text: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub attachments: Vec<PathBuf>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub commits: Vec<DraftCommit>,
    #[serde(default)]
    pub agent: Option<AgentKind>,
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub effort: Option<String>,
    #[serde(default)]
    pub context: Option<String>,
    /// The primary project (where the agent runs).
    #[serde(default)]
    pub project: Option<ProjectRef>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub extra_projects: Vec<ProjectRef>,
    /// A general chat, not tied to a project folder.
    #[serde(default)]
    pub general: bool,
    /// Run the chat in a git worktree of its own; None = what the settings say.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worktree: Option<bool>,
    /// The agent's account to run on; None = what the workspace uses.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account: Option<crate::AccountId>,
    /// It was being written in the full-screen prompt editor.
    #[serde(default)]
    pub editor_open: bool,
    #[serde(default = "Utc::now")]
    pub created_at: DateTime<Utc>,
    #[serde(default = "Utc::now")]
    pub updated_at: DateTime<Utc>,
}

impl Draft {
    pub fn new(id: DraftId) -> Self {
        let now = Utc::now();
        Self {
            id,
            text: String::new(),
            attachments: vec![],
            commits: vec![],
            agent: None,
            model: None,
            effort: None,
            context: None,
            project: None,
            extra_projects: vec![],
            general: false,
            worktree: None,
            account: None,
            editor_open: false,
            created_at: now,
            updated_at: now,
        }
    }

    /// Nothing worth keeping: no text, attachments or commits.
    pub fn is_empty(&self) -> bool {
        self.text.trim().is_empty() && self.attachments.is_empty() && self.commits.is_empty()
    }
}

pub fn drafts_dir() -> PathBuf {
    data_dir().join("drafts")
}

/// Where drafts are kept: [`drafts_dir`], or another folder (tests).
#[derive(Debug, Clone)]
pub struct DraftStore {
    dir: PathBuf,
}

impl Default for DraftStore {
    fn default() -> Self {
        Self::new(drafts_dir())
    }
}

impl DraftStore {
    pub fn new(dir: impl Into<PathBuf>) -> Self {
        Self { dir: dir.into() }
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    fn path(&self, id: DraftId) -> PathBuf {
        self.dir.join(format!("{id}.json"))
    }

    /// Write the draft, or remove its file once it is empty. The file is replaced in one step
    /// (written beside it, then renamed), so a crash mid-write leaves the previous version.
    pub fn save(&self, draft: &Draft) -> anyhow::Result<()> {
        if draft.is_empty() {
            return self.delete(draft.id);
        }
        std::fs::create_dir_all(&self.dir)?;
        let path = self.path(draft.id);
        let tmp = self.dir.join(format!(".{}.json.tmp", draft.id));
        let json = serde_json::to_vec_pretty(draft)?;
        {
            use std::io::Write as _;
            let mut f = std::fs::File::create(&tmp)?;
            f.write_all(&json)?;
            f.sync_all()?;
        }
        std::fs::rename(&tmp, &path)?;
        Ok(())
    }

    pub fn delete(&self, id: DraftId) -> anyhow::Result<()> {
        match std::fs::remove_file(self.path(id)) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.into()),
            _ => Ok(()),
        }
    }

    /// Every saved draft, most recently edited first. Files that don't parse are left alone
    /// (and logged), never deleted.
    pub fn load_all(&self) -> Vec<Draft> {
        let Ok(entries) = std::fs::read_dir(&self.dir) else { return vec![] };
        let mut out: Vec<Draft> = entries
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.extension().is_some_and(|x| x == "json") && !p.file_name().is_some_and(|n| n.to_string_lossy().starts_with('.')))
            .filter_map(|p| {
                let read = std::fs::read(&p).map_err(anyhow::Error::from).and_then(|b| serde_json::from_slice::<Draft>(&b).map_err(Into::into));
                match read {
                    Ok(d) if !d.is_empty() => Some(d),
                    Ok(_) => None,
                    Err(e) => {
                        tracing::warn!("couldn't read draft {}: {e}", p.display());
                        None
                    }
                }
            })
            .collect();
        out.sort_by_key(|d| std::cmp::Reverse(d.updated_at));
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn draft(text: &str) -> Draft {
        let mut d = Draft::new(DraftId::new_v4());
        d.text = text.into();
        d
    }

    #[test]
    fn drafts_round_trip_and_list_newest_first() {
        let dir = tempfile::tempdir().unwrap();
        let store = DraftStore::new(dir.path());
        let mut old = draft("# Plan\n\n- first");
        old.updated_at = Utc::now() - chrono::Duration::minutes(5);
        old.agent = Some(AgentKind::ClaudeCode);
        old.project = Some(ProjectRef::from_path("/tmp/web".into()));
        old.commits.push(DraftCommit { repo: "/tmp/web".into(), hash: "abcdef1".into(), subject: "s".into(), author: "a".into(), date: "d".into() });
        let new = draft("second");
        store.save(&old).unwrap();
        store.save(&new).unwrap();
        let all = store.load_all();
        assert_eq!(all, vec![new, old]);
    }

    #[test]
    fn an_emptied_draft_removes_its_file() {
        let dir = tempfile::tempdir().unwrap();
        let store = DraftStore::new(dir.path());
        let mut d = draft("hello");
        store.save(&d).unwrap();
        assert_eq!(store.load_all().len(), 1);
        d.text = "  \n".into();
        store.save(&d).unwrap();
        assert!(store.load_all().is_empty());
        assert!(std::fs::read_dir(dir.path()).unwrap().next().is_none(), "no file or temp file left");
        store.delete(d.id).unwrap();
    }

    #[test]
    fn minimal_and_broken_files_load_or_are_skipped() {
        let dir = tempfile::tempdir().unwrap();
        let store = DraftStore::new(dir.path());
        let id = DraftId::new_v4();
        std::fs::write(dir.path().join(format!("{id}.json")), format!(r#"{{"id":"{id}","text":"from an older version"}}"#)).unwrap();
        std::fs::write(dir.path().join("broken.json"), "{not json").unwrap();
        let all = store.load_all();
        assert_eq!(all.len(), 1);
        assert_eq!(all[0].text, "from an older version");
        assert!(dir.path().join("broken.json").exists(), "an unreadable draft is kept");
    }
}
