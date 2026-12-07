//! The little git a new chat needs: which branch a repo is on, the branches it has, and moving
//! it to one (switch, then pull what's new).
//!
//! `HEAD` is read straight from the file; the rest runs the `git` CLI and blocks, so call it off
//! the UI thread.

use crate::detect;
use anyhow::{Result, bail};
use mothr_core::process::no_window;
use std::io::Read as _;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

const TIMEOUT: Duration = Duration::from_secs(90);

/// What a repo has checked out.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Head {
    Branch(String),
    /// A commit that isn't on a branch (short hash).
    Detached(String),
}

impl Head {
    pub fn label(&self) -> String {
        match self {
            Head::Branch(b) => b.clone(),
            Head::Detached(h) => format!("a detached commit ({h})"),
        }
    }
}

/// The checked-out branch of the repo at `dir`, or None when it isn't a git repo.
pub fn head(dir: &Path) -> Option<Head> {
    let git_dir = detect::git_dir(dir)?;
    let text = std::fs::read_to_string(git_dir.join("HEAD")).ok()?;
    if text.trim().starts_with("ref:") {
        detect::git_branch(&git_dir).map(Head::Branch)
    } else {
        detect::git_branch(&git_dir).map(Head::Detached)
    }
}

/// Local branches, in git's order.
pub fn local_branches(dir: &Path) -> Vec<String> {
    run(dir, &["for-each-ref", "--format=%(refname:short)", "refs/heads"]).map(|o| o.lines().map(str::to_string).filter(|b| !b.is_empty()).collect()).unwrap_or_default()
}

/// Switch to `branch` and fast-forward it from its upstream. Switching stops, with git's reason,
/// when local changes are in the way. A branch without an upstream just switches.
pub fn switch_and_pull(dir: &Path, branch: &str) -> Result<String> {
    if branch.is_empty() || branch.starts_with('-') || branch.contains([' ', '\n', '\0', ':', '^', '~', '?', '*', '[', '\\']) || branch.contains("..") {
        bail!("not a branch name: {branch:?}");
    }
    run(dir, &["switch", branch])?;
    let upstream = run(dir, &["rev-parse", "--abbrev-ref", "--symbolic-full-name", &format!("{branch}@{{upstream}}")]).is_ok();
    if !upstream {
        return Ok(format!("Switched to {branch} (it has no upstream to pull from)"));
    }
    match run(dir, &["pull", "--ff-only"]) {
        Ok(_) => Ok(format!("Switched to {branch} and pulled")),
        // Offline, or the branch can't fast-forward: it is on the branch, just not up to date.
        Err(e) => Ok(format!("Switched to {branch}, but couldn't pull: {e}")),
    }
}

fn run(dir: &Path, args: &[&str]) -> Result<String> {
    let mut cmd = Command::new("git");
    cmd.arg("-C").arg(dir).args(args).env("GIT_TERMINAL_PROMPT", "0").env("LC_ALL", "C").stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    if std::env::var_os("GIT_SSH_COMMAND").is_none() {
        cmd.env("GIT_SSH_COMMAND", "ssh -o BatchMode=yes");
    }
    no_window(&mut cmd);
    let mut child = cmd.spawn()?;
    let (mut out, mut err) = (child.stdout.take().expect("stdout"), child.stderr.take().expect("stderr"));
    let read_out = std::thread::spawn(move || {
        let mut s = String::new();
        out.read_to_string(&mut s).ok();
        s
    });
    let read_err = std::thread::spawn(move || {
        let mut s = String::new();
        err.read_to_string(&mut s).ok();
        s
    });
    let start = Instant::now();
    let status = loop {
        match child.try_wait()? {
            Some(s) => break s,
            None if start.elapsed() > TIMEOUT => {
                let _ = child.kill();
                let _ = child.wait();
                bail!("git took too long");
            }
            None => std::thread::sleep(Duration::from_millis(5)),
        }
    };
    let (out, err) = (read_out.join().unwrap_or_default(), read_err.join().unwrap_or_default());
    if status.success() {
        return Ok(out);
    }
    let text = if err.trim().is_empty() { out } else { err };
    bail!("{}", text.lines().map(str::trim).filter(|l| !l.is_empty()).take(4).collect::<Vec<_>>().join(" · "))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn git_in(dir: &Path, args: &[&str]) {
        let out = Command::new("git").arg("-C").arg(dir).args(["-c", "user.name=T", "-c", "user.email=t@x.io", "-c", "commit.gpgsign=false"]).args(args).output().unwrap();
        assert!(out.status.success(), "{args:?}: {}", String::from_utf8_lossy(&out.stderr));
    }

    fn repo() -> tempfile::TempDir {
        let t = tempfile::tempdir().unwrap();
        git_in(t.path(), &["init", "-b", "main"]);
        std::fs::write(t.path().join("a"), "1").unwrap();
        git_in(t.path(), &["add", "-A"]);
        git_in(t.path(), &["commit", "-m", "one"]);
        git_in(t.path(), &["branch", "dev"]);
        t
    }

    #[test]
    fn head_and_branches() {
        let t = repo();
        assert_eq!(head(t.path()), Some(Head::Branch("main".into())));
        assert_eq!(local_branches(t.path()), vec!["dev", "main"]);
        git_in(t.path(), &["checkout", "-b", "feat/x"]);
        assert_eq!(head(t.path()), Some(Head::Branch("feat/x".into())));
        git_in(t.path(), &["checkout", "--detach"]);
        assert!(matches!(head(t.path()), Some(Head::Detached(_))));
        assert_eq!(head(&t.path().join("nope")), None);
    }

    #[test]
    fn switching_without_an_upstream_just_switches() {
        let t = repo();
        git_in(t.path(), &["checkout", "-b", "feat/x"]);
        let msg = switch_and_pull(t.path(), "dev").unwrap();
        assert!(msg.contains("no upstream"), "{msg}");
        assert_eq!(head(t.path()), Some(Head::Branch("dev".into())));
    }

    #[test]
    fn switching_pulls_from_the_upstream() {
        let origin = repo();
        let t = tempfile::tempdir().unwrap();
        let clone = t.path().join("clone");
        git_in(t.path(), &["clone", origin.path().to_str().unwrap(), clone.to_str().unwrap()]);
        git_in(&clone, &["checkout", "-b", "feat/x"]);
        // A new commit on origin's main.
        std::fs::write(origin.path().join("b"), "2").unwrap();
        git_in(origin.path(), &["add", "-A"]);
        git_in(origin.path(), &["commit", "-m", "two"]);
        let msg = switch_and_pull(&clone, "main").unwrap();
        assert!(msg.contains("pulled"), "{msg}");
        assert!(clone.join("b").exists());
    }

    #[test]
    fn local_changes_in_the_way_stop_the_switch_and_bad_names_never_reach_git() {
        let t = repo();
        std::fs::write(t.path().join("a"), "changed on main").unwrap();
        git_in(t.path(), &["commit", "-am", "main changes a"]);
        git_in(t.path(), &["checkout", "-b", "feat/x", "dev"]);
        std::fs::write(t.path().join("a"), "dirty").unwrap();
        assert!(switch_and_pull(t.path(), "main").is_err());
        assert_eq!(head(t.path()), Some(Head::Branch("feat/x".into())));
        for bad in ["--orphan", "a b", "", "x..y"] {
            assert!(switch_and_pull(t.path(), bad).is_err(), "{bad}");
        }
    }
}
