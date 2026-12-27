//! The git calls a desktop makes of a hub on another computer.
//!
//! The git graph, a chat's new-chat branch choice and the like read repos by path. When the
//! hub runs elsewhere, the repo is there too: the desktop sends a [`Call`] to the hub, which
//! runs it with [`Call::run`] and answers with what the plain function would have returned.

use crate::{Action, FileChange, Filter, PatchOf};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

/// [`PatchOf`] with owned strings.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PatchSpec {
    Commit(String),
    Between(String, String),
    WorkingTree,
}

impl PatchSpec {
    pub fn of(&self) -> PatchOf<'_> {
        match self {
            PatchSpec::Commit(h) => PatchOf::Commit(h),
            PatchSpec::Between(a, b) => PatchOf::Between(a, b),
            PatchSpec::WorkingTree => PatchOf::WorkingTree,
        }
    }
}

/// One call: the function of this crate (or of `mothr_projects::git`) it names, and its
/// arguments.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum Call {
    Snapshot { repo: PathBuf, filter: Filter },
    Fetch { repo: PathBuf },
    Details { repo: PathBuf, hash: String },
    Tag { repo: PathBuf, name: String },
    /// A text file as it was in a commit.
    FileAt { repo: PathBuf, hash: String, path: String },
    Compare { repo: PathBuf, from: String, to: String },
    Uncommitted { repo: PathBuf },
    FilePatch { repo: PathBuf, of: PatchSpec, change: FileChange },
    Perform { repo: PathBuf, action: Action },
    UnmergedCount { repo: PathBuf, branch: String },
    Cleanup { repo: PathBuf },
    Tracking { repo: PathBuf, branch: String },
    /// A new chat's repo: what it has checked out, its branches, and moving it.
    Head { repo: PathBuf },
    LocalBranches { repo: PathBuf },
    SwitchAndPull { repo: PathBuf, branch: String },
}

impl Call {
    /// Run it here; the result as JSON, the type the plain function returns.
    pub fn run(self) -> anyhow::Result<serde_json::Value> {
        use serde_json::to_value as json;
        Ok(match self {
            Call::Snapshot { repo, filter } => {
                let mut snap = crate::snapshot(&repo, &filter)?;
                snap.rows = crate::rows::layout(&snap.commits);
                json(snap)?
            }
            Call::Fetch { repo } => json(crate::fetch(&repo)?)?,
            Call::Details { repo, hash } => json(crate::details(&repo, &hash)?)?,
            Call::Tag { repo, name } => json(crate::tag_details(&repo, &name)?)?,
            Call::FileAt { repo, hash, path } => json(crate::file_at(&repo, &hash, &path)?)?,
            Call::Compare { repo, from, to } => json(crate::compare(&repo, &from, &to)?)?,
            Call::Uncommitted { repo } => json(crate::uncommitted_files(&repo)?)?,
            Call::FilePatch { repo, of, change } => json(crate::file_patch(&repo, of.of(), &change)?)?,
            Call::Perform { repo, action } => {
                // A zip is written where the desktop's file dialog chose, which isn't here.
                anyhow::ensure!(!matches!(action, Action::Archive { .. }), "downloading an archive isn't available for another computer's repo");
                json(crate::perform(&repo, &action)?)?
            }
            Call::UnmergedCount { repo, branch } => json(crate::unmerged_count(&repo, &branch)?)?,
            Call::Cleanup { repo } => json(crate::cleanup_candidates(&repo)?)?,
            Call::Tracking { repo, branch } => json(crate::tracking(&repo, &branch))?,
            Call::Head { repo } => json(mothr_projects::git::head(&repo))?,
            Call::LocalBranches { repo } => json(mothr_projects::git::local_branches(&repo))?,
            Call::SwitchAndPull { repo, branch } => json(mothr_projects::git::switch_and_pull(&repo, &branch)?)?,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_call_round_trips_as_json() {
        let call = Call::Perform { repo: "/work/repo".into(), action: Action::CreateBranch { name: "x".into(), at: "abc123".into(), checkout: true, replace: false } };
        let json = serde_json::to_string(&call).unwrap();
        assert!(json.contains(r#""op":"perform""#));
        assert_eq!(serde_json::from_str::<Call>(&json).unwrap(), call);
        let patch = Call::FilePatch {
            repo: "/r".into(),
            of: PatchSpec::Between("aaaa".into(), "bbbb".into()),
            change: FileChange { path: "a.rs".into(), old_path: None, status: crate::FileStatus::Modified, added: 1, removed: 0, binary: false },
        };
        assert_eq!(serde_json::from_str::<Call>(&serde_json::to_string(&patch).unwrap()).unwrap(), patch);
    }

    #[test]
    fn an_unknown_repo_is_an_error_not_a_panic() {
        let dir = tempfile::tempdir().unwrap();
        assert!(Call::Snapshot { repo: dir.path().into(), filter: Filter::default() }.run().is_err());
        assert!(Call::Perform { repo: dir.path().into(), action: Action::Archive { what: "HEAD".into(), path: "/tmp/x.zip".into() } }.run().is_err());
    }
}
