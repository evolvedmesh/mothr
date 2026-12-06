use super::*;
use mothr_core::GitFileStatus::*;
use std::path::PathBuf;
use std::process::Command;

fn git_in(dir: &Path, args: &[&str]) {
    let out = Command::new("git").arg("-C").arg(dir).args(args).output().unwrap();
    assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
}

fn write(repo: &Path, name: &str, text: impl AsRef<[u8]>) {
    let path = repo.join(name);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

/// A repo on `main` with a few files in its first commit.
fn repo() -> (tempfile::TempDir, PathBuf) {
    let t = tempfile::tempdir().unwrap();
    let repo = t.path().join("app");
    std::fs::create_dir(&repo).unwrap();
    git_in(&repo, &["init", "-b", "main"]);
    for (k, v) in [("user.name", "Tester"), ("user.email", "t@example.com"), ("commit.gpgsign", "false")] {
        git_in(&repo, &["config", k, v]);
    }
    write(&repo, ".gitignore", "*.log\ntarget/\n");
    write(&repo, "a.txt", "one\ntwo\nthree\n");
    write(&repo, "old.txt", "bye\n");
    write(&repo, "ren.txt", "a line\nanother line\nand a third one\nplus a fourth\n");
    write(&repo, "run.sh", "echo hi\n");
    write(&repo, "pic.bin", [0u8, 1, 2, 3]);
    git_in(&repo, &["add", "-A"]);
    git_in(&repo, &["commit", "-m", "first"]);
    (t, repo)
}

fn names(c: &GitChanges) -> Vec<&str> {
    c.files.iter().map(|f| f.path.as_str()).collect()
}

fn file<'a>(c: &'a GitChanges, path: &str) -> &'a GitFile {
    c.files.iter().find(|f| f.path == path).unwrap_or_else(|| panic!("{path} isn't in {:?}", names(c)))
}

const ALL: Options<'static> = Options { patches: true, only: None };

#[test]
fn a_clean_checkout_has_no_changes() {
    let (_t, repo) = repo();
    let c = changes(&repo, None, ALL).unwrap();
    assert!(c.files.is_empty() && c.omitted == 0);
    assert_eq!(c.against, "HEAD");
}

#[test]
fn a_script_edit_a_new_file_a_deletion_and_a_rename() {
    let (_t, repo) = repo();
    // What a shell command or a codegen step leaves behind, not an edit-tool call.
    write(&repo, "a.txt", "one\nTWO\nthree\nfour\n");
    write(&repo, "gen/out.txt", "generated\n");
    write(&repo, "debug.log", "ignored\n");
    std::fs::remove_file(repo.join("old.txt")).unwrap();
    git_in(&repo, &["mv", "ren.txt", "renamed.txt"]);

    let c = changes(&repo, None, ALL).unwrap();
    assert_eq!(names(&c), ["a.txt", "old.txt", "renamed.txt", "gen/out.txt"], "debug.log is ignored");

    let a = file(&c, "a.txt");
    assert_eq!((a.status, a.added, a.removed, a.untracked), (Modified, 2, 1, false));
    assert!(a.patch.starts_with("diff --git a/a.txt b/a.txt"), "{}", a.patch);
    assert!(a.patch.contains("-two\n+TWO\n"));

    let old = file(&c, "old.txt");
    assert_eq!((old.status, old.removed), (Deleted, 1));

    let moved = file(&c, "renamed.txt");
    assert_eq!((moved.status, moved.old_path.as_deref()), (Renamed, Some("ren.txt")));

    let new = file(&c, "gen/out.txt");
    assert_eq!((new.status, new.added, new.untracked), (Added, 1, true));
    assert!(new.patch.contains("new file mode 100644") && new.patch.contains("@@ -0,0 +1,1 @@\n+generated\n"), "{}", new.patch);
}

#[test]
fn the_list_without_patches_has_the_counts() {
    let (_t, repo) = repo();
    write(&repo, "a.txt", "one\n");
    write(&repo, "new.txt", "x\ny\n");
    let c = changes(&repo, None, Options::default()).unwrap();
    assert!(c.files.iter().all(|f| f.patch.is_empty()));
    assert_eq!((file(&c, "a.txt").added, file(&c, "a.txt").removed), (0, 2));
    assert_eq!(file(&c, "new.txt").added, 2);
}

