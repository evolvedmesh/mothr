//! A chat's pull request as the phone shows it: the chip in the chat list and header, and the
//! panel with checks, review comments and the steps that get the chat's work out.

use crate::model::Store;
use mothr_core::{ChecksState, CheckState, MergeMethod, Mergeable, PrDraftKind, PrState, PullRequest, SessionId};

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum PrStateView {
    Open,
    Draft,
    Merged,
    Closed,
}

/// How the checks of a pull request (or one of them) stand.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum PrChecksView {
    /// None, or skipped.
    None,
    Pending,
    Passing,
    Failing,
}

/// The one-line state of a chat's pull request.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct PrChipView {
    pub number: u64,
    pub url: String,
    pub state: PrStateView,
    pub checks: PrChecksView,
}

#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct PrCheckView {
    pub name: String,
    pub workflow: String,
    pub state: PrChecksView,
    pub url: String,
}

#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct ThreadCommentView {
    pub author: String,
    pub body: String,
    pub url: String,
}

/// A conversation on the pull request: on a line of a file, or on the pull request as a whole.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct ReviewThreadView {
    /// What `MothrClient::send_review_comments` takes.
    pub id: String,
    /// "src/lib.rs:42", or "Pull request".
    pub place: String,
    pub resolved: bool,
    pub outdated: bool,
    pub comments: Vec<ThreadCommentView>,
}

/// A way to merge, as the repo allows it.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct MergeMethodView {
    /// "squash", "merge" or "rebase": what `MothrClient::merge_pr` takes.
    pub id: String,
    pub label: String,
}

#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct PrDetailsView {
    pub chip: PrChipView,
    pub title: String,
    /// The branch it comes from and the one it merges into.
    pub head: String,
    pub base: String,
    pub checks: Vec<PrCheckView>,
    /// "Approved", "Changes requested", "Review required"; None when nobody has to decide.
    pub review: Option<String>,
    pub threads: Vec<ReviewThreadView>,
    /// The branch can't merge as it is.
    pub conflicts: bool,
    /// What the repo allows; empty until known.
    pub merge_methods: Vec<MergeMethodView>,
}

/// What the desktop knows of a chat's pull request and its checkout.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct PrPanelView {
    pub chat_id: String,
    pub branch: Option<String>,
    /// Where a new pull request would go.
    pub base: Option<String>,
    /// The checkout is on the repo's main branch, where a branch comes first.
    pub on_default_branch: bool,
    pub suggested_branch: String,
    /// Files with changes that aren't committed.
    pub uncommitted: u32,
    /// Commits the remote doesn't have yet.
    pub unpushed: u32,
    pub pushed: bool,
    pub has_remote: bool,
    pub on_github: bool,
    /// Why GitHub couldn't be read, in plain words.
    pub error: Option<String>,
    pub pr: Option<PrDetailsView>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum PrDraftKindView {
    Commit,
    PullRequest,
}

/// A text the desktop drafted (see `MothrClient::draft_pr_text`).
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct PrDraftView {
    /// Goes up with each draft, so a screen can tell a new one from the one it showed.
    pub seq: u32,
    pub kind: PrDraftKindView,
    pub title: String,
    pub body: String,
    /// A model wrote it; otherwise it is what the desktop could fill in itself.
    pub generated: bool,
    pub error: Option<String>,
}

pub(crate) fn chip(p: &PullRequest) -> PrChipView {
    PrChipView {
        number: p.number,
        url: p.url.clone(),
        state: match p.state {
            PrState::Open => PrStateView::Open,
            PrState::Draft => PrStateView::Draft,
            PrState::Merged => PrStateView::Merged,
            PrState::Closed => PrStateView::Closed,
        },
        // A merged or closed pull request has nothing left to watch: its checks no longer count.
        checks: match p.checks {
            _ if !p.state.is_live() => PrChecksView::None,
            ChecksState::None => PrChecksView::None,
            ChecksState::Pending => PrChecksView::Pending,
            ChecksState::Passing => PrChecksView::Passing,
            ChecksState::Failing => PrChecksView::Failing,
        },
    }
}

