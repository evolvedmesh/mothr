//! Pull requests as Mothr shows them: the one a chat opened (kept on the chat), and what the hub
//! learns about it from GitHub (checks, reviews) and from the chat's git checkout.

use crate::session::SessionId;
use serde::{Deserialize, Serialize};

/// Where a pull request is in its life.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PrState {
    #[default]
    Open,
    Draft,
    Merged,
    Closed,
}

impl PrState {
    /// Maps GitHub's `state` and `isDraft`.
    pub fn from_github(state: &str, draft: bool) -> Self {
        match state {
            "MERGED" => PrState::Merged,
            "CLOSED" => PrState::Closed,
            _ if draft => PrState::Draft,
            _ => PrState::Open,
        }
    }

    /// Still being worked on: checks and reviews are worth polling.
    pub fn is_live(self) -> bool {
        matches!(self, PrState::Open | PrState::Draft)
    }

    pub fn label(self) -> &'static str {
        match self {
            PrState::Open => "Open",
            PrState::Draft => "Draft",
            PrState::Merged => "Merged",
            PrState::Closed => "Closed",
        }
    }
}

/// The checks of a pull request, in one word.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ChecksState {
    /// None reported (yet).
    #[default]
    None,
    Pending,
    Passing,
    Failing,
}

impl ChecksState {
    /// A failing check wins, then a pending one.
    pub fn of(checks: &[PrCheck]) -> Self {
        if checks.iter().any(|c| c.state == CheckState::Failing) {
            ChecksState::Failing
        } else if checks.iter().any(|c| c.state == CheckState::Pending) {
            ChecksState::Pending
        } else if checks.iter().any(|c| c.state == CheckState::Passing) {
            ChecksState::Passing
        } else {
            ChecksState::None
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            ChecksState::None => "No checks",
            ChecksState::Pending => "Checks running",
            ChecksState::Passing => "Checks passing",
            ChecksState::Failing => "Checks failing",
        }
    }
}

/// The pull request a chat opened, kept with the chat. The hub refreshes it while the chat is
/// watched.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PullRequest {
    pub number: u64,
    pub url: String,
    pub state: PrState,
    #[serde(default)]
    pub checks: ChecksState,
    /// The branch it comes from.
    #[serde(default)]
    pub head: String,
    /// The branch it merges into.
    #[serde(default)]
    pub base: String,
}

/// One check (a workflow job or a commit status) of a pull request.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PrCheck {
    pub name: String,
    pub state: CheckState,
    /// The workflow it belongs to, when it has one.
    #[serde(default)]
    pub workflow: String,
    /// Where GitHub shows it.
    #[serde(default)]
    pub url: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CheckState {
    Passing,
    Failing,
    Pending,
    /// Skipped, neutral or cancelled: nothing to wait for or fix.
    Skipped,
}

impl CheckState {
    pub fn label(self) -> &'static str {
        match self {
            CheckState::Passing => "Passed",
            CheckState::Failing => "Failed",
            CheckState::Pending => "Running",
            CheckState::Skipped => "Skipped",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReviewDecision {
    /// Nothing asked for, or nothing yet.
    #[default]
    None,
    Approved,
    ChangesRequested,
    ReviewRequired,
}

impl ReviewDecision {
    pub fn from_github(s: &str) -> Self {
        match s {
            "APPROVED" => ReviewDecision::Approved,
            "CHANGES_REQUESTED" => ReviewDecision::ChangesRequested,
            "REVIEW_REQUIRED" => ReviewDecision::ReviewRequired,
            _ => ReviewDecision::None,
        }
    }

    pub fn label(self) -> Option<&'static str> {
        match self {
            ReviewDecision::None => None,
            ReviewDecision::Approved => Some("Approved"),
            ReviewDecision::ChangesRequested => Some("Changes requested"),
            ReviewDecision::ReviewRequired => Some("Review required"),
        }
    }
}

/// One comment of a review thread.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ThreadComment {
    pub author: String,
    pub body: String,
    #[serde(default)]
    pub url: String,
}

/// A conversation on a pull request: on a line of a file, or (no path) a review or comment on
/// the pull request as a whole.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReviewThread {
    /// GitHub's id for it; what "send these to the agent" names.
    pub id: String,
    #[serde(default)]
    pub path: Option<String>,
    #[serde(default)]
    pub line: Option<u32>,
    #[serde(default)]
    pub resolved: bool,
    /// The code it was about has changed since.
    #[serde(default)]
    pub outdated: bool,
    pub comments: Vec<ThreadComment>,
}

