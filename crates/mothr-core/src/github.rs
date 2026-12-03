//! GitHub Actions as Mothr shows them: the state of the `gh` CLI and the workflow runs of a repo.

use serde::{Deserialize, Serialize};
use std::path::PathBuf;

/// What Mothr knows about the `gh` CLI on this machine.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum GithubStatus {
    /// Not checked yet.
    #[default]
    Unknown,
    /// `gh` isn't installed.
    Missing,
    /// `gh` is installed but not signed in.
    SignedOut,
    /// Signed in, but the token lacks scopes Mothr needs to read workflow runs.
    NeedsAccess { user: String, missing: Vec<String> },
    Ready { user: String },
}

impl GithubStatus {
    pub fn is_ready(&self) -> bool {
        matches!(self, GithubStatus::Ready { .. })
    }
}

/// A sign-in the user has to finish in the browser (`gh auth login --web`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GithubAuthFlow {
    /// The one-time code to enter at `url`; empty until `gh` has printed it.
    pub code: String,
    pub url: String,
    /// What this is for: "Sign in" or "Grant access".
    pub purpose: String,
}

/// Where a run is, reduced to what Mothr shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RunState {
    Queued,
    Running,
    Success,
    Failure,
    Cancelled,
    #[default]
    Other,
}

impl RunState {
    /// Maps GitHub's `status` and `conclusion`.
    pub fn from_github(status: &str, conclusion: &str) -> Self {
        match status {
            "queued" | "waiting" | "pending" | "requested" => RunState::Queued,
            "in_progress" => RunState::Running,
            _ => match conclusion {
                "success" => RunState::Success,
                "failure" | "timed_out" | "startup_failure" | "action_required" => RunState::Failure,
                "cancelled" => RunState::Cancelled,
                _ => RunState::Other,
            },
        }
    }

    /// Still queued or running.
    pub fn is_active(self) -> bool {
        matches!(self, RunState::Queued | RunState::Running)
    }

    pub fn label(self) -> &'static str {
        match self {
            RunState::Queued => "Queued",
            RunState::Running => "Running",
            RunState::Success => "Passed",
            RunState::Failure => "Failed",
            RunState::Cancelled => "Cancelled",
            RunState::Other => "Finished",
        }
    }
}

/// One run of a workflow.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkflowRun {
    pub id: u64,
    /// The workflow's name ("CI").
    pub workflow: String,
    /// The commit or pull request title the run is for.
    pub title: String,
    pub branch: String,
    pub sha: String,
    /// "push", "pull_request", "schedule" …
    pub event: String,
    pub state: RunState,
    pub url: String,
    #[serde(default)]
    pub started_at: Option<chrono::DateTime<chrono::Utc>>,
    #[serde(default)]
    pub updated_at: Option<chrono::DateTime<chrono::Utc>>,
}

/// The newest workflow runs of one repo.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct RepoRuns {
    /// The folder on this machine.
    pub project: PathBuf,
    /// "owner/name" on GitHub.
    pub repo: String,
    /// Newest first.
    #[serde(default)]
    pub runs: Vec<WorkflowRun>,
    /// Why the runs couldn't be read (no access, no Actions), in plain words.
    #[serde(default)]
    pub error: Option<String>,
}

impl RepoRuns {
    pub fn active(&self) -> impl Iterator<Item = &WorkflowRun> {
        self.runs.iter().filter(|r| r.state.is_active())
    }
}

/// Everything GitHub, for the snapshot a late joiner gets.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct GithubSnapshot {
    pub status: GithubStatus,
    pub repos: Vec<RepoRuns>,
    #[serde(default)]
    pub auth: Option<GithubAuthFlow>,
}

/// The "owner/name" in a GitHub remote URL (https, ssh or scp-like), if it is one.
pub fn parse_github_remote(url: &str) -> Option<String> {
    let url = url.trim();
    let rest = ["https://", "http://", "ssh://", "git://"]
        .iter()
        .find_map(|p| url.strip_prefix(p))
        .map(|r| r.split_once('@').map_or(r, |(_, h)| h))
        .or_else(|| url.strip_prefix("git@"))?;
    let path = rest.strip_prefix("github.com")?;
    let path = path.strip_prefix([':', '/'])?;
    let path = path.trim_end_matches('/').trim_end_matches(".git");
    let mut parts = path.split('/');
    let (owner, name) = (parts.next()?, parts.next()?);
    if parts.next().is_some() || owner.is_empty() || name.is_empty() {
        return None;
    }
    Some(format!("{owner}/{name}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remotes() {
        for u in [
            "https://github.com/acme/widgets.git",
            "https://github.com/acme/widgets",
            "git@github.com:acme/widgets.git",
            "ssh://git@github.com/acme/widgets.git",
            "https://user:tok@github.com/acme/widgets.git\n",
        ] {
            assert_eq!(parse_github_remote(u).as_deref(), Some("acme/widgets"), "{u}");
        }
        assert_eq!(parse_github_remote("https://gitlab.com/acme/widgets.git"), None);
        assert_eq!(parse_github_remote("https://github.com/acme"), None);
        assert_eq!(parse_github_remote("https://github.com.evil.com/acme/w"), None);
        assert_eq!(parse_github_remote("https://github.com.evil.com/acme"), None);
    }

    #[test]
    fn run_states() {
        assert_eq!(RunState::from_github("completed", "success"), RunState::Success);
        assert_eq!(RunState::from_github("completed", "timed_out"), RunState::Failure);
        assert_eq!(RunState::from_github("in_progress", ""), RunState::Running);
        assert!(RunState::from_github("queued", "").is_active());
        assert!(!RunState::from_github("completed", "skipped").is_active());
    }
}
