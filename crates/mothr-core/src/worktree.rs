//! A chat's own git worktree: a second checkout of the project on a branch of its own, so two
//! agents on one repo don't edit the same files. Mothr makes it, the agent just runs in it.

use serde::{Deserialize, Serialize};
use std::path::PathBuf;

/// The worktree a chat runs in. The chat's `project` stays the repo it came from.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Worktree {
    /// The checkout (the chat's working directory), under Mothr's data folder.
    pub path: PathBuf,
    /// The branch made for it.
    pub branch: String,
    /// What the branch started from: a branch name, or a short hash for a detached HEAD.
    pub base: String,
    /// Still being made (the chat waits for it before it starts).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub creating: bool,
    /// The user removed the checkout; the chat can be read but not continued.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub removed: bool,
}

/// How the branches made for chats start.
pub const BRANCH_PREFIX: &str = "mothr/";

/// What to make for a new chat.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorktreeRequest {
    /// A branch to start from; None = what the repo has checked out now.
    #[serde(default)]
    pub base: Option<String>,
}

/// What removing a chat's worktree would lose.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorktreeStatus {
    /// The checkout is still there.
    pub exists: bool,
    /// Files with changes that aren't committed (new files too).
    pub uncommitted: usize,
    /// Commits only this branch has: in no other branch and not pushed anywhere.
    pub unmerged: usize,
}

impl WorktreeStatus {
    /// Something would be lost by removing the checkout (changes) or by deleting its branch
    /// (commits).
    pub fn at_risk(&self) -> bool {
        self.uncommitted > 0 || self.unmerged > 0
    }

    /// "3 uncommitted files and 2 commits not merged or pushed", or None.
    pub fn describe(&self) -> Option<String> {
        let files = (self.uncommitted > 0).then(|| format!("{} uncommitted file{}", self.uncommitted, if self.uncommitted == 1 { "" } else { "s" }));
        let commits = (self.unmerged > 0).then(|| format!("{} commit{} not merged or pushed", self.unmerged, if self.unmerged == 1 { "" } else { "s" }));
        match (files, commits) {
            (Some(f), Some(c)) => Some(format!("{f} and {c}")),
            (f, c) => f.or(c),
        }
    }
}

/// Where chats' worktrees live: outside every repo, in Mothr's data folder.
pub fn worktrees_dir() -> PathBuf {
    crate::config::data_dir().join("worktrees")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn describes_what_is_at_risk() {
        assert_eq!(WorktreeStatus::default().describe(), None);
        let s = WorktreeStatus { exists: true, uncommitted: 1, unmerged: 2 };
        assert_eq!(s.describe().as_deref(), Some("1 uncommitted file and 2 commits not merged or pushed"));
        assert!(s.at_risk());
    }

    #[test]
    fn a_chat_runs_in_its_worktree_and_old_chats_load_without_one() {
        use crate::{AgentKind, PermissionMode, SessionKind, SessionMeta};
        let mut m = SessionMeta::new(AgentKind::ClaudeCode, SessionKind::Chat, "/repo".into(), PermissionMode::Ask);
        assert_eq!(m.cwd(), std::path::Path::new("/repo"));
        // Saved without the field (an older version): no worktree, nothing written back.
        let mut json = serde_json::to_value(&m).unwrap();
        assert!(json.get("worktree").is_none());
        json.as_object_mut().unwrap().remove("worktree");
        assert_eq!(serde_json::from_value::<SessionMeta>(json).unwrap().worktree, None);
        m.worktree = Some(Worktree { path: "/data/worktrees/repo-1/fix".into(), branch: "mothr/fix".into(), base: "main".into(), creating: false, removed: false });
        assert_eq!(m.cwd(), std::path::Path::new("/data/worktrees/repo-1/fix"));
        assert!(m.has_project(std::path::Path::new("/repo")) && m.has_project(std::path::Path::new("/data/worktrees/repo-1/fix")));
        let back: SessionMeta = serde_json::from_str(&serde_json::to_string(&m).unwrap()).unwrap();
        assert_eq!(back.worktree, m.worktree);
    }

    #[test]
    fn an_old_worktree_without_flags_loads() {
        let w: Worktree = serde_json::from_str(r#"{"path":"/w","branch":"mothr/x","base":"main"}"#).unwrap();
        assert!(!w.creating && !w.removed);
    }
}
