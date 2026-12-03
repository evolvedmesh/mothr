//! Git for Mothr's git graph, through the `git` CLI: the history of a repo and the lanes to draw
//! it in, a commit's details and diffs, the actions of the commit menu, and a watcher that says
//! when the repo changed.
//!
//! Everything here blocks (it starts `git`); call it off the UI thread. Reads never write: they
//! run with `--no-optional-locks`, so looking at a repo doesn't touch its index (and wake the
//! watcher).

mod graph;
mod run;
mod watch;

pub use graph::{GraphRow, Lane, layout};
pub use watch::watch;

use anyhow::{Context as _, Result, bail};
use run::git;
use std::path::Path;

/// Separates fields and records in `git log` output (control chars no message contains).
const FS: char = '\u{1f}';
const RS: char = '\u{1e}';

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RefKind {
    /// The checked-out branch (`HEAD -> main`) or a detached HEAD.
    Head,
    Branch,
    Remote,
    Tag,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RefLabel {
    pub kind: RefKind,
    pub name: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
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
#[derive(Debug, Clone, PartialEq, Eq)]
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
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Uncommitted {
    pub files: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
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
    let mut commits = parse_log(&out, &remotes);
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
pub fn parse_log(out: &str, remotes: &[String]) -> Vec<Commit> {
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
            let refs = parse_refs(f.next()?, remotes);
            let subject = f.next().unwrap_or("").trim_end_matches('\n').to_string();
            Some(Commit { hash, parents, author, email, time, refs, subject })
        })
        .collect()
}

/// `HEAD -> refs/heads/main, refs/remotes/origin/main, tag: refs/tags/v1` (with `--decorate=full`).
fn parse_refs(decor: &str, remotes: &[String]) -> Vec<RefLabel> {
    let _ = remotes;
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
        } else if let Some(r) = part.strip_prefix("refs/remotes/") {
            if !r.ends_with("/HEAD") {
                out.push(RefLabel { kind: RefKind::Remote, name: r.to_string() });
            }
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileStatus {
    Added,
    Modified,
    Deleted,
    Renamed,
    Other,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileChange {
    pub path: String,
    /// Where a renamed file came from.
    pub old_path: Option<String>,
    pub status: FileStatus,
    pub added: usize,
    pub removed: usize,
    pub binary: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResetMode {
    Soft,
    Mixed,
    Hard,
}

/// What the commit and branch menus do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Action {
    /// A branch, or a commit (detached HEAD).
    Checkout(String),
    CreateBranch { name: String, at: String, checkout: bool },
    DeleteBranch { name: String, force: bool },
    /// Merge this branch or commit into the checked-out branch.
    Merge(String),
    /// Rebase the checked-out branch onto this.
    Rebase(String),
    CherryPick(String),
    Revert(String),
    /// Move the checked-out branch to this commit.
    Reset { to: String, mode: ResetMode },
    CreateTag { name: String, at: String },
    DeleteTag(String),
    Fetch,
    Pull,
    PushBranch(String),
}

impl Action {
    /// Whether it can lose work, so the UI asks first.
    pub fn destructive(&self) -> bool {
        matches!(self, Action::DeleteBranch { .. } | Action::Reset { mode: ResetMode::Hard, .. } | Action::Rebase(_) | Action::PushBranch(_) | Action::DeleteTag(_))
    }
}

/// Do `action` in `repo`; the message is git's own output.
pub fn perform(repo: &Path, action: &Action) -> Result<String> {
    let args: Vec<String> = match action {
        Action::Checkout(t) => {
            check_ref(t)?;
            // A remote branch (origin/x) checks out as a local branch tracking it.
            vec!["checkout".into(), t.clone()]
        }
        Action::CreateBranch { name, at, checkout } => {
            check_ref(name)?;
            check_ref(at)?;
            if *checkout { vec!["checkout".into(), "-b".into(), name.clone(), at.clone()] } else { vec!["branch".into(), name.clone(), at.clone()] }
        }
        Action::DeleteBranch { name, force } => {
            check_ref(name)?;
            vec!["branch".into(), if *force { "-D" } else { "-d" }.into(), name.clone()]
        }
        Action::Merge(t) => {
            check_ref(t)?;
            vec!["merge".into(), "--no-edit".into(), t.clone()]
        }
        Action::Rebase(t) => {
            check_ref(t)?;
            vec!["rebase".into(), t.clone()]
        }
        Action::CherryPick(h) => {
            check_hash(h)?;
            vec!["cherry-pick".into(), h.clone()]
        }
        Action::Revert(h) => {
            check_hash(h)?;
            vec!["revert".into(), "--no-edit".into(), h.clone()]
        }
        Action::Reset { to, mode } => {
            check_ref(to)?;
            vec!["reset".into(), match mode { ResetMode::Soft => "--soft", ResetMode::Mixed => "--mixed", ResetMode::Hard => "--hard" }.into(), to.clone()]
        }
        Action::CreateTag { name, at } => {
            check_ref(name)?;
            check_ref(at)?;
            vec!["tag".into(), name.clone(), at.clone()]
        }
        Action::DeleteTag(t) => {
            check_ref(t)?;
            vec!["tag".into(), "-d".into(), t.clone()]
        }
        Action::Fetch => return fetch(repo),
        Action::Pull => vec!["pull".into(), "--ff-only".into()],
        Action::PushBranch(b) => {
            check_ref(b)?;
            vec!["push".into(), "--set-upstream".into(), "origin".into(), b.clone()]
        }
    };
    run::git_write(repo, &args.iter().map(String::as_str).collect::<Vec<_>>())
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
