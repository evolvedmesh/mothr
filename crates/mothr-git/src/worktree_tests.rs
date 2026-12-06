use super::worktree::*;
use super::*;
use mothr_core::WorktreeStatus;
use std::path::PathBuf;
use std::process::Command;

fn git_in(dir: &Path, args: &[&str]) {
    let out = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(["-c", "user.name=Tester", "-c", "user.email=t@example.com", "-c", "commit.gpgsign=false"])
        .args(args)
        .output()
        .unwrap();
    assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
}

fn commit(dir: &Path, file: &str, text: &str) {
    std::fs::write(dir.join(file), text).unwrap();
    git_in(dir, &["add", "-A"]);
    git_in(dir, &["commit", "-m", file]);
}

/// A repo on `main` with one commit, and a folder for worktrees.
fn repo() -> (tempfile::TempDir, PathBuf, PathBuf) {
    let t = tempfile::tempdir().unwrap();
    let repo = t.path().join("app");
    std::fs::create_dir(&repo).unwrap();
    git_in(&repo, &["init", "-b", "main"]);
    commit(&repo, "a.txt", "one\n");
    let root = t.path().join("worktrees");
    (t, repo, root)
}

fn branches(repo: &Path) -> String {
    git(repo, &["branch", "--list"]).unwrap()
}

#[test]
fn slugs_are_short_lowercase_words() {
    assert_eq!(slugify("Fix the login bug, please!"), "fix-the-login-bug-please");
    assert_eq!(slugify("one two three four five six seven"), "one-two-three-four-five");
    assert_eq!(slugify("  ../etc/passwd  "), "etc-passwd");
    assert_eq!(slugify("日本語"), "");
    assert!(slugify(&format!("{} {}", "x".repeat(30), "y".repeat(30))).len() <= 36);
}

#[test]
fn repo_folders_tell_same_named_repos_apart() {
    let a = repo_folder(Path::new("/work/app"));
    let b = repo_folder(Path::new("/other/app"));
    assert!(a.starts_with("app-") && b.starts_with("app-"));
    assert_ne!(a, b);
    assert_eq!(a, repo_folder(Path::new("/work/app")));
}

#[test]
fn creates_a_worktree_on_a_new_branch() {
    let (_t, repo, root) = repo();
    let p = plan(&repo, &root, "fix-login", None).unwrap();
    assert_eq!(p.branch, "mothr/fix-login");
    assert_eq!(p.base, "main");
    assert!(p.path.starts_with(&root) && p.path.ends_with("fix-login"));
    create(&repo, &p).unwrap();
    assert!(p.path.join("a.txt").is_file());
    assert!(branches(&repo).contains("mothr/fix-login"));
    assert_eq!(git(&p.path, &["rev-parse", "--abbrev-ref", "HEAD"]).unwrap().trim(), "mothr/fix-login");
    // The repo's own checkout is untouched.
    assert_eq!(git(&repo, &["rev-parse", "--abbrev-ref", "HEAD"]).unwrap().trim(), "main");
}

#[test]
fn starts_from_the_chosen_base() {
    let (_t, repo, root) = repo();
    git_in(&repo, &["checkout", "-b", "feature"]);
    commit(&repo, "f.txt", "feature\n");
    git_in(&repo, &["checkout", "main"]);
    let p = plan(&repo, &root, "x", Some("feature")).unwrap();
    assert_eq!(p.base, "feature");
    create(&repo, &p).unwrap();
    assert!(p.path.join("f.txt").is_file());
}

#[test]
fn a_detached_head_is_named_by_its_hash() {
    let (_t, repo, root) = repo();
    git_in(&repo, &["checkout", "--detach"]);
    let p = plan(&repo, &root, "x", None).unwrap();
    assert_eq!(p.base, git(&repo, &["rev-parse", "--short", "HEAD"]).unwrap().trim());
}

#[test]
fn taken_names_get_a_number() {
    let (_t, repo, root) = repo();
    let first = plan(&repo, &root, "task", None).unwrap();
    // Planned but not made yet: the folder is already claimed.
    let second = plan(&repo, &root, "task", None).unwrap();
    assert_eq!(second.branch, "mothr/task-2");
    create(&repo, &first).unwrap();
    create(&repo, &second).unwrap();
    // A branch of that name (without a folder) counts as taken too.
    git_in(&repo, &["branch", "mothr/task-3"]);
    assert_eq!(plan(&repo, &root, "task", None).unwrap().branch, "mothr/task-4");
    assert_eq!(plan(&repo, &root, "", None).unwrap().branch, "mothr/chat");
}

#[test]
fn a_repo_without_commits_says_so() {
    let t = tempfile::tempdir().unwrap();
    git_in(t.path(), &["init", "-b", "main"]);
    let err = plan(t.path(), &t.path().join("w"), "x", None).unwrap_err();
    assert!(err.to_string().contains("no commits"), "{err}");
}

#[test]
fn a_failed_create_leaves_nothing_behind() {
    let (_t, repo, root) = repo();
    let p = plan(&repo, &root, "x", Some("no-such-branch")).unwrap();
    assert!(create(&repo, &p).is_err());
    assert!(!p.path.exists());
    assert!(!branches(&repo).contains("mothr/x"));
}

