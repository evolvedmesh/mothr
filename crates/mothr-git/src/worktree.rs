//! A git worktree per chat: make one (a branch of its own, ignored files the project needs
//! copied over), say what removing it would lose, and remove it.
//!
//! Everything here blocks (it starts `git`); call it off the UI thread.

use crate::run::{git, git_write};
use crate::check_ref;
use anyhow::{Context as _, Result, bail};
use ignore::gitignore::GitignoreBuilder;
use mothr_core::WorktreeStatus;
use std::path::{Path, PathBuf};

/// Branches made for chats start with this, so they are easy to tell and to clean up.
pub const BRANCH_PREFIX: &str = "mothr/";

/// The file at a repo's root listing the ignored files a new worktree needs (`.env` …), one
/// gitignore-style pattern per line.
pub const INCLUDE_FILE: &str = ".worktreeinclude";

/// Where a chat's worktree goes and what its branch is called. Making a plan claims the folder,
/// so two chats never plan the same one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Plan {
    pub path: PathBuf,
    pub branch: String,
    /// What the branch starts from.
    pub base: String,
    start: String,
}

/// A name for a branch and a folder from the start of a message: lowercase words joined by
/// dashes, "" when it has none.
pub fn slugify(text: &str) -> String {
    let mut words: Vec<String> = vec![];
    let mut len = 0;
    for w in text.split(|c: char| !c.is_ascii_alphanumeric()).filter(|w| !w.is_empty()) {
        if words.len() == 5 || len + w.len() > 36 {
            break;
        }
        len += w.len() + 1;
        words.push(w.to_ascii_lowercase());
    }
    words.join("-")
}

/// The folder under `root` that holds one repo's worktrees: its name and a short hash of where
/// it lives, so two repos called `app` don't mix.
pub fn repo_folder(repo: &Path) -> String {
    let name: String = repo.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let name: String = name.chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == '.' { c } else { '-' }).take(24).collect();
    // FNV-1a: stable across versions, unlike the standard hasher.
    let hash = repo.to_string_lossy().bytes().fold(0xcbf2_9ce4_8422_2325_u64, |h, b| (h ^ u64::from(b)).wrapping_mul(0x100_0000_01b3));
    let name = name.trim_matches(['-', '.']);
    format!("{}-{:06x}", if name.is_empty() { "repo" } else { name }, hash & 0xff_ffff)
}

/// Pick the branch and folder for a worktree of `repo` under `root`, named from `slug` (with a
/// number after it when that's taken), and start from `base` (None = what's checked out now).
pub fn plan(repo: &Path, root: &Path, slug: &str, base: Option<&str>) -> Result<Plan> {
    let slug = if slug.is_empty() { "chat" } else { slug };
    git(repo, &["rev-parse", "--git-dir"]).map_err(|_| anyhow::anyhow!("{} isn't a git repository", repo.display()))?;
    if let Some(b) = base {
        check_ref(b)?;
    }
    let (base_label, start) = match base {
        Some(b) => (b.to_string(), b.to_string()),
        None => (current_base(repo)?, "HEAD".to_string()),
    };
    let parent = root.join(repo_folder(repo));
    std::fs::create_dir_all(&parent).with_context(|| format!("couldn't create {}", parent.display()))?;
    for n in 1..1000 {
        let name = if n == 1 { slug.to_string() } else { format!("{slug}-{n}") };
        let branch = format!("{BRANCH_PREFIX}{name}");
        if git(repo, &["show-ref", "--verify", "--quiet", &format!("refs/heads/{branch}")]).is_ok() {
            continue;
        }
        let path = parent.join(&name);
        // Creating the folder is the claim: it fails when it is there already.
        match std::fs::create_dir(&path) {
            Ok(()) => return Ok(Plan { path, branch, base: base_label, start }),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e).with_context(|| format!("couldn't create {}", path.display())),
        }
    }
    bail!("couldn't find a free branch name")
}

/// What the repo has checked out: the branch, or a short hash when detached.
fn current_base(repo: &Path) -> Result<String> {
    let head = git(repo, &["rev-parse", "--short", "HEAD"]).map_err(|_| anyhow::anyhow!("The repo has no commits yet, so there is nothing to branch from"))?;
    Ok(match git(repo, &["rev-parse", "--abbrev-ref", "HEAD"]) {
        Ok(b) if b.trim() != "HEAD" && !b.trim().is_empty() => b.trim().to_string(),
        _ => head.trim().to_string(),
    })
}

