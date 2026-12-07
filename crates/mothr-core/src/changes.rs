//! What a chat's checkout holds, read from git: every file that differs from where the chat's
//! work started, however it got there (the agent's edit tool, a shell command, a formatter, a
//! script). The Changes panel shows it beside the edits the agent reports, and remote clients
//! fetch it on demand.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GitFileStatus {
    Added,
    Modified,
    Deleted,
    Renamed,
}

/// One changed file of a checkout.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GitFile {
    /// Relative to the checkout, `/`-separated.
    pub path: String,
    /// Where a renamed file came from.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub old_path: Option<String>,
    pub status: GitFileStatus,
    pub added: usize,
    pub removed: usize,
    /// Not text: no lines to show.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub binary: bool,
    /// Git doesn't track it yet.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub untracked: bool,
    /// The permission bits changed, as `(old, new)` octal modes like `100644`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode: Option<(String, String)>,
    /// The patch was cut or left out because the file is large.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub clipped: bool,
    /// A git patch (`diff --git` header and hunks; just the header for a binary file, a mode
    /// change or a pure rename). Empty when patches weren't asked for or the file is too large.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub patch: String,
}

impl GitFile {
    /// The `+added −removed` counts of `files` together.
    pub fn total(files: &[GitFile]) -> crate::DiffStats {
        let mut total = crate::DiffStats::default();
        files.iter().for_each(|f| total.add(crate::DiffStats { added: f.added, removed: f.removed }));
        total
    }
}

/// What to read of a chat's checkout (see [`crate::HubApi::chat_changes`]).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ChangesQuery<'a> {
    /// Include each file's patch (else only the list with counts).
    pub patches: bool,
    /// Only this file (relative to the checkout), with its patch.
    pub only: Option<&'a str>,
    /// Only what isn't committed yet, even in a worktree (what a commit would take).
    pub uncommitted: bool,
}

/// The changed files of a chat's checkout.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct GitChanges {
    /// What the files are compared with: a worktree's base ("main"), else "HEAD" (the checkout's
    /// last commit).
    pub against: String,
    /// The checkout is a chat's own worktree, so every change in it is the chat's.
    #[serde(default)]
    pub worktree: bool,
    pub files: Vec<GitFile>,
    /// More changed files than are listed.
    #[serde(default)]
    pub omitted: usize,
}
