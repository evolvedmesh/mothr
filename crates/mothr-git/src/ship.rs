//! Getting a chat's work out: where the checkout stands (branch, uncommitted files, commits not
//! pushed), committing, and what a commit message or pull request text is written from.
//!
//! Everything here blocks (it starts `git`); call it off the UI thread.

use crate::run::{git, git_write};
use crate::{FileStatus, PatchOf, Tracking, check_ref, file_patch, tracking, uncommitted_files};
use anyhow::{Result, bail};
use mothr_core::GitState;
use std::path::Path;

/// The remote Mothr pushes to.
pub const REMOTE: &str = "origin";

/// The branch checked out, or None on a detached HEAD.
pub fn current_branch(repo: &Path) -> Option<String> {
    let out = git(repo, &["symbolic-ref", "--quiet", "--short", "HEAD"]).ok()?;
    let b = out.trim();
    (!b.is_empty()).then(|| b.to_string())
}

/// What the repo calls its main branch: the remote's HEAD, else `main` or `master`.
pub fn default_branch(repo: &Path) -> Option<String> {
    if let Ok(out) = git(repo, &["symbolic-ref", "--quiet", "--short", &format!("refs/remotes/{REMOTE}/HEAD")])
        && let Some(b) = out.trim().strip_prefix(&format!("{REMOTE}/"))
        && !b.is_empty()
    {
        return Some(b.to_string());
    }
    ["main", "master"].into_iter().find(|b| branch_exists(repo, b)).map(str::to_string)
}

/// A local or remote branch called `name` exists.
pub fn branch_exists(repo: &Path, name: &str) -> bool {
    check_ref(name).is_ok()
        && (git(repo, &["rev-parse", "--verify", "--quiet", &format!("refs/heads/{name}")]).is_ok()
            || git(repo, &["rev-parse", "--verify", "--quiet", &format!("refs/remotes/{REMOTE}/{name}")]).is_ok())
}

/// Whether `origin` is set up.
pub fn has_remote(repo: &Path) -> bool {
    git(repo, &["remote", "get-url", REMOTE]).is_ok()
}

/// Files with changes that aren't committed (untracked ones too).
pub fn uncommitted_count(repo: &Path) -> usize {
    git(repo, &["status", "--porcelain=v1", "-unormal"]).map(|s| s.lines().filter(|l| !l.trim().is_empty()).count()).unwrap_or(0)
}

/// Commits that no remote branch has: the branch's whole work when it was never pushed.
pub fn unpushed_count(repo: &Path, branch: &str) -> usize {
    let n = match tracking(repo, branch) {
        Some(Tracking { ahead, .. }) => Some(ahead),
        None => git(repo, &["rev-list", "--count", "HEAD", "--not", &format!("--remotes={REMOTE}")]).ok().and_then(|s| s.trim().parse().ok()),
    };
    n.unwrap_or(0)
}

/// How the checkout stands, for the pull request panel. `base` is where a worktree's branch
/// started from; `slug` the GitHub repo of its remote, when it is one.
pub fn state(repo: &Path, base: Option<&str>, slug: Option<String>) -> GitState {
    let branch = current_branch(repo);
    let default_branch = default_branch(repo);
    let (pushed, unpushed) = match &branch {
        Some(b) => (tracking(repo, b).is_some(), unpushed_count(repo, b)),
        None => (false, 0),
    };
    GitState {
        branch,
        base: base.map(str::to_string).or_else(|| default_branch.clone()),
        default_branch,
        remote: has_remote(repo),
        github: slug,
        uncommitted: uncommitted_count(repo),
        unpushed,
        pushed,
        suggested_branch: String::new(),
    }
}

/// Stage everything and commit it; the new commit's short hash and subject.
pub fn commit_all(repo: &Path, message: &str) -> Result<String> {
    let message = message.trim();
    if message.is_empty() {
        bail!("Write a commit message first");
    }
    if uncommitted_count(repo) == 0 {
        bail!("There is nothing to commit");
    }
    git_write(repo, &["add", "-A"])?;
    git_write(repo, &["commit", "--quiet", "-m", message])?;
    let line = git(repo, &["log", "-1", "--format=%h %s"])?;
    Ok(line.trim().to_string())
}

/// Commit only `paths` (relative to the checkout; a rename names both its old and new path):
/// they are staged, and nothing else goes in, even what was staged before. The new commit's
/// short hash and subject.
pub fn commit_files(repo: &Path, message: &str, paths: &[String]) -> Result<String> {
    let message = message.trim();
    if message.is_empty() {
        bail!("Write a commit message first");
    }
    if paths.is_empty() {
        bail!("Pick at least one file to commit");
    }
    for p in paths {
        crate::changes::check_path(p)?;
    }
    let with_paths = |head: &[&str]| -> Vec<String> { head.iter().map(|s| s.to_string()).chain(paths.iter().cloned()).collect() };
    let run = |args: Vec<String>| git_write(repo, &args.iter().map(String::as_str).collect::<Vec<_>>());
    // A path that is gone from both the folder and the index (the old name of a `git mv`) has
    // nothing left to stage; the commit below still records its removal.
    let stageable: Vec<String> = paths.iter().filter(|p| repo.join(p).symlink_metadata().is_ok() || git(repo, &["--literal-pathspecs", "ls-files", "--error-unmatch", "--", p]).is_ok()).cloned().collect();
    if !stageable.is_empty() {
        run(["--literal-pathspecs", "add", "-A", "--"].iter().map(|s| s.to_string()).chain(stageable).collect())?;
    }
    // `--only`: whatever else is staged stays out of this commit.
    run(with_paths(&["--literal-pathspecs", "commit", "--quiet", "--only", "-m", message, "--"]))?;
    let line = git(repo, &["log", "-1", "--format=%h %s"])?;
    Ok(line.trim().to_string())
}

