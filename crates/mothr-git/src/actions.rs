//! What the git graph's menus do to a repo.

use crate::run::{git, git_act};
use crate::{check_hash, check_ref, fetch};
use anyhow::{Result, bail};
use std::path::Path;

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum ResetMode {
    Soft,
    Mixed,
    Hard,
}

fn yes() -> bool {
    true
}

/// What the commit, branch and tag menus do. Fields added after 0.6 have a default, so a desktop
/// and a hub of different versions still understand each other.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Action {
    /// A branch, a tag or a commit (detached HEAD). A remote branch's short name checks out a
    /// local branch tracking it.
    Checkout(String),
    /// Make the local branch `name` from `from` (`origin/topic`), tracking it, and check it out.
    CheckoutRemote { name: String, from: String },
    CreateBranch {
        name: String,
        at: String,
        checkout: bool,
        /// Move the branch if there is one with this name.
        #[serde(default)]
        replace: bool,
    },
    RenameBranch { from: String, to: String },
    /// Delete a local branch (`force`: even with commits that aren't merged), and its branch on
    /// `remote` too when given.
    DeleteBranch { name: String, force: bool, remote: Option<String> },
    DeleteRemoteBranch { remote: String, name: String },
    /// Merge this branch or commit into the checked-out branch.
    Merge {
        target: String,
        /// Always a merge commit.
        no_ff: bool,
        /// One ordinary commit with all the changes instead of a merge.
        #[serde(default)]
        squash: bool,
        /// Stop before committing, with the result staged.
        #[serde(default)]
        no_commit: bool,
    },
    /// Rebase the checked-out branch onto this.
    Rebase(String),
    /// The same, with the time of the rebase as the commits' date.
    RebaseNow(String),
    /// `mainline` picks the parent to diff a merge commit against.
    CherryPick {
        hash: String,
        record_origin: bool,
        mainline: Option<u8>,
        #[serde(default)]
        no_commit: bool,
    },
    Revert { hash: String, mainline: Option<u8> },
    /// Take a commit out of the checked-out branch.
    Drop(String),
    /// Move the checked-out branch to this commit.
    Reset { to: String, mode: ResetMode },
    CreateTag {
        name: String,
        at: String,
        /// Push it to origin.
        push: bool,
        /// An annotated tag, with this message (it can be empty).
        #[serde(default)]
        message: Option<String>,
        #[serde(default)]
        replace: bool,
    },
    DeleteTag(String),
    DeleteRemoteTag { remote: String, name: String },
    PushTag { name: String, remote: String },
    Fetch,
    Pull,
    /// Pull a remote's branch into the checked-out branch.
    PullInto {
        remote: String,
        branch: String,
        #[serde(default)]
        no_ff: bool,
        #[serde(default)]
        squash: bool,
    },
    /// Bring a local branch that isn't checked out up to its remote branch. It has to be a
    /// fast-forward, or `force`.
    FetchInto { remote: String, branch: String, local: String, force: bool },
    /// Push a branch; `force` uses `--force-with-lease`, `overwrite` plain `--force`.
    PushBranch {
        branch: String,
        remote: String,
        force: bool,
        #[serde(default)]
        overwrite: bool,
        #[serde(default = "yes")]
        set_upstream: bool,
    },
    /// Stash the uncommitted changes.
    StashPush { message: String, untracked: bool },
    /// The stash is named by its hash too: `stash@{1}` is another one after a drop elsewhere.
    StashApply { name: String, hash: String, index: bool },
    StashPop { name: String, hash: String, index: bool },
    StashDrop { name: String, hash: String },
    StashBranch { name: String, hash: String, branch: String },
    /// Delete the untracked files (and folders).
    Clean { folders: bool },
    /// Give up the merge, rebase, … that stopped halfway, or go on with it.
    Abort(OperationKind),
    Continue(OperationKind),
    AddRemote { name: String, url: String },
    EditRemote { name: String, to: String, url: String },
    DeleteRemote(String),
    FetchRemote { remote: String, prune: bool },
    /// Do this with the uncommitted changes out of the way: stash them, act, put them back.
    Carrying(Box<Action>),
    /// A zip of the tree at this ref.
    Archive { what: String, path: std::path::PathBuf },
    /// Delete these local branches (the clean-up).
    DeleteBranches(Vec<String>),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum OperationKind {
    Merge,
    Rebase,
    CherryPick,
    Revert,
}