impl ReviewThread {
    /// "src/lib.rs:42", "src/lib.rs" or "Pull request".
    pub fn place(&self) -> String {
        match (&self.path, self.line) {
            (Some(p), Some(l)) => format!("{p}:{l}"),
            (Some(p), None) => p.clone(),
            _ => "Pull request".into(),
        }
    }
}

/// How a pull request can be merged.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MergeMethod {
    Squash,
    Merge,
    Rebase,
}

impl MergeMethod {
    pub const ALL: [MergeMethod; 3] = [MergeMethod::Squash, MergeMethod::Merge, MergeMethod::Rebase];

    pub fn label(self) -> &'static str {
        match self {
            MergeMethod::Squash => "Squash and merge",
            MergeMethod::Merge => "Create a merge commit",
            MergeMethod::Rebase => "Rebase and merge",
        }
    }

    /// The `gh pr merge` flag.
    pub fn flag(self) -> &'static str {
        match self {
            MergeMethod::Squash => "--squash",
            MergeMethod::Merge => "--merge",
            MergeMethod::Rebase => "--rebase",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Mergeable {
    #[default]
    Unknown,
    Clean,
    Conflicting,
}

/// What GitHub says about a pull request now.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PrDetails {
    pub number: u64,
    pub title: String,
    pub url: String,
    pub state: PrState,
    #[serde(default)]
    pub head: String,
    #[serde(default)]
    pub base: String,
    #[serde(default)]
    pub checks: Vec<PrCheck>,
    #[serde(default)]
    pub review: ReviewDecision,
    #[serde(default)]
    pub threads: Vec<ReviewThread>,
    #[serde(default)]
    pub mergeable: Mergeable,
    /// What the repo allows; empty until known.
    #[serde(default)]
    pub merge_methods: Vec<MergeMethod>,
}

impl PrDetails {
    pub fn checks_state(&self) -> ChecksState {
        ChecksState::of(&self.checks)
    }

    pub fn failing(&self) -> impl Iterator<Item = &PrCheck> {
        self.checks.iter().filter(|c| c.state == CheckState::Failing)
    }

    /// Threads someone still has to answer.
    pub fn open_threads(&self) -> impl Iterator<Item = &ReviewThread> {
        self.threads.iter().filter(|t| !t.resolved)
    }

    /// What the chat keeps of it. A merged or closed pull request keeps no checks: they no
    /// longer matter, and clients show its state instead.
    pub fn summary(&self) -> PullRequest {
        let checks = if self.state.is_live() { self.checks_state() } else { ChecksState::None };
        PullRequest { number: self.number, url: self.url.clone(), state: self.state, checks, head: self.head.clone(), base: self.base.clone() }
    }
}

/// The chat's git checkout, as far as shipping it goes.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct GitState {
    /// The branch checked out; None on a detached HEAD.
    #[serde(default)]
    pub branch: Option<String>,
    /// What the repo calls its main branch.
    #[serde(default)]
    pub default_branch: Option<String>,
    /// Where a pull request from here goes: the worktree's base, else the default branch.
    #[serde(default)]
    pub base: Option<String>,
    /// There is an `origin` to push to.
    #[serde(default)]
    pub remote: bool,
    /// The remote is a GitHub repo ("owner/name").
    #[serde(default)]
    pub github: Option<String>,
    /// Files with changes that aren't committed (new files too).
    #[serde(default)]
    pub uncommitted: usize,
    /// Commits the remote doesn't have; all the branch's own commits when it isn't pushed yet.
    #[serde(default)]
    pub unpushed: usize,
    /// The branch has been pushed (it has an upstream).
    #[serde(default)]
    pub pushed: bool,
    /// A name for the branch to start when the chat sits on the main branch ("mothr/fix-login").
    #[serde(default)]
    pub suggested_branch: String,
}

impl GitState {
    /// The checkout sits on the repo's main branch, where Mothr offers a branch first.
    pub fn on_default_branch(&self) -> bool {
        match (&self.branch, &self.default_branch) {
            (Some(b), Some(d)) => b == d,
            _ => false,
        }
    }
}