#[test]
fn one_file_with_its_patch() {
    let (_t, repo) = repo();
    write(&repo, "a.txt", "changed\n");
    write(&repo, "new.txt", "x\n");
    let tracked = changes(&repo, None, Options { patches: false, only: Some("a.txt") }).unwrap();
    assert_eq!(names(&tracked), ["a.txt"]);
    assert!(tracked.files[0].patch.contains("+changed"));
    let untracked = changes(&repo, None, Options { patches: false, only: Some("new.txt") }).unwrap();
    assert_eq!(names(&untracked), ["new.txt"]);
    assert!(untracked.files[0].patch.contains("+x"));
    assert!(changes(&repo, None, Options { patches: true, only: Some("../etc/passwd") }).is_err());
}

#[test]
fn staged_and_unstaged_edits_both_count() {
    let (_t, repo) = repo();
    write(&repo, "a.txt", "staged\n");
    git_in(&repo, &["add", "a.txt"]);
    write(&repo, "a.txt", "staged\nthen more\n");
    let c = changes(&repo, None, ALL).unwrap();
    // Against HEAD it is one change: the file as it is now.
    assert_eq!(names(&c), ["a.txt"]);
    assert!(c.files[0].patch.contains("+then more"));
}

#[test]
fn a_worktree_shows_what_its_branch_committed_since_the_base() {
    let (_t, repo) = repo();
    git_in(&repo, &["checkout", "-b", "mothr/feature"]);
    write(&repo, "feature.txt", "feature\n");
    write(&repo, "a.txt", "one\ntwo\nthree\nfeature\n");
    git_in(&repo, &["add", "-A"]);
    git_in(&repo, &["commit", "-m", "work"]);
    // Later work on main isn't the chat's.
    git_in(&repo, &["checkout", "main"]);
    write(&repo, "elsewhere.txt", "main moved on\n");
    git_in(&repo, &["add", "-A"]);
    git_in(&repo, &["commit", "-m", "main moves on"]);
    git_in(&repo, &["checkout", "mothr/feature"]);
    write(&repo, "later.txt", "uncommitted\n");

    let c = changes(&repo, Some("main"), ALL).unwrap();
    assert_eq!(c.against, "main");
    assert!(c.worktree);
    assert_eq!(names(&c), ["a.txt", "feature.txt", "later.txt"]);
    assert!(!file(&c, "feature.txt").untracked && file(&c, "later.txt").untracked);

    // Without a base the same checkout only shows what isn't committed.
    let head = changes(&repo, None, ALL).unwrap();
    assert_eq!(names(&head), ["later.txt"]);

    // A base that doesn't exist falls back to the last commit.
    let gone = changes(&repo, Some("nope"), ALL).unwrap();
    assert_eq!((gone.against.as_str(), names(&gone)), ("HEAD", vec!["later.txt"]));
}

#[test]
fn binary_files_are_listed_but_not_dumped() {
    let (_t, repo) = repo();
    write(&repo, "pic.bin", [9u8, 0, 0, 7, 7]);
    write(&repo, "new.bin", [0u8, 255, 0, 1]);
    let c = changes(&repo, None, ALL).unwrap();
    for name in ["pic.bin", "new.bin"] {
        let f = file(&c, name);
        assert!(f.binary, "{name}");
        assert!(f.patch.contains("Binary files") && !f.patch.contains("@@"), "{}", f.patch);
        assert_eq!((f.added, f.removed), (0, 0));
    }
}

#[test]
#[cfg(unix)]
fn a_mode_change_has_no_lines() {
    use std::os::unix::fs::PermissionsExt as _;
    let (_t, repo) = repo();
    std::fs::set_permissions(repo.join("run.sh"), std::fs::Permissions::from_mode(0o755)).unwrap();
    let c = changes(&repo, None, ALL).unwrap();
    let f = file(&c, "run.sh");
    assert_eq!(f.mode, Some(("100644".into(), "100755".into())));
    assert_eq!((f.added, f.removed), (0, 0));
    assert!(f.patch.contains("old mode 100644") && f.patch.contains("new mode 100755"), "{}", f.patch);
}

