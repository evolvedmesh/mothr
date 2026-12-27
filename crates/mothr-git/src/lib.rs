//! Git for Mothr's git graph, through the `git` CLI: the history of a repo and the lanes to draw
//! it in, a commit's details and diffs, the actions of the commit menu, and a watcher that says
//! when the repo changed.
//!
//! Everything here blocks (it starts `git`); call it off the UI thread. Reads never write: they
//! run with `--no-optional-locks`, so looking at a repo doesn't touch its index (and wake the
//! watcher).

mod actions;
pub mod changes;
pub mod lanes;
pub mod rpc;
mod rows;
mod run;
pub mod ship;
mod watch;
pub mod worktree;

pub use actions::{Action, Operation, OperationKind, ResetMode, operation, perform};
pub use rows::GraphRow;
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
    /// One branch, tag or remote branch; None = every branch (or `branches`).
    pub branch: Option<String>,
    /// These branches only; empty = every branch (or `branch`).
    #[serde(default)]
    pub branches: Vec<String>,
    pub remotes: bool,
    pub tags: bool,
    #[serde(default)]
    pub stashes: bool,
    /// Commits that only the reflog still knows (after a reset or a deleted branch).
    #[serde(default)]
    pub reflogs: bool,
    /// Leave out what merges brought in.
    #[serde(default)]
    pub first_parent: bool,
    /// At most this many commits.
    pub limit: usize,
}

impl Default for Filter {
    fn default() -> Self {
        Self { branch: None, branches: vec![], remotes: true, tags: true, stashes: true, reflogs: false, first_parent: false, limit: 300 }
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
    /// Newest first; stashes are in it too, right above what they were made from or older.
    pub commits: Vec<Commit>,
    /// Lanes as desktops up to 0.6 draw them, filled in for a desktop on another computer only
    /// ([`rpc`]). Newer ones lay out `commits` themselves, with [`lanes`].
    #[serde(default)]
    pub rows: Vec<GraphRow>,
    /// Local and remote branches, for the branch filter.
    pub branches: Vec<String>,
    pub remotes: Vec<String>,
    pub uncommitted: Uncommitted,
    /// There are older commits than the ones loaded.
    pub more: bool,
    #[serde(default)]
    pub stashes: Vec<Stash>,
    /// Every local branch, with where it stands against its upstream.
    #[serde(default)]
    pub locals: Vec<LocalBranch>,
    #[serde(default)]
    pub tags: Vec<String>,
    /// The tags with a message and a tagger of their own.
    #[serde(default)]
    pub annotated: Vec<String>,
    /// The remotes' addresses, by name.
    #[serde(default)]
    pub remote_urls: Vec<(String, String)>,
    /// A merge, rebase or the like that stopped halfway.
    #[serde(default)]
    pub operation: Option<Operation>,
}

/// A stash, which is a commit in [`Snapshot::commits`] as well.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Stash {
    /// `stash@{0}`.
    pub name: String,
    pub hash: String,
    /// The commit it was made on.
    pub base: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
pub struct LocalBranch {
    pub name: String,
    pub upstream: Option<String>,
    /// Commits the upstream has that this branch doesn't, and the other way round.
    pub behind: usize,
    pub ahead: usize,
    /// The upstream was deleted on the remote.
    pub gone: bool,
    /// The folder of another worktree that has it checked out.
    pub worktree: Option<String>,
}

impl Snapshot {
    pub fn local(&self, name: &str) -> Option<&LocalBranch> {
        self.locals.iter().find(|b| b.name == name)
    }