#[test]
fn worktreeinclude_copies_matching_ignored_files() {
    let (_t, repo, root) = repo();
    std::fs::write(repo.join(".gitignore"), ".env\n*.log\nbuild/\nnode_modules/\n").unwrap();
    std::fs::write(repo.join(INCLUDE_FILE), "# local setup\n.env\nbuild/\n!*.log\n").unwrap();
    git_in(&repo, &["add", "-A"]);
    git_in(&repo, &["commit", "-m", "setup"]);
    std::fs::write(repo.join(".env"), "KEY=1\n").unwrap();
    std::fs::write(repo.join("debug.log"), "noise\n").unwrap();
    std::fs::create_dir_all(repo.join("build/out")).unwrap();
    std::fs::write(repo.join("build/out/app.bin"), "bin").unwrap();
    std::fs::create_dir_all(repo.join("node_modules/dep")).unwrap();
    std::fs::write(repo.join("node_modules/dep/.env"), "nope").unwrap();
    let p = plan(&repo, &root, "inc", None).unwrap();
    let copied = create(&repo, &p).unwrap();
    assert_eq!(std::fs::read_to_string(p.path.join(".env")).unwrap(), "KEY=1\n");
    assert!(p.path.join("build/out/app.bin").is_file());
    // Ignored and not listed: left alone.
    assert!(!p.path.join("debug.log").exists());
    assert!(!p.path.join("node_modules").exists());
    assert_eq!(copied.len(), 2);
}

#[test]
fn no_include_file_copies_nothing() {
    let (_t, repo, root) = repo();
    std::fs::write(repo.join(".gitignore"), ".env\n").unwrap();
    git_in(&repo, &["add", "-A"]);
    git_in(&repo, &["commit", "-m", "ignore"]);
    std::fs::write(repo.join(".env"), "KEY=1\n").unwrap();
    let p = plan(&repo, &root, "none", None).unwrap();
    assert!(create(&repo, &p).unwrap().is_empty());
    assert!(!p.path.join(".env").exists());
}

#[test]
fn status_sees_changes_and_unmerged_commits() {
    let (_t, repo, root) = repo();
    let p = plan(&repo, &root, "st", None).unwrap();
    create(&repo, &p).unwrap();
    let clean = status(&repo, &p.path, &p.branch);
    assert_eq!(clean, WorktreeStatus { exists: true, uncommitted: 0, unmerged: 0 });
    assert!(!clean.at_risk());
    commit(&p.path, "b.txt", "two\n");
    std::fs::write(p.path.join("c.txt"), "x").unwrap();
    let s = status(&repo, &p.path, &p.branch);
    assert_eq!((s.uncommitted, s.unmerged), (1, 1));
    // Merged into main: no longer only here.
    git_in(&repo, &["merge", "--ff-only", &p.branch]);
    assert_eq!(status(&repo, &p.path, &p.branch).unmerged, 0);
}

#[test]
fn removing_stops_at_work_that_would_be_lost() {
    let (_t, repo, root) = repo();
    let p = plan(&repo, &root, "rm", None).unwrap();
    create(&repo, &p).unwrap();
    commit(&p.path, "b.txt", "two\n");
    // Unmerged commits only matter when the branch goes too.
    let err = remove(&repo, &p.path, &p.branch, true, false).unwrap_err();
    assert!(err.to_string().contains("1 commit not merged"), "{err}");
    assert!(p.path.exists());
    std::fs::write(p.path.join("dirty.txt"), "x").unwrap();
    let err = remove(&repo, &p.path, &p.branch, false, false).unwrap_err();
    assert!(err.to_string().contains("1 uncommitted file"), "{err}");
    assert!(p.path.exists());
    // Forced: both go.
    remove(&repo, &p.path, &p.branch, true, true).unwrap();
    assert!(!p.path.exists());
    assert!(!branches(&repo).contains("mothr/rm"));
}

#[test]
fn removing_keeps_the_branch_unless_asked() {
    let (_t, repo, root) = repo();
    let p = plan(&repo, &root, "keep", None).unwrap();
    create(&repo, &p).unwrap();
    commit(&p.path, "b.txt", "two\n");
    remove(&repo, &p.path, &p.branch, false, false).unwrap();
    assert!(!p.path.exists());
    assert!(branches(&repo).contains("mothr/keep"));
    // The commits are still there on the branch.
    assert_eq!(unmerged(&repo, &p.branch).unwrap(), 1);
    assert!(!status(&repo, &p.path, &p.branch).exists);
}

#[test]
fn a_worktree_deleted_by_hand_is_pruned() {
    let (_t, repo, root) = repo();
    let p = plan(&repo, &root, "gone", None).unwrap();
    create(&repo, &p).unwrap();
    std::fs::remove_dir_all(&p.path).unwrap();
    assert!(git(&repo, &["worktree", "list"]).unwrap().contains("gone"));
    prune(&repo).unwrap();
    assert!(!git(&repo, &["worktree", "list"]).unwrap().contains("gone"));
    // And removing what's already gone still works, deleting the branch.
    remove(&repo, &p.path, &p.branch, true, true).unwrap();
    assert!(!branches(&repo).contains("mothr/gone"));
}
