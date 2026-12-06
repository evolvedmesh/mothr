use super::ship::*;
use super::*;
use std::process::Command;

fn git_in(dir: &Path, args: &[&str]) {
    let out = Command::new("git").arg("-C").arg(dir).args(args).output().unwrap();
    assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
}

/// A repo on `main` with one commit, and a bare repo as its `origin` (pushed already).
fn repo() -> (tempfile::TempDir, std::path::PathBuf) {
    let t = tempfile::tempdir().unwrap();
    let origin = t.path().join("origin.git");
    let repo = t.path().join("app");
    std::fs::create_dir(&repo).unwrap();
    git_in(t.path(), &["init", "--bare", "-b", "main", origin.to_str().unwrap()]);
    git_in(&repo, &["init", "-b", "main"]);
    for (k, v) in [("user.name", "Tester"), ("user.email", "t@example.com"), ("commit.gpgsign", "false")] {
        git_in(&repo, &["config", k, v]);
    }
    std::fs::write(repo.join("a.txt"), "one\n").unwrap();
    git_in(&repo, &["add", "-A"]);
    git_in(&repo, &["commit", "-m", "first"]);
    git_in(&repo, &["remote", "add", "origin", origin.to_str().unwrap()]);
    git_in(&repo, &["push", "-u", "origin", "main"]);
    git_in(&repo, &["remote", "set-head", "origin", "main"]);
    (t, repo)
}

#[test]
fn the_state_of_a_fresh_checkout() {
    let (_t, repo) = repo();
    let s = state(&repo, None, Some("a/b".into()));
    assert_eq!(s.branch.as_deref(), Some("main"));
    assert_eq!(s.default_branch.as_deref(), Some("main"));
    assert_eq!(s.base.as_deref(), Some("main"));
    assert!(s.remote && s.pushed && s.on_default_branch());
    assert_eq!((s.uncommitted, s.unpushed), (0, 0));
}

#[test]
fn a_branch_is_started_committed_and_pushed() {
    let (_t, repo) = repo();
    start_branch(&repo, "mothr/fix").unwrap();
    assert_eq!(current_branch(&repo).as_deref(), Some("mothr/fix"));
    assert!(start_branch(&repo, "mothr/fix").is_err());
    assert!(start_branch(&repo, "-x").is_err());

    // Nothing to commit, and no empty messages.
    assert!(commit_all(&repo, "msg").unwrap_err().to_string().contains("nothing to commit"));
    std::fs::write(repo.join("b.txt"), "two\n").unwrap();
    std::fs::write(repo.join("a.txt"), "one\nmore\n").unwrap();
    assert_eq!(uncommitted_count(&repo), 2);
    assert!(commit_all(&repo, "  ").is_err());
    let done = commit_all(&repo, "fix: add b\n\nAnd extend a.").unwrap();
    assert!(done.ends_with("fix: add b"), "{done}");
    assert_eq!(uncommitted_count(&repo), 0);

    let s = state(&repo, Some("main"), None);
    assert_eq!((s.unpushed, s.pushed), (1, false));
    assert!(!s.on_default_branch());
    push(&repo, "mothr/fix").unwrap();
    let s = state(&repo, Some("main"), None);
    assert_eq!((s.unpushed, s.pushed), (0, true));
}

#[test]
fn what_a_model_reads_names_the_files_and_stays_in_budget() {
    let (_t, repo) = repo();
    start_branch(&repo, "mothr/x").unwrap();
    std::fs::write(repo.join("new.txt"), "hello\n").unwrap();
    std::fs::write(repo.join("a.txt"), "one\ntwo\n").unwrap();
    let text = working_changes(&repo, 10_000).unwrap();
    assert!(text.contains("added new.txt") && text.contains("changed a.txt"), "{text}");
    assert!(text.contains("+hello"), "{text}");
    assert!(working_changes(&repo, 60).unwrap().len() < 100);

    commit_all(&repo, "feat: two things\n\nbody").unwrap();
    let commits = commits_since(&repo, "main").unwrap();
    assert_eq!(commits, vec![("feat: two things".to_string(), "body".to_string())]);
    let diff = branch_changes(&repo, "main", 10_000).unwrap();
    assert!(diff.contains("new.txt") && diff.contains("+two"), "{diff}");
    assert_eq!(recent_subjects(&repo, 2), vec!["feat: two things".to_string(), "first".to_string()]);
}

#[test]
fn switching_back_pulls_and_refuses_with_changes() {
    let (_t, repo) = repo();
    start_branch(&repo, "mothr/y").unwrap();
    std::fs::write(repo.join("c.txt"), "x\n").unwrap();
    assert!(switch_and_pull(&repo, "main").unwrap_err().to_string().contains("uncommitted"));
    commit_all(&repo, "add c").unwrap();
    assert!(switch_and_pull(&repo, "main").unwrap().contains("Switched to main"));
    assert_eq!(current_branch(&repo).as_deref(), Some("main"));
}

#[test]
fn only_the_picked_files_are_committed() {
    let (_t, repo) = repo();
    std::fs::write(repo.join("gone.txt"), "x\n").unwrap();
    std::fs::write(repo.join("moved.txt"), "keep me\nand me\n").unwrap();
    git_in(&repo, &["add", "-A"]);
    git_in(&repo, &["commit", "-m", "more files"]);

    std::fs::write(repo.join("a.txt"), "one\nchanged\n").unwrap(); // picked, tracked
    std::fs::write(repo.join("new.txt"), "new\n").unwrap(); // picked, untracked
    std::fs::remove_file(repo.join("gone.txt")).unwrap(); // picked, deleted
    git_in(&repo, &["mv", "moved.txt", "renamed.txt"]); // picked, under both names
    std::fs::write(repo.join("staged.txt"), "staged earlier\n").unwrap(); // not picked, but staged
    git_in(&repo, &["add", "staged.txt"]);
    std::fs::write(repo.join("other.txt"), "other\n").unwrap(); // not picked

    assert!(commit_files(&repo, "msg", &[]).is_err());
    assert!(commit_files(&repo, " ", &["a.txt".into()]).is_err());
    assert!(commit_files(&repo, "msg", &["../outside".into()]).is_err());
    assert!(commit_files(&repo, "msg", &["/etc/passwd".into()]).is_err());

    let picked: Vec<String> = ["a.txt", "new.txt", "gone.txt", "moved.txt", "renamed.txt"].map(String::from).to_vec();
    let done = commit_files(&repo, "fix: some of it", &picked).unwrap();
    assert!(done.ends_with("fix: some of it"), "{done}");

    let in_commit = git(&repo, &["show", "--name-status", "--format=", "HEAD"]).unwrap();
    for want in ["a.txt", "new.txt", "gone.txt", "renamed.txt"] {
        assert!(in_commit.contains(want), "{want} missing from:\n{in_commit}");
    }
    assert!(!in_commit.contains("staged.txt") && !in_commit.contains("other.txt"), "{in_commit}");
    // What wasn't picked is still waiting.
    assert_eq!(uncommitted_count(&repo), 2);
}

#[test]
fn clip_cuts_at_a_line_and_a_char_boundary() {
    assert_eq!(clip("short", 10), "short");
    assert_eq!(clip("one\ntwo\nthree", 9), "one\ntwo\n[…cut]");
    assert!(clip("ééééé", 3).ends_with("[…cut]"));
}