    pub fn stash_of(&self, hash: &str) -> Option<&Stash> {
        self.stashes.iter().find(|s| s.hash == hash)
    }
}

/// Read the repo at `repo`.
pub fn snapshot(repo: &Path, filter: &Filter) -> Result<Snapshot> {
    let remotes: Vec<String> = git(repo, &["remote"])?.lines().map(str::to_string).collect();
    let branch = git(repo, &["rev-parse", "--abbrev-ref", "HEAD"]).ok().map(|s| s.trim().to_string()).filter(|b| b != "HEAD" && !b.is_empty());
    let head = git(repo, &["rev-parse", "HEAD"]).ok().map(|s| s.trim().to_string()).filter(|h| !h.is_empty());
    let mut args: Vec<String> = ["log", "--date-order", "--decorate=full"].map(String::from).to_vec();
    args.push(format!("--format={}", ["%H", "%P", "%an", "%ae", "%at", "%D", "%s"].join("%x1f") + "%x1e"));
    args.push(format!("-n{}", filter.limit + 1));
    if filter.first_parent {
        args.push("--first-parent".into());
    }
    let only: Vec<&String> = filter.branches.iter().chain(filter.branch.iter()).collect();
    let mut stashes = if filter.stashes { stash_commits(repo) } else { vec![] };
    if only.is_empty() {
        args.push("--branches".into());
        if filter.remotes {
            args.push("--remotes".into());
        }
        if filter.tags {
            args.push("--tags".into());
        }
        if filter.reflogs {
            args.push("--reflog".into());
        }
        if head.is_some() {
            args.push("HEAD".into());
        }
        // A stash hangs off the commit it was made on, which may be on no branch any more.
        args.extend(stashes.iter().map(|(s, _)| s.base.clone()));
    } else {
        for b in &only {
            check_ref(b)?;
            args.push(b.to_string());
        }
    }
    args.push("--".into());
    // A repo with no commits has nothing to log.
    let out = if head.is_none() && only.is_empty() { String::new() } else { git(repo, &args.iter().map(String::as_str).collect::<Vec<_>>())? };
    let mut commits = parse_log(&out);
    let more = commits.len() > filter.limit;
    commits.truncate(filter.limit);
    for c in &mut commits {
        c.refs.retain(|r| match r.kind {
            RefKind::Remote => filter.remotes,
            RefKind::Tag => filter.tags,
            _ => true,
        });
    }
    stashes.retain(|(s, _)| commits.iter().any(|c| c.hash == s.base));
    insert_stashes(&mut commits, &stashes);
    let refs = git(repo, &["for-each-ref", "--format=%(refname)%09%(objecttype)%09%(upstream:short)%09%(upstream:track)%09%(worktreepath)", "refs/heads", "refs/remotes", "refs/tags"]).unwrap_or_default();
    let (mut branches, mut locals, mut tags, mut annotated) = (vec![], vec![], vec![], vec![]);
    let here = git(repo, &["rev-parse", "--show-toplevel"]).unwrap_or_default().trim().to_string();
    for line in refs.lines() {
        let mut f = line.split('\t');
        let (name, kind, upstream, track, tree) = (f.next().unwrap_or(""), f.next().unwrap_or(""), f.next().unwrap_or(""), f.next().unwrap_or(""), f.next().unwrap_or(""));
        if let Some(b) = name.strip_prefix("refs/heads/") {
            branches.push(b.to_string());
            locals.push(LocalBranch {
                name: b.to_string(),
                upstream: Some(upstream.to_string()).filter(|u| !u.is_empty()),
                behind: track_count(track, "behind "),
                ahead: track_count(track, "ahead "),
                gone: track == "[gone]",
                worktree: Some(tree.to_string()).filter(|t| !t.is_empty() && *t != here),
            });
        } else if let Some(r) = name.strip_prefix("refs/remotes/").filter(|r| !r.ends_with("/HEAD")) {
            branches.push(r.to_string());
        } else if let Some(t) = name.strip_prefix("refs/tags/") {
            tags.push(t.to_string());
            if kind == "tag" {
                annotated.push(t.to_string());
            }
        }
    }
    let remote_urls = remotes.iter().filter_map(|r| git(repo, &["remote", "get-url", r]).ok().map(|u| (r.clone(), u.trim().to_string()))).collect();
    Ok(Snapshot {
        branch,
        head,
        commits,
        rows: vec![],
        branches,
        remotes,
        uncommitted: uncommitted(repo),
        more,
        stashes: stashes.into_iter().map(|(s, _)| s).collect(),
        locals,
        tags,
        annotated,
        remote_urls,
        operation: operation(repo),
    })
}

/// The number after `what` in `[ahead 1, behind 2]`.
fn track_count(track: &str, what: &str) -> usize {
    track.split_once(what).map(|(_, n)| n.chars().take_while(char::is_ascii_digit).collect::<String>()).and_then(|n| n.parse().ok()).unwrap_or(0)
}

/// The stashes, newest first, each with the commit to show for it.
fn stash_commits(repo: &Path) -> Vec<(Stash, Commit)> {
    let format = format!("--format={}%x1e", ["%H", "%P", "%an", "%ae", "%at", "%gd", "%gs"].join("%x1f"));
    let out = git(repo, &["stash", "list", &format]).unwrap_or_default();
    out.split(RS)
        .filter_map(|rec| {
            let f: Vec<&str> = rec.trim_start_matches('\n').split(FS).collect();
            let [hash, parents, author, email, time, name, subject] = f[..] else { return None };
            // Its other parents are git's own: the index and the untracked files.
            let base = parents.split_whitespace().next()?.to_string();
            let commit = Commit {
                hash: hash.into(),
                parents: vec![base.clone()],
                author: author.into(),
                email: email.into(),
                time: time.parse().unwrap_or(0),
                refs: vec![],
                subject: subject.trim_end().into(),
            };
            Some((Stash { name: name.into(), hash: hash.into(), base }, commit))
        })
        .collect()
}

/// Put each stash among the commits by its time, and always above the commit it was made on.
fn insert_stashes(commits: &mut Vec<Commit>, stashes: &[(Stash, Commit)]) {
    // Oldest first, so that of two at the same place the newer ends up on top.
    for (s, c) in stashes.iter().rev() {
        let Some(base) = commits.iter().position(|x| x.hash == s.base) else { continue };
        let at = commits[..base].iter().position(|x| x.time <= c.time).unwrap_or(base);
        commits.insert(at, c.clone());
    }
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
    let out = git(repo, &["status", "--porcelain=v1", "-uall"]).unwrap_or_default();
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
    #[serde(default)]
    pub committer_email: String,
    pub commit_time: i64,
    pub message: String,
    /// Against the first parent (the whole commit when it has none).
    pub files: Vec<FileChange>,
}

/// A commit's message, people and changed files.
pub fn details(repo: &Path, hash: &str) -> Result<Details> {
    check_hash(hash)?;
    let fmt = ["%H", "%P", "%an", "%ae", "%at", "%cn", "%ce", "%ct", "%B"].join("%x1f");
    let out = git(repo, &["show", "-s", &format!("--format={fmt}"), hash])?;
    let mut f = out.split(FS);
    let h = f.next().unwrap_or(hash).trim().to_string();
    let parents: Vec<String> = f.next().unwrap_or("").split_whitespace().map(str::to_string).collect();
    let author = f.next().unwrap_or("").to_string();
    let email = f.next().unwrap_or("").to_string();
    let time = f.next().unwrap_or("0").trim().parse().unwrap_or(0);
    let committer = f.next().unwrap_or("").to_string();
    let committer_email = f.next().unwrap_or("").to_string();
    let commit_time = f.next().unwrap_or("0").trim().parse().unwrap_or(0);
    let message = f.next().unwrap_or("").trim().to_string();
    let mut files = match parents.first() {
        Some(p) => changed_files(repo, &[p.as_str(), hash])?,
        None => changed_files(repo, &["--root", hash])?,
    };
    // A stash keeps the untracked files it took in a third parent.
    if let Some(untracked) = parents.get(2).filter(|_| is_stash(repo, &h)) {
        files.extend(changed_files(repo, &["--root", untracked])?);
    }
    Ok(Details { hash: h, parents, author, email, time, committer, committer_email, commit_time, message, files })
}

/// A text file as it was in a commit.
pub fn file_at(repo: &Path, hash: &str, path: &str) -> Result<String> {
    check_hash(hash)?;
    let text = git(repo, &["show", &format!("{hash}:{path}")])?;
    if text.contains('\0') {
        bail!("{path} isn't a text file");
    }
    Ok(text)
}

fn is_stash(repo: &Path, hash: &str) -> bool {
    git(repo, &["stash", "list", "--format=%H"]).is_ok_and(|l| l.lines().any(|h| h == hash))
}

/// An annotated tag's own details.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct TagDetails {
    pub name: String,
    pub object: String,
    pub commit: String,
    pub tagger: String,
    pub email: String,
    pub time: i64,
    pub message: String,
}