/// Everything the PR panel of a chat shows.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PrStatus {
    pub chat: SessionId,
    #[serde(default)]
    pub git: GitState,
    /// The chat's pull request, once it has one.
    #[serde(default)]
    pub pr: Option<PrDetails>,
    /// Why GitHub couldn't be read, in plain words.
    #[serde(default)]
    pub error: Option<String>,
}

/// What a drafted text is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PrDraftKind {
    Commit,
    PullRequest,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn check(state: CheckState) -> PrCheck {
        PrCheck { name: "build".into(), state, workflow: String::new(), url: String::new() }
    }

    #[test]
    fn checks_collapse_to_one_word() {
        assert_eq!(ChecksState::of(&[]), ChecksState::None);
        assert_eq!(ChecksState::of(&[check(CheckState::Skipped)]), ChecksState::None);
        assert_eq!(ChecksState::of(&[check(CheckState::Passing), check(CheckState::Pending)]), ChecksState::Pending);
        assert_eq!(ChecksState::of(&[check(CheckState::Passing), check(CheckState::Skipped)]), ChecksState::Passing);
        assert_eq!(ChecksState::of(&[check(CheckState::Pending), check(CheckState::Failing)]), ChecksState::Failing);
    }

    #[test]
    fn a_finished_pull_request_keeps_no_checks() {
        let mut d = PrDetails {
            number: 1,
            title: "t".into(),
            url: "u".into(),
            state: PrState::Open,
            head: String::new(),
            base: String::new(),
            checks: vec![check(CheckState::Failing)],
            review: ReviewDecision::None,
            threads: vec![],
            mergeable: Mergeable::default(),
            merge_methods: vec![],
        };
        assert_eq!(d.summary().checks, ChecksState::Failing);
        for state in [PrState::Merged, PrState::Closed] {
            d.state = state;
            assert_eq!(d.summary().checks, ChecksState::None);
        }
    }

    #[test]
    fn states_map_from_github() {
        assert_eq!(PrState::from_github("OPEN", true), PrState::Draft);
        assert_eq!(PrState::from_github("OPEN", false), PrState::Open);
        assert_eq!(PrState::from_github("MERGED", false), PrState::Merged);
        assert_eq!(PrState::from_github("CLOSED", true), PrState::Closed);
        assert_eq!(ReviewDecision::from_github("CHANGES_REQUESTED"), ReviewDecision::ChangesRequested);
        assert_eq!(ReviewDecision::from_github(""), ReviewDecision::None);
    }

    #[test]
    fn a_thread_says_where_it_is() {
        let t = |path: Option<&str>, line| ReviewThread { id: "t".into(), path: path.map(Into::into), line, resolved: false, outdated: false, comments: vec![] };
        assert_eq!(t(Some("src/a.rs"), Some(7)).place(), "src/a.rs:7");
        assert_eq!(t(Some("src/a.rs"), None).place(), "src/a.rs");
        assert_eq!(t(None, None).place(), "Pull request");
    }

    #[test]
    fn a_chat_saved_before_pull_requests_loads() {
        use crate::{AgentKind, PermissionMode, SessionKind, SessionMeta};
        let mut m = SessionMeta::new(AgentKind::ClaudeCode, SessionKind::Chat, "/repo".into(), PermissionMode::Ask);
        assert_eq!(m.pr, None);
        let mut json = serde_json::to_value(&m).unwrap();
        // Nothing is written for a chat without one, so older apps ignore it.
        assert!(json.get("pr").is_none());
        json.as_object_mut().unwrap().remove("pr");
        assert_eq!(serde_json::from_value::<SessionMeta>(json).unwrap().pr, None);
        m.pr = Some(PullRequest { number: 3, url: "https://github.com/a/b/pull/3".into(), state: PrState::Draft, checks: ChecksState::Pending, head: "mothr/x".into(), base: "dev".into() });
        let back: SessionMeta = serde_json::from_str(&serde_json::to_string(&m).unwrap()).unwrap();
        assert_eq!(back.pr, m.pr);
        // A bare minimum from a future or hand-written file still loads.
        let bare: PullRequest = serde_json::from_str(r#"{"number":1,"url":"u","state":"merged"}"#).unwrap();
        assert_eq!(bare.checks, ChecksState::None);
    }
}