impl OperationKind {
    fn command(self) -> &'static str {
        match self {
            OperationKind::Merge => "merge",
            OperationKind::Rebase => "rebase",
            OperationKind::CherryPick => "cherry-pick",
            OperationKind::Revert => "revert",
        }
    }
}

/// Something that stopped halfway, usually on conflicts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Operation {
    pub kind: OperationKind,
    /// Files with conflicts left.
    pub conflicts: usize,
}

/// What is going on in `repo`, if something is.
pub fn operation(repo: &Path) -> Option<Operation> {
    let dir = git(repo, &["rev-parse", "--absolute-git-dir"]).ok()?;
    let dir = Path::new(dir.trim());
    let kind = if dir.join("rebase-merge").is_dir() || dir.join("rebase-apply").is_dir() {
        OperationKind::Rebase
    } else if dir.join("MERGE_HEAD").is_file() {
        OperationKind::Merge
    } else if dir.join("CHERRY_PICK_HEAD").is_file() {
        OperationKind::CherryPick
    } else if dir.join("REVERT_HEAD").is_file() {
        OperationKind::Revert
    } else {
        return None;
    };
    let conflicts = git(repo, &["diff", "--name-only", "--diff-filter=U"]).map(|o| o.lines().count()).unwrap_or(0);
    Some(Operation { kind, conflicts })
}

impl Action {
    /// Whether it can lose work or rewrite history (the UI shows it in red and asks).
    pub fn destructive(&self) -> bool {
        if let Action::Carrying(a) = self {
            return a.destructive();
        }
        matches!(
            self,
            Action::DeleteBranch { .. }
                | Action::DeleteRemoteBranch { .. }
                | Action::Reset { mode: ResetMode::Hard, .. }
                | Action::Rebase(_)
                | Action::RebaseNow(_)
                | Action::Drop(_)
                | Action::PushBranch { force: true, .. }
                | Action::PushBranch { overwrite: true, .. }
                | Action::FetchInto { force: true, .. }
                | Action::DeleteTag(_)
                | Action::DeleteRemoteTag { .. }
                | Action::DeleteBranches(_)
                | Action::StashDrop { .. }
                | Action::Clean { .. }
                | Action::DeleteRemote(_)
        )
    }
}

/// `stash@{N}`, and that it still is the stash with this hash.
fn check_stash(repo: &Path, name: &str, hash: &str) -> Result<()> {
    check_hash(hash)?;
    let n = name.strip_prefix("stash@{").and_then(|r| r.strip_suffix('}'));
    if !n.is_some_and(|n| !n.is_empty() && n.chars().all(|c| c.is_ascii_digit())) {
        bail!("not a stash: {name:?}");
    }
    if git(repo, &["rev-parse", "--verify", "--quiet", name]).is_ok_and(|h| h.trim() == hash) {
        Ok(())
    } else {
        bail!("The stashes changed in the meantime: {name} is another one now. Try again.")
    }
}

/// An address for a remote: anything git takes, except what it would read as an option.
fn check_url(url: &str) -> Result<()> {
    if url.is_empty() || url.starts_with('-') || url.contains(['\0', '\n']) {
        bail!("not an address for a remote: {url:?}");
    }
    Ok(())
}