pub fn tag_details(repo: &Path, name: &str) -> Result<TagDetails> {
    check_ref(name)?;
    let format = ["%(objectname)", "%(*objectname)", "%(taggername)", "%(taggeremail:trim)", "%(taggerdate:unix)", "%(contents)"].join("%1f");
    let out = git(repo, &["for-each-ref", &format!("--format={format}"), &format!("refs/tags/{name}")])?;
    let f: Vec<&str> = out.splitn(6, FS).collect();
    let [object, commit, tagger, email, time, message] = f[..] else { bail!("no tag {name}") };
    Ok(TagDetails { name: name.into(), object: object.into(), commit: commit.into(), tagger: tagger.into(), email: email.into(), time: time.parse().unwrap_or(0), message: message.trim().into() })
}

/// Stands for the working tree where [`compare`] and [`PatchOf::Between`] take a commit.
pub const WORKING_TREE: &str = "*";

/// The files that differ between two commits, or a commit and the working tree.
pub fn compare(repo: &Path, from: &str, to: &str) -> Result<Vec<FileChange>> {
    check_hash(from)?;
    if to == WORKING_TREE {
        let mut files = changed_files(repo, &[from])?;
        files.extend(untracked_files(repo)?);
        return Ok(files);
    }
    check_hash(to)?;
    changed_files(repo, &[from, to])
}