fn check_state(s: CheckState) -> PrChecksView {
    match s {
        CheckState::Passing => PrChecksView::Passing,
        CheckState::Failing => PrChecksView::Failing,
        CheckState::Pending => PrChecksView::Pending,
        CheckState::Skipped => PrChecksView::None,
    }
}

/// The name a merge method goes by in `MergeMethodView::id`.
fn method_id(m: MergeMethod) -> &'static str {
    match m {
        MergeMethod::Squash => "squash",
        MergeMethod::Merge => "merge",
        MergeMethod::Rebase => "rebase",
    }
}

pub(crate) fn parse_method(id: &str) -> Option<MergeMethod> {
    MergeMethod::ALL.into_iter().find(|m| method_id(*m) == id)
}

pub(crate) fn draft_view(seq: u32, what: PrDraftKind, title: String, body: String, generated: bool, error: Option<String>) -> PrDraftView {
    let kind = match what {
        PrDraftKind::Commit => PrDraftKindView::Commit,
        PrDraftKind::PullRequest => PrDraftKindView::PullRequest,
    };
    PrDraftView { seq, kind, title, body, generated, error }
}

impl Store {
    /// A chat's pull request and checkout, once the desktop has said.
    pub fn pr_panel(&self, id: SessionId) -> Option<PrPanelView> {
        let st = self.pull_requests.get(&id)?;
        let g = &st.git;
        let pr = st.pr.as_ref().map(|d| PrDetailsView {
            chip: chip(&d.summary()),
            title: d.title.clone(),
            head: d.head.clone(),
            base: d.base.clone(),
            checks: d.checks.iter().map(|c| PrCheckView { name: c.name.clone(), workflow: c.workflow.clone(), state: check_state(c.state), url: c.url.clone() }).collect(),
            review: d.review.label().map(str::to_string),
            threads: d
                .threads
                .iter()
                .map(|t| ReviewThreadView {
                    id: t.id.clone(),
                    place: t.place(),
                    resolved: t.resolved,
                    outdated: t.outdated,
                    comments: t.comments.iter().map(|c| ThreadCommentView { author: c.author.clone(), body: c.body.clone(), url: c.url.clone() }).collect(),
                })
                .collect(),
            conflicts: d.mergeable == Mergeable::Conflicting,
            merge_methods: d.merge_methods.iter().map(|m| MergeMethodView { id: method_id(*m).into(), label: m.label().into() }).collect(),
        });
        Some(PrPanelView {
            chat_id: id.to_string(),
            branch: g.branch.clone(),
            base: g.base.clone(),
            on_default_branch: g.on_default_branch(),
            suggested_branch: g.suggested_branch.clone(),
            uncommitted: g.uncommitted as u32,
            unpushed: g.unpushed as u32,
            pushed: g.pushed,
            has_remote: g.remote,
            on_github: g.github.is_some(),
            error: st.error.clone(),
            pr,
        })
    }

    /// The last text the desktop drafted for the chat.
    pub fn pr_draft(&self, id: SessionId) -> Option<PrDraftView> {
        self.pr_drafts.get(&id).cloned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_merged_chip_shows_no_checks() {
        let mut p = PullRequest { number: 1, url: "u".into(), state: PrState::Open, checks: ChecksState::Failing, head: String::new(), base: String::new() };
        assert!(matches!(chip(&p).checks, PrChecksView::Failing));
        p.state = PrState::Merged;
        assert!(matches!(chip(&p).checks, PrChecksView::None));
    }

    #[test]
    fn merge_methods_round_trip() {
        for m in MergeMethod::ALL {
            assert_eq!(parse_method(method_id(m)), Some(m));
        }
        assert_eq!(parse_method("fast-forward"), None);
    }
}