#[test]
fn big_files_are_clipped() {
    let (_t, repo) = repo();
    // Past the line limit: counted, no patch.
    write(&repo, "gen.txt", "x\n");
    git_in(&repo, &["add", "gen.txt"]);
    git_in(&repo, &["commit", "-m", "gen"]);
    write(&repo, "gen.txt", "y\n".repeat(MAX_PATCH_LINES + 5));
    // Past the byte limit: cut at a line end.
    let long = format!("{}\n", "y".repeat(100));
    write(&repo, "wide.txt", long.repeat(MAX_PATCH_BYTES / 50));
    // Too big to even read.
    write(&repo, "huge.txt", vec![b'z'; MAX_UNTRACKED_BYTES as usize + 1]);
    let c = changes(&repo, None, ALL).unwrap();
    let gen_file = file(&c, "gen.txt");
    assert!(gen_file.clipped && gen_file.patch.is_empty() && gen_file.added == MAX_PATCH_LINES + 5);
    let wide = file(&c, "wide.txt");
    assert!(wide.clipped && wide.patch.len() <= MAX_PATCH_BYTES && wide.patch.ends_with('\n'));
    assert!(wide.patch.starts_with("diff --git"));
    let huge = file(&c, "huge.txt");
    assert!(huge.clipped && huge.patch.is_empty());
}

#[test]
fn many_untracked_files_are_capped_and_counted() {
    let (_t, repo) = repo();
    for i in 0..MAX_FILES + 20 {
        write(&repo, &format!("gen/f{i:04}.txt"), "x\n");
    }
    let c = changes(&repo, None, Options::default()).unwrap();
    assert_eq!((c.files.len(), c.omitted), (MAX_FILES, 20));
}

#[test]
fn paths_with_spaces_and_unicode() {
    let (_t, repo) = repo();
    write(&repo, "my notes é.txt", "hi\n");
    write(&repo, "a b.txt", "x\n");
    git_in(&repo, &["add", "a b.txt"]);
    git_in(&repo, &["commit", "-m", "spaced"]);
    write(&repo, "a b.txt", "y\n");
    let c = changes(&repo, None, ALL).unwrap();
    assert_eq!(names(&c), ["a b.txt", "my notes é.txt"]);
    assert!(file(&c, "a b.txt").patch.contains("+y"));
}

/// Wait for the watch to report, up to a few seconds.
fn reported(rx: &async_channel::Receiver<()>) -> bool {
    (0..60).any(|_| {
        std::thread::sleep(std::time::Duration::from_millis(100));
        rx.try_recv().is_ok()
    })
}

#[test]
fn the_watch_reports_what_a_script_writes() {
    let (_t, repo) = repo();
    write(&repo, "src/lib.rs", "fn main() {}\n");
    git_in(&repo, &["add", "-A"]);
    git_in(&repo, &["commit", "-m", "src"]);
    let rx = crate::watch_tree(&repo);
    std::thread::sleep(std::time::Duration::from_millis(500));
    // An edit in place, then a new file in a new folder.
    write(&repo, "src/lib.rs", "fn main() { println!(); }\n");
    assert!(reported(&rx), "no report for an edit");
    write(&repo, "gen/out.txt", "x\n");
    assert!(reported(&rx), "no report for a new folder");
    // The new folder is watched too, once the folders are read again.
    std::thread::sleep(std::time::Duration::from_secs(6));
    while rx.try_recv().is_ok() {}
    write(&repo, "gen/more.txt", "y\n");
    assert!(reported(&rx), "no report inside the new folder");
}

#[test]
fn a_repo_without_commits() {
    let t = tempfile::tempdir().unwrap();
    git_in(t.path(), &["init", "-b", "main"]);
    write(t.path(), "a.txt", "one\n");
    let c = changes(t.path(), None, ALL).unwrap();
    assert_eq!(names(&c), ["a.txt"]);
}