/// The files changed in the working tree and index against HEAD (untracked ones included).
pub fn uncommitted_files(repo: &Path) -> Result<Vec<FileChange>> {
    let mut files = if git(repo, &["rev-parse", "--verify", "HEAD"]).is_ok() { changed_files(repo, &["HEAD"])? } else { vec![] };
    files.extend(untracked_files(repo)?);
    Ok(files)
}

fn untracked_files(repo: &Path) -> Result<Vec<FileChange>> {
    let out = git(repo, &["ls-files", "-z", "--others", "--exclude-standard", "--full-name", ":/"])?;
    Ok(out.split('\0').filter(|p| !p.is_empty()).map(|p| FileChange { path: p.into(), old_path: None, status: FileStatus::Added, added: 0, removed: 0, binary: false }).collect())
}

fn changed_files(repo: &Path, range: &[&str]) -> Result<Vec<FileChange>> {
    let diff_tree = range.first() == Some(&"--root");
    let mut stat = vec!["-c", "core.quotePath=false", "diff"];
    let mut names = stat.clone();
    if diff_tree {
        // The root commit: against the empty tree.
        stat = vec!["-c", "core.quotePath=false", "diff-tree", "--root", "--no-commit-id", "-r"];
        names = stat.clone();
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
            args.push(a.to_string());
            if b != WORKING_TREE {
                check_hash(b)?;
                args.push(b.to_string());
            }
        }
        PatchOf::WorkingTree => args.push("HEAD".into()),
    }
    args.push("--".into());
    if let Some(old) = &change.old_path {
        args.push(old.clone());
    }
    args.push(change.path.clone());
    let out = git(repo, &args.iter().map(String::as_str).collect::<Vec<_>>())?;
    if out.trim().is_empty() && let PatchOf::Commit(h) = what && let Ok(untracked) = git(repo, &["rev-parse", "--verify", "--quiet", &format!("{h}^3")]) {
        // An untracked file of a stash.
        return git(repo, &["diff-tree", "--root", "--no-commit-id", "-p", untracked.trim(), "--", &change.path]);
    }
    if out.trim().is_empty() && change.status == FileStatus::Added && matches!(what, PatchOf::WorkingTree | PatchOf::Between(_, WORKING_TREE)) {
        // Untracked: the whole file is new.
        let text = std::fs::read_to_string(repo.join(&change.path)).unwrap_or_default();
        let body: String = text.lines().map(|l| format!("+{l}\n")).collect();
        return Ok(format!("--- /dev/null\n+++ b/{}\n@@ -0,0 +1,{} @@\n{body}", change.path, text.lines().count()));
    }
    Ok(out)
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