/// Make the worktree: check out a new branch at `plan.path`, then copy the ignored files the
/// repo's `.worktreeinclude` asks for. A failure leaves nothing behind. Returns the files copied.
pub fn create(repo: &Path, plan: &Plan) -> Result<Vec<PathBuf>> {
    let path = plan.path.to_string_lossy().into_owned();
    if let Err(e) = git_write(repo, &["worktree", "add", "--no-track", "-b", &plan.branch, &path, &plan.start]) {
        let _ = std::fs::remove_dir(&plan.path);
        let _ = git(repo, &["worktree", "prune"]);
        return Err(e);
    }
    // The checkout is made; a file that can't be copied is no reason to throw it away.
    match copy_includes(repo, &plan.path) {
        Ok(files) => Ok(files),
        Err(e) => {
            tracing::warn!("copying {INCLUDE_FILE} files into {}: {e:#}", plan.path.display());
            Ok(vec![])
        }
    }
}

/// Copy the ignored, untracked files of `repo` that its `.worktreeinclude` matches into the same
/// places of `dest`. A listed folder is copied whole; folders that are ignored but not listed
/// are not searched. Returns what was copied, relative to the repo.
pub fn copy_includes(repo: &Path, dest: &Path) -> Result<Vec<PathBuf>> {
    let Ok(text) = std::fs::read_to_string(repo.join(INCLUDE_FILE)) else { return Ok(vec![]) };
    let mut builder = GitignoreBuilder::new(repo);
    for line in text.lines() {
        builder.add_line(None, line)?;
    }
    let matcher = builder.build()?;
    let listed = git(repo, &["ls-files", "--others", "--ignored", "--exclude-standard", "--directory", "-z"])?;
    let mut copied = vec![];
    for entry in listed.split('\0').filter(|e| !e.is_empty()) {
        let is_dir = entry.ends_with('/');
        let rel = Path::new(entry.trim_end_matches('/'));
        if !matcher.matched_path_or_any_parents(rel, is_dir).is_ignore() {
            continue;
        }
        let (from, to) = (repo.join(rel), dest.join(rel));
        if to.exists() {
            continue;
        }
        copy_into(&from, &to).with_context(|| format!("couldn't copy {}", rel.display()))?;
        copied.push(rel.to_path_buf());
    }
    Ok(copied)
}

fn copy_into(from: &Path, to: &Path) -> std::io::Result<()> {
    let kind = std::fs::symlink_metadata(from)?.file_type();
    if kind.is_symlink() {
        return Ok(());
    }
    if kind.is_dir() {
        std::fs::create_dir_all(to)?;
        for e in std::fs::read_dir(from)? {
            let e = e?;
            copy_into(&e.path(), &to.join(e.file_name()))?;
        }
    } else {
        if let Some(parent) = to.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::copy(from, to)?;
    }
    Ok(())
}

/// What removing `path` (the worktree of `repo` on `branch`) would lose.
pub fn status(repo: &Path, path: &Path, branch: &str) -> WorktreeStatus {
    let exists = path.is_dir();
    let uncommitted = if exists { git(path, &["status", "--porcelain"]).map(|o| o.lines().filter(|l| !l.trim().is_empty()).count()).unwrap_or(0) } else { 0 };
    WorktreeStatus { exists, uncommitted, unmerged: unmerged(repo, branch).unwrap_or(0) }
}

/// Commits that only `branch` has: reachable from no other branch and no remote branch.
pub fn unmerged(repo: &Path, branch: &str) -> Result<usize> {
    check_ref(branch)?;
    let out = git(repo, &["rev-list", "--count", branch, "--not", &format!("--exclude={branch}"), "--branches", "--remotes", "--"])?;
    out.trim().parse().context("unexpected git output")
}

/// Remove the worktree at `path`, and its branch when `delete_branch`. Without `force` this
/// stops at changes that aren't committed and commits that aren't anywhere else; with it,
/// they're thrown away.
pub fn remove(repo: &Path, path: &Path, branch: &str, delete_branch: bool, force: bool) -> Result<()> {
    check_ref(branch)?;
    if !force {
        let s = status(repo, path, branch);
        if s.uncommitted > 0 || (delete_branch && s.unmerged > 0) {
            bail!("It has {}", if delete_branch { s.describe() } else { WorktreeStatus { unmerged: 0, ..s }.describe() }.unwrap_or_default());
        }
    }
    if path.exists() {
        let p = path.to_string_lossy().into_owned();
        let mut args = vec!["worktree", "remove"];
        if force {
            args.push("--force");
        }
        args.push(&p);
        git_write(repo, &args)?;
    }
    let _ = git(repo, &["worktree", "prune"]);
    if delete_branch {
        git_write(repo, &["branch", "-D", branch])?;
    }
    Ok(())
}

/// Forget worktrees whose folder is gone (deleted by hand, or on a drive that isn't there).
pub fn prune(repo: &Path) -> Result<()> {
    git_write(repo, &["worktree", "prune"]).map(|_| ())
}
