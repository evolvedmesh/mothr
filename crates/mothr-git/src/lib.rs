//! Git for Mothr's git graph, through the `git` CLI: the history of a repo and the lanes to draw
//! it in, a commit's details and diffs, the actions of the commit menu, and a watcher that says
//! when the repo changed.
//!
//! Everything here blocks (it starts `git`); call it off the UI thread. Reads never write: they
//! run with `--no-optional-locks`, so looking at a repo doesn't touch its index (and wake the
//! watcher).

pub mod changes;
mod graph;
pub mod rpc;
mod run;
pub mod ship;
mod watch;
pub mod worktree;

pub use graph::{GraphRow, Lane, layout};
pub use watch::{watch, watch_tree};

use anyhow::{Context as _, Result, bail};
use run::git;
use std::path::Path;

/// Separates fields and records in `git log` output (control chars no message contains).
const FS: char = '\u{1f}';
const RS: char = '\u{1e}';

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum RefKind {
    /// The checked-out branch (`HEAD -> main`) or a detached HEAD.
    Head,
    Branch,
    Remote,
    Tag,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct RefLabel {
    pub kind: RefKind,
    pub name: String,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Commit {
    pub hash: String,
    pub parents: Vec<String>,
    pub author: String,
    pub email: String,
    /// Author time, unix seconds.
    pub time: i64,
    pub refs: Vec<RefLabel>,
    pub subject: String,
}

impl Commit {
    pub fn short(&self) -> &str {
        &self.hash[..self.hash.len().min(7)]
    }
}

/// What to show.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Filter {
    /// One branch, tag or remote branch; None = every branch.
    pub branch: Option<String>,
    pub remotes: bool,
    pub tags: bool,
    /// At most this many commits.
    pub limit: usize,
}

impl Default for Filter {
    fn default() -> Self {
        Self { branch: None, remotes: true, tags: true, limit: 300 }
    }
}

/// Changed files in the working tree and index.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
pub struct Uncommitted {
    pub files: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
pub struct Snapshot {
    /// The checked-out branch, None when detached.
    pub branch: Option<String>,
    pub head: Option<String>,
    pub commits: Vec<Commit>,
    pub rows: Vec<GraphRow>,
    /// Local and remote branches, for the branch filter.
    pub branches: Vec<String>,
    pub remotes: Vec<String>,
    pub uncommitted: Uncommitted,
    /// There are older commits than the ones loaded.
    pub more: bool,
}

/// Read the repo at `repo`.
pub fn snapshot(repo: &Path, filter: &Filter) -> Result<Snapshot> {
    let remotes: Vec<String> = git(repo, &["remote"])?.lines().map(str::to_string).collect();
    let branch = git(repo, &["rev-parse", "--abbrev-ref", "HEAD"]).ok().map(|s| s.trim().to_string()).filter(|b| b != "HEAD" && !b.is_empty());
    let head = git(repo, &["rev-parse", "HEAD"]).ok().map(|s| s.trim().to_string()).filter(|h| !h.is_empty());
    let mut args: Vec<String> = ["log", "--date-order", "--decorate=full"].map(String::from).to_vec();
    args.push(format!("--format={}", ["%H", "%P", "%an", "%ae", "%at", "%D", "%s"].join("%x1f") + "%x1e"));
    args.push(format!("-n{}", filter.limit + 1));
    match &filter.branch {
        Some(b) => {
            check_ref(b)?;
            args.push(b.clone());
        }
        None => {
            args.push("--branches".into());
            if filter.remotes {
                args.push("--remotes".into());
            }
            if filter.tags {
                args.push("--tags".into());
            }
            if head.is_some() {
                args.push("HEAD".into());
            }
        }
    }
    // A repo with no commits has nothing to log.
    let out = if head.is_none() && filter.branch.is_none() { String::new() } else { git(repo, &args.iter().map(String::as_str).collect::<Vec<_>>())? };
    let mut commits = parse_log(&out);
    let more = commits.len() > filter.limit;
    commits.truncate(filter.limit);
    let rows = layout(&commits);
    let branches: Vec<String> = git(repo, &["for-each-ref", "--format=%(refname:short)", "refs/heads", "refs/remotes"])
        .unwrap_or_default()
        .lines()
        .filter(|b| !b.ends_with("/HEAD") && !b.is_empty())
        .map(str::to_string)
        .collect();
    Ok(Snapshot { branch, head, commits, rows, branches, remotes, uncommitted: uncommitted(repo), more })
}

/// Commits from `git log` output in the format `snapshot` asks for.
pub fn parse_log(out: &str) -> Vec<Commit> {
    out.split(RS)
        .filter_map(|rec| {
            let rec = rec.trim_start_matches('\n');
            let mut f = rec.split(FS);
            let hash = f.next()?.trim().to_string();
            if hash.is_empty() {
                return None;
            }
            let parents = f.next()?.split_whitespace().map(str::to_string).collect();
            let author = f.next()?.to_string();
            let email = f.next()?.to_string();
            let time = f.next()?.trim().parse().unwrap_or(0);
            let refs = parse_refs(f.next()?);
            let subject = f.next().unwrap_or("").trim_end_matches('\n').to_string();
            Some(Commit { hash, parents, author, email, time, refs, subject })
        })
        .collect()
}

/// `HEAD -> refs/heads/main, refs/remotes/origin/main, tag: refs/tags/v1` (with `--decorate=full`).
fn parse_refs(decor: &str) -> Vec<RefLabel> {
    let mut out = vec![];
    for part in decor.split(", ").map(str::trim).filter(|p| !p.is_empty()) {
        let (kind_head, part) = match part.strip_prefix("HEAD -> ") {
            Some(rest) => (true, rest),
            None => (false, part),
        };
        if part == "HEAD" {
            out.push(RefLabel { kind: RefKind::Head, name: "HEAD".into() });
        } else if let Some(t) = part.strip_prefix("tag: refs/tags/") {
            out.push(RefLabel { kind: RefKind::Tag, name: t.to_string() });
        } else if let Some(b) = part.strip_prefix("refs/heads/") {
            out.push(RefLabel { kind: if kind_head { RefKind::Head } else { RefKind::Branch }, name: b.to_string() });
        } else if let Some(r) = part.strip_prefix("refs/remotes/")
            && !r.ends_with("/HEAD")
        {
            out.push(RefLabel { kind: RefKind::Remote, name: r.to_string() });
        }
        // Stashes, notes and the like aren't shown.
    }
    out
}

fn uncommitted(repo: &Path) -> Uncommitted {
    let out = git(repo, &["status", "--porcelain=v1", "-unormal"]).unwrap_or_default();
    Uncommitted { files: out.lines().filter(|l| !l.trim().is_empty()).count() }
}

// ------------------------------------------------------------------------------- details

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum FileStatus {
    Added,
    Modified,
    Deleted,
    Renamed,
    Other,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct FileChange {
    pub path: String,
    /// Where a renamed file came from.
    pub old_path: Option<String>,
    pub status: FileStatus,
    pub added: usize,
    pub removed: usize,
    pub binary: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Details {
    pub hash: String,
    pub parents: Vec<String>,
    pub author: String,
    pub email: String,
    pub time: i64,
    pub committer: String,
    pub commit_time: i64,
    pub message: String,
    /// Against the first parent (the whole commit when it has none).
    pub files: Vec<FileChange>,
}

/// A commit's message, people and changed files.
pub fn details(repo: &Path, hash: &str) -> Result<Details> {
    check_hash(hash)?;
    let fmt = ["%H", "%P", "%an", "%ae", "%at", "%cn", "%ct", "%B"].join("%x1f");
    let out = git(repo, &["show", "-s", &format!("--format={fmt}"), hash])?;
    let mut f = out.split(FS);
    let h = f.next().unwrap_or(hash).trim().to_string();
    let parents: Vec<String> = f.next().unwrap_or("").split_whitespace().map(str::to_string).collect();
    let author = f.next().unwrap_or("").to_string();
    let email = f.next().unwrap_or("").to_string();
    let time = f.next().unwrap_or("0").trim().parse().unwrap_or(0);
    let committer = f.next().unwrap_or("").to_string();
    let commit_time = f.next().unwrap_or("0").trim().parse().unwrap_or(0);
    let message = f.next().unwrap_or("").trim().to_string();
    let files = match parents.first() {
        Some(p) => changed_files(repo, &[p.as_str(), hash])?,
        None => changed_files(repo, &["--root", hash])?,
    };
    Ok(Details { hash: h, parents, author, email, time, committer, commit_time, message, files })
}

/// The files that differ between two commits.
pub fn compare(repo: &Path, from: &str, to: &str) -> Result<Vec<FileChange>> {
    check_hash(from)?;
    check_hash(to)?;
    changed_files(repo, &[from, to])
}

/// The files changed in the working tree and index against HEAD (untracked ones included).
pub fn uncommitted_files(repo: &Path) -> Result<Vec<FileChange>> {
    let mut files = if git(repo, &["rev-parse", "--verify", "HEAD"]).is_ok() { changed_files(repo, &["HEAD"])? } else { vec![] };
    let status = git(repo, &["status", "--porcelain=v1", "-unormal"])?;
    for line in status.lines() {
        if let Some(path) = line.strip_prefix("?? ") {
            files.push(FileChange { path: path.trim().trim_matches('"').to_string(), old_path: None, status: FileStatus::Added, added: 0, removed: 0, binary: false });
        }
    }
    Ok(files)
}

fn changed_files(repo: &Path, range: &[&str]) -> Result<Vec<FileChange>> {
    let diff_tree = range.first() == Some(&"--root");
    let mut stat = vec!["diff"];
    let mut names = vec!["diff"];
    if diff_tree {
        // The root commit: against the empty tree.
        stat = vec!["diff-tree", "--root", "--no-commit-id", "-r"];
        names = vec!["diff-tree", "--root", "--no-commit-id", "-r"];
    }
    stat.extend(["-M", "--numstat"]);
    names.extend(["-M", "--name-status"]);
    let tail: Vec<&str> = if diff_tree { range[1..].to_vec() } else { range.to_vec() };
    stat.extend(&tail);
    names.extend(&tail);
    let numstat = git(repo, &stat)?;
    let name_status = git(repo, &names)?;
    Ok(parse_changes(&name_status, &numstat))
}

/// Files from `--name-status` and `--numstat` output of the same diff.
pub fn parse_changes(name_status: &str, numstat: &str) -> Vec<FileChange> {
    let stats: Vec<(usize, usize, bool)> = numstat
        .lines()
        .filter_map(|l| {
            let mut p = l.split('\t');
            let (a, r) = (p.next()?, p.next()?);
            Some((a.parse().unwrap_or(0), r.parse().unwrap_or(0), a == "-"))
        })
        .collect();
    name_status
        .lines()
        .enumerate()
        .filter_map(|(i, l)| {
            let mut p = l.split('\t');
            let code = p.next()?;
            let first = p.next()?.to_string();
            let (status, path, old_path) = match code.chars().next()? {
                'A' => (FileStatus::Added, first, None),
                'M' | 'T' => (FileStatus::Modified, first, None),
                'D' => (FileStatus::Deleted, first, None),
                'R' | 'C' => (FileStatus::Renamed, p.next()?.to_string(), Some(first)),
                _ => (FileStatus::Other, first, None),
            };
            let (added, removed, binary) = stats.get(i).copied().unwrap_or((0, 0, false));
            Some(FileChange { path, old_path, status, added, removed, binary })
        })
        .collect()
}

/// What changed in `path` in a commit (against its first parent), or between two commits, or in
/// the working tree: a unified patch.
pub enum PatchOf<'a> {
    Commit(&'a str),
    Between(&'a str, &'a str),
    WorkingTree,
}

pub fn file_patch(repo: &Path, what: PatchOf<'_>, change: &FileChange) -> Result<String> {
    let mut args: Vec<String> = ["diff", "-M", "--no-color", "--unified=3"].map(String::from).to_vec();
    match what {
        PatchOf::Commit(h) => {
            check_hash(h)?;
            match git(repo, &["rev-parse", &format!("{h}^")]) {
                Ok(p) => args.extend([p.trim().to_string(), h.to_string()]),
                // The root commit: against the empty tree.
                Err(_) => args.extend(["4b825dc642cb6eb9a060e54bf8d69288fbee4904".to_string(), h.to_string()]),
            }
        }
        PatchOf::Between(a, b) => {
            check_hash(a)?;
            check_hash(b)?;
            args.extend([a.to_string(), b.to_string()]);
        }
        PatchOf::WorkingTree => args.push("HEAD".into()),
    }
    args.push("--".into());
    if let Some(old) = &change.old_path {
        args.push(old.clone());
    }
    args.push(change.path.clone());
    let out = git(repo, &args.iter().map(String::as_str).collect::<Vec<_>>())?;
    if out.trim().is_empty() && change.status == FileStatus::Added && matches!(what, PatchOf::WorkingTree) {
        // Untracked: the whole file is new.
        let text = std::fs::read_to_string(repo.join(&change.path)).unwrap_or_default();
        let body: String = text.lines().map(|l| format!("+{l}\n")).collect();
        return Ok(format!("--- /dev/null\n+++ b/{}\n@@ -0,0 +1,{} @@\n{body}", change.path, text.lines().count()));
    }
    Ok(out)
}

// ------------------------------------------------------------------------------- actions

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum ResetMode {
    Soft,
    Mixed,
    Hard,
}

/// What the commit, branch and tag menus do.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Action {
    /// A branch, a tag or a commit (detached HEAD). A remote branch's short name checks out a
    /// local branch tracking it.
    Checkout(String),
    CreateBranch { name: String, at: String, checkout: bool },
    RenameBranch { from: String, to: String },
    /// Delete a local branch (`force`: even with commits that aren't merged), and its branch on
    /// `remote` too when given.
    DeleteBranch { name: String, force: bool, remote: Option<String> },
    DeleteRemoteBranch { remote: String, name: String },
    /// Merge this branch or commit into the checked-out branch (`no_ff`: always a merge commit).
    Merge { target: String, no_ff: bool },
    /// Rebase the checked-out branch onto this.
    Rebase(String),
    /// `mainline` picks the parent to diff a merge commit against.
    CherryPick { hash: String, record_origin: bool, mainline: Option<u8> },
    Revert { hash: String, mainline: Option<u8> },
    /// Move the checked-out branch to this commit.
    Reset { to: String, mode: ResetMode },
    CreateTag { name: String, at: String, push: bool },
    DeleteTag(String),
    PushTag { name: String, remote: String },
    Fetch,
    Pull,
    /// Pull a remote's branch into the checked-out branch.
    PullInto { remote: String, branch: String },
    /// Push a branch (setting its upstream); `force` uses `--force-with-lease`.
    PushBranch { branch: String, remote: String, force: bool },
    /// A zip of the tree at this ref.
    Archive { what: String, path: std::path::PathBuf },
    /// Delete these local branches (the clean-up).
    DeleteBranches(Vec<String>),
}

impl Action {
    /// Whether it can lose work or rewrite history (the UI shows it in red and asks).
    pub fn destructive(&self) -> bool {
        matches!(
            self,
            Action::DeleteBranch { .. }
                | Action::DeleteRemoteBranch { .. }
                | Action::Reset { mode: ResetMode::Hard, .. }
                | Action::Rebase(_)
                | Action::PushBranch { force: true, .. }
                | Action::DeleteTag(_)
                | Action::DeleteBranches(_)
        )
    }
}

/// Do `action` in `repo`; the message is git's own output.
pub fn perform(repo: &Path, action: &Action) -> Result<String> {
    let run = |args: Vec<String>| run::git_write(repo, &args.iter().map(String::as_str).collect::<Vec<_>>());
    let s = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<String>>();
    match action {
        Action::Checkout(t) => {
            check_ref(t)?;
            run(s(&["checkout", t]))
        }
        Action::CreateBranch { name, at, checkout } => {
            check_ref(name)?;
            check_ref(at)?;
            if *checkout { run(s(&["checkout", "-b", name, at])) } else { run(s(&["branch", name, at])) }
        }
        Action::RenameBranch { from, to } => {
            check_ref(from)?;
            check_ref(to)?;
            run(s(&["branch", "-m", from, to]))
        }
        Action::DeleteBranch { name, force, remote } => {
            check_ref(name)?;
            let out = run(s(&["branch", if *force { "-D" } else { "-d" }, name]))?;
            match remote {
                Some(r) => {
                    check_ref(r)?;
                    let more = run(s(&["push", r, "--delete", name]))?;
                    Ok(format!("{out} · {more}"))
                }
                None => Ok(out),
            }
        }
        Action::DeleteRemoteBranch { remote, name } => {
            check_ref(remote)?;
            check_ref(name)?;
            run(s(&["push", remote, "--delete", name]))
        }
        Action::Merge { target, no_ff } => {
            check_ref(target)?;
            let mut a = s(&["merge", "--no-edit"]);
            if *no_ff {
                a.push("--no-ff".into());
            }
            a.push(target.clone());
            run(a)
        }
        Action::Rebase(t) => {
            check_ref(t)?;
            run(s(&["rebase", t]))
        }
        Action::CherryPick { hash, record_origin, mainline } => {
            check_hash(hash)?;
            let mut a = s(&["cherry-pick"]);
            if *record_origin {
                a.push("-x".into());
            }
            if let Some(m) = mainline {
                a.extend(["-m".into(), m.to_string()]);
            }
            a.push(hash.clone());
            run(a)
        }
        Action::Revert { hash, mainline } => {
            check_hash(hash)?;
            let mut a = s(&["revert", "--no-edit"]);
            if let Some(m) = mainline {
                a.extend(["-m".into(), m.to_string()]);
            }
            a.push(hash.clone());
            run(a)
        }
        Action::Reset { to, mode } => {
            check_ref(to)?;
            run(s(&["reset", match mode { ResetMode::Soft => "--soft", ResetMode::Mixed => "--mixed", ResetMode::Hard => "--hard" }, to]))
        }
        Action::CreateTag { name, at, push } => {
            check_ref(name)?;
            check_ref(at)?;
            let out = run(s(&["tag", name, at]))?;
            if *push {
                run(s(&["push", "origin", &format!("refs/tags/{name}")]))?;
                return Ok(format!("Tagged {name} and pushed it"));
            }
            Ok(out)
        }
        Action::DeleteTag(t) => {
            check_ref(t)?;
            run(s(&["tag", "-d", t]))
        }
        Action::PushTag { name, remote } => {
            check_ref(name)?;
            check_ref(remote)?;
            run(s(&["push", remote, &format!("refs/tags/{name}")]))
        }
        Action::Fetch => fetch(repo),
        Action::Pull => run(s(&["pull", "--ff-only"])),
        Action::PullInto { remote, branch } => {
            check_ref(remote)?;
            check_ref(branch)?;
            run(s(&["pull", "--no-rebase", "--no-edit", remote, branch]))
        }
        Action::PushBranch { branch, remote, force } => {
            check_ref(branch)?;
            check_ref(remote)?;
            let mut a = s(&["push", "--set-upstream"]);
            if *force {
                a.push("--force-with-lease".into());
            }
            a.extend([remote.clone(), branch.clone()]);
            run(a)
        }
        Action::Archive { what, path } => {
            check_ref(what)?;
            let path = path.to_string_lossy().into_owned();
            run(s(&["archive", "--format=zip", "-o", &path, what]))?;
            Ok(format!("Saved {path}"))
        }
        Action::DeleteBranches(names) => {
            if names.is_empty() {
                bail!("no branches to delete");
            }
            for n in names {
                check_ref(n)?;
            }
            let mut a = s(&["branch", "-D"]);
            a.extend(names.iter().cloned());
            run(a)?;
            Ok(format!("Deleted {} branch{}", names.len(), if names.len() == 1 { "" } else { "es" }))
        }
    }
}

/// A local branch the clean-up can delete.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Stale {
    pub name: String,
    /// Everything on it is in the checked-out branch or the remote's default branch.
    pub merged: bool,
    /// Its upstream was deleted on the remote (gone after a `fetch --prune`).
    pub gone: bool,
    /// Commits on it that the checked-out branch doesn't have (0 when merged).
    pub unmerged: usize,
}

/// What "clean up" offers to delete: local branches whose upstream was deleted on the remote
/// (stale, merged or not), and merged local branches that never had an upstream. A branch that
/// still tracks a live remote branch (a long-lived one like a main or develop branch, whatever
/// it is called) is never offered, nor the checked-out branch, the remote's default branch or
/// a branch checked out in another worktree.
pub fn cleanup_candidates(repo: &Path) -> Result<Vec<Stale>> {
    let current = git(repo, &["rev-parse", "--abbrev-ref", "HEAD"]).ok().map(|s| s.trim().to_string()).filter(|b| b != "HEAD");
    // origin/HEAD names the remote's default branch, whatever it is called.
    let default_remote = git(repo, &["symbolic-ref", "--quiet", "--short", "refs/remotes/origin/HEAD"]).ok().map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
    let default_local = default_remote.as_deref().and_then(|r| r.split_once('/')).map(|(_, b)| b.to_string());
    let mut keep: Vec<String> = current.iter().chain(default_local.iter()).cloned().collect();
    for line in git(repo, &["worktree", "list", "--porcelain"]).unwrap_or_default().lines() {
        if let Some(b) = line.strip_prefix("branch refs/heads/") {
            keep.push(b.to_string());
        }
    }
    let mut merged: Vec<String> = git(repo, &["branch", "--format=%(refname:short)", "--merged", "HEAD"]).unwrap_or_default().lines().map(str::to_string).collect();
    if let Some(r) = &default_remote {
        merged.extend(git(repo, &["branch", "--format=%(refname:short)", "--merged", r]).unwrap_or_default().lines().map(str::to_string));
    }
    let mut out = vec![];
    for line in git(repo, &["for-each-ref", "--format=%(refname:short)%09%(upstream)%09%(upstream:track)", "refs/heads"])?.lines() {
        let mut f = line.split('\t');
        let (name, upstream, track) = (f.next().unwrap_or(""), f.next().unwrap_or(""), f.next().unwrap_or(""));
        if name.is_empty() || keep.iter().any(|k| k == name) {
            continue;
        }
        let is_merged = merged.iter().any(|m| m == name);
        let gone = track.contains("gone");
        if !(gone || (is_merged && upstream.is_empty())) {
            continue;
        }
        let unmerged = if is_merged { 0 } else { unmerged_count(repo, name).unwrap_or(0) };
        out.push(Stale { name: name.to_string(), merged: is_merged, gone, unmerged });
    }
    Ok(out)
}

/// How `branch` stands against its upstream, as of the last fetch: the upstream's name, the
/// commits it has that `branch` doesn't (behind) and the other way round (ahead). None without
/// an upstream.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Tracking {
    pub upstream: String,
    pub behind: usize,
    pub ahead: usize,
}

pub fn tracking(repo: &Path, branch: &str) -> Option<Tracking> {
    check_ref(branch).ok()?;
    let upstream = git(repo, &["rev-parse", "--abbrev-ref", &format!("{branch}@{{upstream}}")]).ok()?.trim().to_string();
    if upstream.is_empty() {
        return None;
    }
    let counts = git(repo, &["rev-list", "--left-right", "--count", &format!("{branch}...{branch}@{{upstream}}")]).ok()?;
    let mut n = counts.split_whitespace().map(|x| x.parse::<usize>().unwrap_or(0));
    let (ahead, behind) = (n.next().unwrap_or(0), n.next().unwrap_or(0));
    Some(Tracking { upstream, behind, ahead })
}

/// Commits on `branch` that the checked-out branch doesn't have.
pub fn unmerged_count(repo: &Path, branch: &str) -> Result<usize> {
    check_ref(branch)?;
    Ok(git(repo, &["rev-list", "--count", &format!("HEAD..{branch}")])?.trim().parse().unwrap_or(0))
}

/// `git fetch --all --prune`, without ever asking for a password.
pub fn fetch(repo: &Path) -> Result<String> {
    run::git_write(repo, &["fetch", "--all", "--prune"])
}

/// A hash someone could pass as a revision: hex, 4 to 64 chars.
fn check_hash(h: &str) -> Result<()> {
    if (4..=64).contains(&h.len()) && h.chars().all(|c| c.is_ascii_hexdigit()) {
        Ok(())
    } else {
        bail!("not a commit: {h}")
    }
}

/// A branch, tag or commit name that can't be read as an option (`-x`) or a path trick.
pub fn check_ref(r: &str) -> Result<()> {
    if r.is_empty() || r.starts_with('-') || r.contains("..") || r.contains(['\0', '\n', ' ', '~', '^', ':', '?', '*', '[', '\\']) {
        bail!("not a valid branch, tag or commit name: {r:?}");
    }
    Ok(())
}

/// The `.git` folder that holds the repo's refs (a worktree's common dir).
pub fn git_dir(repo: &Path) -> Result<std::path::PathBuf> {
    let out = git(repo, &["rev-parse", "--path-format=absolute", "--git-common-dir"]).context("not a git repo")?;
    Ok(out.trim().into())
}

#[cfg(test)]
mod tests;
#[cfg(test)]
mod ship_tests;
#[cfg(test)]
mod worktree_tests;
