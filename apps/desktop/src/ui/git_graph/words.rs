//! What an action is called while it runs, once it is done and when it failed.

use mothr_git::{Action, OperationKind, ResetMode, Snapshot};

pub fn short(hash: &str) -> String {
    hash.chars().take(8).collect()
}

/// A hash short, a name as it is.
pub fn label(what: &str) -> String {
    if what.len() >= 40 && what.chars().all(|c| c.is_ascii_hexdigit()) { short(what) } else { what.to_string() }
}

pub fn count(n: usize, what: &str) -> String {
    format!("{n} {what}{}", if n == 1 { "" } else { "s" })
}

/// The checked-out branch, as a sentence calls it.
pub fn here(snap: &Snapshot) -> String {
    snap.branch.clone().unwrap_or_else(|| "the checked-out commit".into())
}

pub fn operation(kind: OperationKind) -> &'static str {
    match kind {
        OperationKind::Merge => "Merge",
        OperationKind::Rebase => "Rebase",
        OperationKind::CherryPick => "Cherry pick",
        OperationKind::Revert => "Revert",
    }
}

/// The action in three forms: "Merging x into y", "Merged x into y", "merge x into y".
struct Forms(&'static str, &'static str, &'static str, String);

fn forms(action: &Action, snap: &Snapshot) -> Forms {
    let here = here(snap);
    match action {
        Action::Checkout(t) => Forms("Checking out", "Checked out", "check out", label(t)),
        Action::CheckoutRemote { name, from } => Forms("Checking out", "Checked out", "check out", if from.ends_with(&format!("/{name}")) { name.clone() } else { format!("{from} as {name}") }),
        Action::CreateBranch { name, checkout, .. } => Forms("Creating", "Created", "create", format!("branch {name}{}", if *checkout { " and checking it out" } else { "" })),
        Action::RenameBranch { from, to } => Forms("Renaming", "Renamed", "rename", format!("{from} to {to}")),
        Action::DeleteBranch { name, .. } => Forms("Deleting", "Deleted", "delete", format!("branch {name}")),
        Action::DeleteRemoteBranch { remote, name } => Forms("Deleting", "Deleted", "delete", format!("{name} on {remote}")),
        Action::Merge { target, .. } => Forms("Merging", "Merged", "merge", format!("{} into {here}", label(target))),
        Action::Rebase(t) | Action::RebaseNow(t) => Forms("Rebasing", "Rebased", "rebase", format!("{here} onto {}", label(t))),
        Action::CherryPick { hash, .. } => Forms("Cherry-picking", "Cherry-picked", "cherry-pick", short(hash)),
        Action::Revert { hash, .. } => Forms("Reverting", "Reverted", "revert", short(hash)),
        Action::Drop(hash) => Forms("Dropping", "Dropped", "drop", short(hash)),
        Action::Reset { to, .. } if to == "HEAD" => Forms("Resetting", "Reset", "reset", "the uncommitted changes".into()),
        Action::Reset { to, mode } => Forms("Resetting", "Reset", "reset", format!("{here} to {}{}", label(to), if *mode == ResetMode::Hard { ", discarding changes" } else { "" })),
        Action::CreateTag { name, .. } => Forms("Adding", "Added", "add", format!("tag {name}")),
        Action::DeleteTag(t) => Forms("Deleting", "Deleted", "delete", format!("tag {t}")),
        Action::DeleteRemoteTag { remote, name } => Forms("Deleting", "Deleted", "delete", format!("tag {name} on {remote}")),
        Action::PushTag { name, remote } => Forms("Pushing", "Pushed", "push", format!("tag {name} to {remote}")),
        Action::Fetch => Forms("Fetching", "Fetched", "fetch", "from the remotes".into()),
        Action::Pull => Forms("Pulling", "Pulled", "pull", here),
        Action::PullInto { remote, branch, .. } => Forms("Pulling", "Pulled", "pull", if snap.branch.as_ref() == Some(branch) { format!("{branch} from {remote}") } else { format!("{remote}/{branch} into {here}") }),
        Action::FetchInto { remote, branch, local, .. } => Forms("Fetching", "Fetched", "fetch", format!("{remote}/{branch} into {local}")),
        Action::PushBranch { branch, remote, .. } => Forms("Pushing", "Pushed", "push", format!("{branch} to {remote}")),
        Action::StashPush { .. } => Forms("Stashing", "Stashed", "stash", "the uncommitted changes".into()),
        Action::StashApply { name, .. } => Forms("Applying", "Applied", "apply", name.clone()),
        Action::StashPop { name, .. } => Forms("Popping", "Popped", "pop", name.clone()),
        Action::StashDrop { name, .. } => Forms("Dropping", "Dropped", "drop", name.clone()),
        Action::StashBranch { name, branch, .. } => Forms("Creating", "Created", "create", format!("{branch} from {name}")),
        Action::Clean { .. } => Forms("Deleting", "Deleted", "delete", "the untracked files".into()),
        Action::Abort(kind) => Forms("Aborting", "Aborted", "abort", format!("the {}", operation(*kind).to_lowercase())),
        Action::Continue(kind) => Forms("Continuing", "Continued", "continue", format!("the {}", operation(*kind).to_lowercase())),
        Action::AddRemote { name, .. } => Forms("Adding", "Added", "add", format!("remote {name}")),
        Action::EditRemote { to, .. } => Forms("Saving", "Saved", "save", format!("remote {to}")),
        Action::DeleteRemote(name) => Forms("Removing", "Removed", "remove", format!("remote {name}")),
        Action::FetchRemote { remote, .. } => Forms("Fetching", "Fetched", "fetch", format!("from {remote}")),
        Action::Archive { what, .. } => Forms("Archiving", "Archived", "archive", label(what)),
        Action::DeleteBranches(n) => Forms("Deleting", "Deleted", "delete", if n.len() == 1 { "1 branch".into() } else { format!("{} branches", n.len()) }),
        Action::Carrying(a) => forms(a, snap),
    }
}

/// "Merging topic into main…"
pub fn doing(action: &Action, snap: &Snapshot) -> String {
    let f = forms(action, snap);
    format!("{} {}…", f.0, f.3)
}

/// `action` succeeded: the branch that is checked out from then on.
pub fn moved(action: &Action, snap: &mut Snapshot) {
    match action {
        // A commit or a tag is no branch.
        Action::Checkout(name) => snap.branch = snap.local(name).map(|b| b.name.clone()),
        Action::CheckoutRemote { name, .. } | Action::CreateBranch { name, checkout: true, .. } | Action::StashBranch { branch: name, .. } => snap.branch = Some(name.clone()),
        Action::RenameBranch { from, to } if snap.branch.as_ref() == Some(from) => snap.branch = Some(to.clone()),
        Action::Carrying(a) => moved(a, snap),
        _ => {}
    }
}

/// "Merged topic into main", for all of `actions`, begun on `branch`. With `unchanged`, the last
/// had nothing to do.
pub fn done(actions: &[Action], branch: Option<&str>, unchanged: bool) -> String {
    let mut at = Snapshot { branch: branch.map(str::to_string), ..Default::default() };
    let all: Vec<String> = actions
        .iter()
        .map(|a| {
            let f = forms(a, &at);
            // Any name will do for a branch here: it is only said.
            if let Action::Checkout(name) = a {
                at.branch = Some(label(name));
            } else {
                moved(a, &mut at);
            }
            format!("{} {}", f.1, f.3.replace(" and checking it out", ", checked out"))
        })
        .collect();
    let (said, end) = if unchanged { (&all[..all.len() - 1], "Already up to date") } else { (&all[..], "") };
    let mut out = String::new();
    for (i, s) in said.iter().enumerate() {
        if i == 0 {
            out.push_str(s);
        } else {
            let mut c = s.chars();
            out.push_str(if i + 1 == said.len() { " and " } else { ", " });
            out.extend(c.next().into_iter().flat_map(char::to_lowercase));
            out.push_str(c.as_str());
        }
    }
    if !out.is_empty() && !end.is_empty() {
        out.push_str(". ");
    }
    out + end
}

/// "Couldn't merge topic into main".
pub fn failed(action: &Action, snap: &Snapshot) -> String {
    let f = forms(action, snap);
    format!("Couldn't {} {}", f.2, f.3.replace(" and checking it out", ""))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sentences() {
        let snap = Snapshot { branch: Some("main".into()), ..Default::default() };
        let merge = Action::Merge { target: "topic".into(), no_ff: true, squash: false, no_commit: false };
        assert_eq!(doing(&merge, &snap), "Merging topic into main…");
        assert_eq!(failed(&merge, &snap), "Couldn't merge topic into main");
        let pull = Action::PullInto { remote: "origin".into(), branch: "topic".into(), no_ff: false, squash: false };
        let both = [Action::Checkout("topic".into()), pull];
        assert_eq!(done(&both, Some("main"), false), "Checked out topic and pulled topic from origin");
        assert_eq!(done(&both, Some("main"), true), "Checked out topic. Already up to date");
        assert_eq!(done(&both[1..], Some("main"), true), "Already up to date");
        assert_eq!(done(&[Action::Checkout("0123456789012345678901234567890123456789".into())], Some("main"), false), "Checked out 01234567");
    }
}