/// Publish `branch` to `origin` and make it track it.
pub fn push(repo: &Path, branch: &str) -> Result<String> {
    check_ref(branch)?;
    if !has_remote(repo) {
        bail!("This repo has no origin to push to");
    }
    git_write(repo, &["push", "--set-upstream", REMOTE, branch])?;
    Ok(format!("Pushed {branch}"))
}

/// Start a new branch from what's checked out and switch to it (uncommitted changes come along).
pub fn start_branch(repo: &Path, name: &str) -> Result<()> {
    check_ref(name)?;
    if branch_exists(repo, name) {
        bail!("There is already a branch called {name}");
    }
    git_write(repo, &["checkout", "-b", name])?;
    Ok(())
}

/// Switch to `branch` and bring it up to date from `origin` (fast-forward only).
pub fn switch_and_pull(repo: &Path, branch: &str) -> Result<String> {
    check_ref(branch)?;
    if uncommitted_count(repo) > 0 {
        bail!("This checkout has uncommitted changes; commit or stash them first");
    }
    git_write(repo, &["checkout", branch])?;
    let _ = git_write(repo, &["fetch", REMOTE, "--prune"]);
    match git_write(repo, &["pull", "--ff-only"]) {
        Ok(_) => Ok(format!("Switched to {branch} and pulled it")),
        Err(e) => Ok(format!("Switched to {branch}; couldn't pull it: {e}")),
    }
}

/// The best revision to compare a branch against: the remote's copy of `base` when there is one.
pub fn base_ref(repo: &Path, base: &str) -> String {
    let remote = format!("{REMOTE}/{base}");
    if git(repo, &["rev-parse", "--verify", "--quiet", &format!("refs/remotes/{remote}")]).is_ok() { remote } else { base.to_string() }
}

/// Subject and body of each commit of `branch` that `base` doesn't have, oldest first.
pub fn commits_since(repo: &Path, base: &str) -> Result<Vec<(String, String)>> {
    check_ref(base)?;
    let range = format!("{}..HEAD", base_ref(repo, base));
    let out = git(repo, &["log", "--reverse", "--format=%s%x1f%b%x1e", &range])?;
    Ok(out
        .split('\u{1e}')
        .filter_map(|c| {
            let (s, b) = c.trim().split_once('\u{1f}')?;
            (!s.trim().is_empty()).then(|| (s.trim().to_string(), b.trim().to_string()))
        })
        .collect())
}

/// The subjects of the latest commits, so a new message can follow the repo's style.
pub fn recent_subjects(repo: &Path, n: usize) -> Vec<String> {
    git(repo, &["log", &format!("-{n}"), "--format=%s"]).map(|s| s.lines().map(str::to_string).collect()).unwrap_or_default()
}

/// Cut `text` to at most `max` bytes at a line end, noting that it was cut.
pub fn clip(text: &str, max: usize) -> String {
    if text.len() <= max {
        return text.to_string();
    }
    let mut end = max;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    let cut = text[..end].rfind('\n').unwrap_or(end);
    format!("{}\n[…cut]", &text[..cut])
}

/// A reading of the uncommitted changes for a model to describe: the files with their counts,
/// then as many of the patches as `budget` bytes allow.
pub fn working_changes(repo: &Path, budget: usize) -> Result<String> {
    let files = uncommitted_files(repo)?;
    let mut out = String::new();
    for f in &files {
        let what = match f.status {
            FileStatus::Added => "added",
            FileStatus::Deleted => "deleted",
            FileStatus::Renamed => "renamed",
            _ => "changed",
        };
        out.push_str(&format!("{what} {} (+{} -{})\n", f.path, f.added, f.removed));
    }
    out.push('\n');
    for f in files.iter().filter(|f| !f.binary) {
        let Ok(patch) = file_patch(repo, PatchOf::WorkingTree, f) else { continue };
        if out.len() + patch.len() > budget {
            // A file that doesn't fit is named above; a smaller one may still.
            continue;
        }
        out.push_str(&patch);
    }
    Ok(clip(&out, budget))
}

/// The branch's changes against `base`, for a model to describe: the stat, then the patch.
pub fn branch_changes(repo: &Path, base: &str, budget: usize) -> Result<String> {
    check_ref(base)?;
    let range = format!("{}...HEAD", base_ref(repo, base));
    let stat = git(repo, &["diff", "--no-color", "--stat=100", &range])?;
    let patch = git(repo, &["diff", "--no-color", "--unified=2", &range])?;
    Ok(clip(&format!("{stat}\n{patch}"), budget))
}