/// Do `action` in `repo`; the message is git's own output.
pub fn perform(repo: &Path, action: &Action) -> Result<String> {
    let run = |args: &[&str]| git_act(repo, args);
    let refs = |names: &[&str]| names.iter().try_for_each(|n| check_ref(n));
    // `git x [flags that are on] rest`.
    let with = |cmd: &[&str], flags: &[(bool, &'static str)], rest: &[&str]| {
        let args: Vec<&str> = cmd.iter().copied().chain(flags.iter().filter(|f| f.0).map(|f| f.1)).chain(rest.iter().copied()).collect();
        git_act(repo, &args)
    };
    let parent = |m: &Option<u8>| m.map(|m| format!("-m{m}"));
    match action {
        Action::Checkout(t) => {
            refs(&[t])?;
            // The dashes: a branch, never a file with that name.
            run(&["checkout", t, "--"])
        }
        Action::CheckoutRemote { name, from } => {
            refs(&[name, from])?;
            run(&["checkout", "-b", name, "--track", from])
        }
        Action::CreateBranch { name, at, checkout, replace } => {
            refs(&[name, at])?;
            match (checkout, replace) {
                (true, _) => run(&["checkout", if *replace { "-B" } else { "-b" }, name, at]),
                (false, true) => run(&["branch", "-f", name, at]),
                (false, false) => run(&["branch", name, at]),
            }
        }
        Action::RenameBranch { from, to } => {
            refs(&[from, to])?;
            run(&["branch", "-m", from, to])
        }
        Action::DeleteBranch { name, force, remote } => {
            refs(&[name])?;
            let out = run(&["branch", if *force { "-D" } else { "-d" }, name])?;
            match remote {
                Some(r) => {
                    refs(&[r])?;
                    Ok(format!("{out}\n{}", run(&["push", r, "--delete", name])?))
                }
                None => Ok(out),
            }
        }
        Action::DeleteRemoteBranch { remote, name } => {
            refs(&[remote, name])?;
            let gone = |text: &str| text.contains("remote ref does not exist");
            match run(&["push", remote, "--delete", name]) {
                // Someone deleted it already: only the copy here is left.
                Err(e) if gone(&e.to_string()) => run(&["branch", "-d", "-r", &format!("{remote}/{name}")]),
                r => r,
            }
        }
        Action::Merge { target, no_ff, squash, no_commit } => {
            refs(&[target])?;
            // git refuses --squash with --no-ff.
            let out = with(&["merge", "--no-edit"], &[(*squash, "--squash"), (*no_ff && !squash, "--no-ff"), (*no_commit, "--no-commit")], &[target])?;
            if *squash && !no_commit { commit_squashed(repo, &format!("Merge {} '{target}'", kind_of(repo, target)), out) } else { Ok(out) }
        }
        Action::Rebase(t) => {
            refs(&[t])?;
            run(&["rebase", t])
        }
        Action::RebaseNow(t) => {
            refs(&[t])?;
            run(&["rebase", "--ignore-date", t])
        }
        Action::CherryPick { hash, record_origin, mainline, no_commit } => {
            check_hash(hash)?;
            let m = parent(mainline);
            with(&["cherry-pick"], &[(*record_origin, "-x"), (*no_commit, "--no-commit")], &m.iter().map(String::as_str).chain([hash.as_str()]).collect::<Vec<_>>())
        }
        Action::Revert { hash, mainline } => {
            check_hash(hash)?;
            let m = parent(mainline);
            with(&["revert", "--no-edit"], &[], &m.iter().map(String::as_str).chain([hash.as_str()]).collect::<Vec<_>>())
        }
        Action::Drop(hash) => {
            check_hash(hash)?;
            run(&["rebase", "--onto", &format!("{hash}^"), hash])
        }
        Action::Reset { to, mode } => {
            refs(&[to])?;
            run(&["reset", match mode { ResetMode::Soft => "--soft", ResetMode::Mixed => "--mixed", ResetMode::Hard => "--hard" }, to])
        }
        Action::CreateTag { name, at, push, message, replace } => {
            refs(&[name, at])?;
            let out = match message {
                Some(m) => with(&["tag", "-a"], &[(*replace, "-f")], &["-m", m, name, at])?,
                None => with(&["tag"], &[(*replace, "-f")], &[name, at])?,
            };
            if *push {
                run(&["push", "origin", &format!("refs/tags/{name}")])?;
                return Ok(format!("Tagged {name} and pushed it"));
            }
            Ok(out)
        }
        Action::DeleteTag(t) => {
            refs(&[t])?;
            run(&["tag", "-d", t])
        }
        Action::DeleteRemoteTag { remote, name } => {
            refs(&[remote, name])?;
            run(&["push", remote, "--delete", &format!("refs/tags/{name}")])
        }
        Action::PushTag { name, remote } => {
            refs(&[name, remote])?;
            run(&["push", remote, &format!("refs/tags/{name}")])
        }
        Action::Fetch => fetch(repo),
        Action::Pull => run(&["pull", "--ff-only"]),
        Action::PullInto { remote, branch, no_ff, squash } => {
            refs(&[remote, branch])?;
            let out = with(&["pull", "--no-rebase", "--no-edit"], &[(*squash, "--squash"), (*no_ff && !squash, "--no-ff")], &[remote, branch])?;
            if *squash { commit_squashed(repo, &format!("Merge branch '{remote}/{branch}'"), out) } else { Ok(out) }
        }
        Action::FetchInto { remote, branch, local, force } => {
            refs(&[remote, branch, local])?;
            with(&["fetch"], &[(*force, "-f")], &[remote, &format!("{branch}:{local}")])
        }
        Action::PushBranch { branch, remote, force, overwrite, set_upstream } => {
            refs(&[branch, remote])?;
            with(&["push"], &[(*set_upstream, "--set-upstream"), (*force && !overwrite, "--force-with-lease"), (*overwrite, "--force")], &[remote, branch])
        }
        Action::StashPush { message, untracked } => {
            let m = ["-m", message.as_str()];
            with(&["stash", "push"], &[(*untracked, "--include-untracked")], if message.trim().is_empty() { &[] } else { &m })
        }
        Action::StashApply { name, hash, index } => {
            check_stash(repo, name, hash)?;
            with(&["stash", "apply"], &[(*index, "--index")], &[name])
        }
        Action::StashPop { name, hash, index } => {
            check_stash(repo, name, hash)?;
            with(&["stash", "pop"], &[(*index, "--index")], &[name])
        }
        Action::StashDrop { name, hash } => {
            check_stash(repo, name, hash)?;
            run(&["stash", "drop", name])
        }
        Action::StashBranch { name, hash, branch } => {
            check_stash(repo, name, hash)?;
            refs(&[branch])?;
            run(&["stash", "branch", branch, name])
        }
        Action::Clean { folders } => with(&["clean", "-f"], &[(*folders, "-d")], &[]),
        Action::Abort(kind) => run(&[kind.command(), "--abort"]),
        Action::Continue(kind) => run(&[kind.command(), "--continue"]),
        Action::AddRemote { name, url } => {
            refs(&[name])?;
            check_url(url)?;
            run(&["remote", "add", name, url])?;
            // Its branches show up right away; the remote is there even if this can't reach it.
            run(&["fetch", name]).map_err(|e| anyhow::anyhow!("Added {name}, but it can't be fetched:\n{e}"))
        }
        Action::EditRemote { name, to, url } => {
            refs(&[name, to])?;
            check_url(url)?;
            run(&["remote", "set-url", name, url])?;
            if name != to { run(&["remote", "rename", name, to]) } else { Ok(String::new()) }
        }
        Action::DeleteRemote(name) => {
            refs(&[name])?;
            run(&["remote", "remove", name])
        }
        Action::FetchRemote { remote, prune } => {
            refs(&[remote])?;
            with(&["fetch"], &[(*prune, "--prune")], &[remote])
        }
        Action::Carrying(inner) => {
            let top = || git(repo, &["rev-parse", "--verify", "--quiet", "refs/stash"]).map(|h| h.trim().to_string()).unwrap_or_default();
            let before = top();
            run(&["stash", "push", "--include-untracked", "-m", "Mothr: changes set aside"])?;
            let stashed = top() != before;
            let done = perform(repo, inner);
            if stashed {
                run(&["stash", "pop"]).map_err(|e| anyhow::anyhow!("Your changes don't fit on top of this, so they are kept in the stash:\n{e}"))?;
            }
            done
        }
        Action::Archive { what, path } => {
            refs(&[what])?;
            let path = path.to_string_lossy().into_owned();
            run(&["archive", "--format=zip", "-o", &path, what])?;
            Ok(format!("Saved {path}"))
        }
        Action::DeleteBranches(names) => {
            if names.is_empty() {
                bail!("no branches to delete");
            }
            let names: Vec<&str> = names.iter().map(String::as_str).collect();
            refs(&names)?;
            with(&["branch", "-D"], &[], &names)?;
            Ok(format!("Deleted {} branch{}", names.len(), if names.len() == 1 { "" } else { "es" }))
        }
    }
}

/// What git calls `target` in a merge's message.
fn kind_of(repo: &Path, target: &str) -> &'static str {
    let is = |prefix: &str| git(repo, &["show-ref", "--verify", "--quiet", &format!("{prefix}{target}")]).is_ok();
    if is("refs/heads/") {
        "branch"
    } else if is("refs/remotes/") {
        "remote-tracking branch"
    } else {
        "commit"
    }
}

/// `git merge --squash` only stages the result: commit it, unless there was nothing to merge.
fn commit_squashed(repo: &Path, message: &str, out: String) -> Result<String> {
    if git(repo, &["diff", "--cached", "--quiet"]).is_ok() {
        return Ok(out);
    }
    git_act(repo, &["commit", "-m", message])
}
