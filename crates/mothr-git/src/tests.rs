use super::*;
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

fn commit(dir: &Path, file: &str, text: &str, msg: &str) {
    std::fs::write(dir.join(file), text).unwrap();
    git_in(dir, &["add", "-A"]);
    git_in(dir, &["commit", "-m", msg]);
}

/// main: a - b - M, feature: a - b - c - M (a merge)
fn repo() -> tempfile::TempDir {
    let t = tempfile::tempdir().unwrap();
    let d = t.path();
    git_in(d, &["init", "-b", "main"]);
    commit(d, "a.txt", "one\n", "first");
    commit(d, "b.txt", "two\n", "second");
    git_in(d, &["checkout", "-b", "feature"]);
    commit(d, "c.txt", "three\n", "feature work");
    git_in(d, &["checkout", "main"]);
    commit(d, "d.txt", "four\n", "main work");
    git_in(d, &["merge", "--no-ff", "feature", "-m", "merge feature"]);
    git_in(d, &["tag", "v1"]);
    t
}

fn c(hash: &str, parents: &[&str]) -> Commit {
    Commit { hash: hash.into(), parents: parents.iter().map(|p| p.to_string()).collect(), author: String::new(), email: String::new(), time: 0, refs: vec![], subject: String::new() }
}

#[test]
fn a_straight_history_is_one_lane() {
    let rows = layout(&[c("c", &["b"]), c("b", &["a"]), c("a", &[])]);
    assert!(rows.iter().all(|r| r.node == 0 && r.cols == 1));
    assert!(rows[0].up.is_empty() && rows[0].down.len() == 1);
    assert_eq!(rows[1].up.len(), 1);
    assert!(rows[2].down.is_empty());
}

#[test]
fn a_merge_opens_a_lane_and_closes_it_again() {
    // m merges b into a's line; both come from a.
    let rows = layout(&[c("m", &["x", "b"]), c("b", &["a"]), c("x", &["a"]), c("a", &[])]);
    // m: node 0, two parents: lane 0 (x) and a new lane 1 (b).
    assert_eq!(rows[0].down.iter().map(|l| l.col).collect::<Vec<_>>(), vec![0, 1]);
    assert_ne!(rows[0].down[0].color, rows[0].down[1].color);
    // b sits in lane 1, with lane 0 passing by.
    assert_eq!(rows[1].node, 1);
    assert_eq!(rows[1].pass.iter().map(|l| l.col).collect::<Vec<_>>(), vec![0]);
    // x sits in lane 0 with lane 1 (waiting for a) passing by; its parent a is in lane 1, so
    // its line bends over to join it.
    assert_eq!(rows[2].node, 0);
    assert_eq!(rows[2].down.iter().map(|l| l.col).collect::<Vec<_>>(), vec![1]);
    assert_eq!(rows[2].pass.iter().map(|l| l.col).collect::<Vec<_>>(), vec![1]);
    // a ends the lane.
    assert_eq!(rows[3].node, 1);
    assert_eq!(rows[3].up.len(), 1);
}

#[test]
fn log_output_parses() {
    let out = format!(
        "h1{FS}p1 p2{FS}Ann{FS}a@x{FS}100{FS}HEAD -> refs/heads/main, refs/remotes/origin/main, refs/remotes/origin/HEAD, tag: refs/tags/v1{FS}subject one{RS}\nh2{FS}{FS}Bob{FS}b@x{FS}50{FS}{FS}root{RS}\n"
    );
    let commits = parse_log(&out);
    assert_eq!(commits.len(), 2);
    assert_eq!(commits[0].parents, vec!["p1", "p2"]);
    assert_eq!(
        commits[0].refs,
        vec![
            RefLabel { kind: RefKind::Head, name: "main".into() },
            RefLabel { kind: RefKind::Remote, name: "origin/main".into() },
            RefLabel { kind: RefKind::Tag, name: "v1".into() },
        ]
    );
    assert!(commits[1].parents.is_empty() && commits[1].refs.is_empty());
    assert_eq!(commits[1].subject, "root");
}

#[test]
fn changes_pair_names_with_numbers() {
    let files = parse_changes("M\tsrc/a.rs\nA\tnew.txt\nR100\told.rs\tnew.rs\n", "3\t1\tsrc/a.rs\n5\t0\tnew.txt\n0\t0\told.rs => new.rs\n");
    assert_eq!(files.len(), 3);
    assert_eq!((files[0].added, files[0].removed, files[0].status), (3, 1, FileStatus::Modified));
    assert_eq!(files[2].old_path.as_deref(), Some("old.rs"));
    assert_eq!(files[2].path, "new.rs");
}

#[test]
fn a_real_repo_reads_back_with_its_graph() {
    let t = repo();
    let snap = snapshot(t.path(), &Filter::default()).unwrap();
    assert_eq!(snap.branch.as_deref(), Some("main"));
    assert_eq!(snap.commits.len(), 5);
    assert_eq!(snap.commits[0].subject, "merge feature");
    assert_eq!(snap.commits[0].parents.len(), 2);
    assert!(snap.commits[0].refs.iter().any(|r| r.kind == RefKind::Tag && r.name == "v1"));
    assert!(snap.commits[0].refs.iter().any(|r| r.kind == RefKind::Head && r.name == "main"));
    assert!(snap.branches.contains(&"feature".to_string()));
    assert_eq!(snap.rows.len(), 5);
    assert!(snap.rows.iter().any(|r| r.cols >= 2), "the merge needs a second lane");
    assert_eq!(snap.uncommitted.files, 0);
    // One branch only.
    let only = snapshot(t.path(), &Filter { branch: Some("feature".into()), ..Default::default() }).unwrap();
    assert_eq!(only.commits.len(), 3);
    // A limit leaves "more".
    let few = snapshot(t.path(), &Filter { limit: 2, ..Default::default() }).unwrap();
    assert!(few.more && few.commits.len() == 2);
}

#[test]
fn details_and_patches() {
    let t = repo();
    let snap = snapshot(t.path(), &Filter::default()).unwrap();
    let work = snap.commits.iter().find(|c| c.subject == "main work").unwrap();
    let d = details(t.path(), &work.hash).unwrap();
    assert_eq!(d.message, "main work");
    assert_eq!(d.files.len(), 1);
    assert_eq!((d.files[0].path.as_str(), d.files[0].status, d.files[0].added), ("d.txt", FileStatus::Added, 1));
    let patch = file_patch(t.path(), PatchOf::Commit(&work.hash), &d.files[0]).unwrap();
    assert!(patch.contains("+four"), "{patch}");
    // The root commit has no parent to compare with.
    let root = snap.commits.last().unwrap();
    let rd = details(t.path(), &root.hash).unwrap();
    assert_eq!(rd.files.len(), 1);
    assert!(file_patch(t.path(), PatchOf::Commit(&root.hash), &rd.files[0]).unwrap().contains("+one"));
    // Two commits.
    let cmp = compare(t.path(), &root.hash, &snap.commits[0].hash).unwrap();
    assert_eq!(cmp.len(), 3);
}

#[test]
fn uncommitted_changes_show_up() {
    let t = repo();
    std::fs::write(t.path().join("a.txt"), "one\nchanged\n").unwrap();
    std::fs::write(t.path().join("untracked.txt"), "new\n").unwrap();
    assert_eq!(snapshot(t.path(), &Filter::default()).unwrap().uncommitted.files, 2);
    let files = uncommitted_files(t.path()).unwrap();
    assert!(files.iter().any(|f| f.path == "a.txt" && f.added == 1));
    let new = files.iter().find(|f| f.path == "untracked.txt").unwrap();
    assert!(file_patch(t.path(), PatchOf::WorkingTree, new).unwrap().contains("+new"));
}

#[test]
fn actions_change_the_repo_and_refuse_bad_names() {
    let t = repo();
    let d = t.path();
    perform(d, &Action::CreateBranch { name: "topic".into(), at: "feature".into(), checkout: true }).unwrap();
    assert_eq!(snapshot(d, &Filter::default()).unwrap().branch.as_deref(), Some("topic"));
    perform(d, &Action::Checkout("main".into())).unwrap();
    perform(d, &Action::RenameBranch { from: "topic".into(), to: "topic2".into() }).unwrap();
    perform(d, &Action::DeleteBranch { name: "topic2".into(), force: false, remote: None }).unwrap();
    perform(d, &Action::CreateTag { name: "v2".into(), at: "main".into(), push: false }).unwrap();
    assert!(snapshot(d, &Filter::default()).unwrap().commits[0].refs.iter().any(|r| r.name == "v2"));
    perform(d, &Action::DeleteTag("v2".into())).unwrap();
    // Reset moves the branch; a hard reset is flagged as destructive.
    let first = snapshot(d, &Filter::default()).unwrap().commits.last().unwrap().hash.clone();
    let reset = Action::Reset { to: first.clone(), mode: ResetMode::Hard };
    assert!(reset.destructive());
    perform(d, &reset).unwrap();
    assert_eq!(snapshot(d, &Filter { branch: Some("main".into()), ..Default::default() }).unwrap().commits.len(), 1);
    // Names that git would read as options or ranges never reach it.
    for bad in ["--force", "-D", "a..b", "x y", "", "a^", "a:b"] {
        assert!(perform(d, &Action::Checkout(bad.into())).is_err(), "{bad}");
    }
    assert!(perform(d, &Action::CherryPick { hash: "not-hex".into(), record_origin: false, mainline: None }).is_err());
}

#[test]
fn an_empty_repo_is_fine() {
    let t = tempfile::tempdir().unwrap();
    git_in(t.path(), &["init", "-b", "main"]);
    let snap = snapshot(t.path(), &Filter::default()).unwrap();
    assert!(snap.commits.is_empty() && snap.head.is_none());
}

#[test]
fn the_watcher_notices_a_commit_but_not_a_read() {
    let t = repo();
    let (_w, rx) = watch(t.path()).unwrap();
    // Reading doesn't wake it.
    snapshot(t.path(), &Filter::default()).unwrap();
    std::thread::sleep(std::time::Duration::from_millis(700));
    assert!(rx.try_recv().is_err(), "a read woke the watcher");
    commit(t.path(), "e.txt", "five\n", "more");
    let got = (0..40).any(|_| {
        std::thread::sleep(std::time::Duration::from_millis(100));
        rx.try_recv().is_ok()
    });
    assert!(got, "a commit didn't wake the watcher");
}

#[test]
fn clean_up_offers_merged_and_gone_branches_and_says_what_is_unmerged() {
    // origin with main; a clone with branches: merged, unmerged-but-gone, and unmerged-kept.
    let origin = repo();
    let t = tempfile::tempdir().unwrap();
    let clone = t.path().join("clone");
    git_in(t.path(), &["clone", origin.path().to_str().unwrap(), clone.to_str().unwrap()]);
    let c = clone.as_path();
    git_in(c, &["checkout", "-b", "done", "main"]);
    git_in(c, &["checkout", "main"]);
    // squashed: pushed, its commit never merged, and deleted on the remote.
    git_in(c, &["checkout", "-b", "squashed"]);
    commit(c, "s.txt", "s\n", "squashed work");
    git_in(c, &["push", "-u", "origin", "squashed"]);
    git_in(c, &["checkout", "main"]);
    git_in(origin.path(), &["branch", "-D", "squashed"]);
    // kept: merged, but it still tracks a live branch on the remote (a long-lived branch).
    git_in(c, &["checkout", "-b", "kept", "main"]);
    git_in(c, &["push", "-u", "origin", "kept"]);
    git_in(c, &["checkout", "main"]);
    // wip: local commits, no upstream: never offered.
    git_in(c, &["checkout", "-b", "wip"]);
    commit(c, "w.txt", "w\n", "wip");
    git_in(c, &["checkout", "main"]);
    perform(c, &Action::Fetch).unwrap();
    let found = cleanup_candidates(c).unwrap();
    let names: Vec<&str> = found.iter().map(|s| s.name.as_str()).collect();
    assert!(names.contains(&"done") && names.contains(&"squashed") && !names.contains(&"wip") && !names.contains(&"main") && !names.contains(&"kept"), "{found:?}");
    let sq = found.iter().find(|s| s.name == "squashed").unwrap();
    assert!(sq.gone && !sq.merged && sq.unmerged == 1);
    assert!(found.iter().find(|s| s.name == "done").unwrap().merged);
    perform(c, &Action::DeleteBranches(vec!["done".into(), "squashed".into()])).unwrap();
    assert!(cleanup_candidates(c).unwrap().is_empty());
    assert!(perform(c, &Action::DeleteBranches(vec!["--all".into()])).is_err());
}

#[test]
fn merges_cherry_picks_and_archives() {
    let t = repo();
    let d = t.path();
    git_in(d, &["checkout", "-b", "side", "main~1"]);
    commit(d, "x.txt", "x\n", "side work");
    let side = snapshot(d, &Filter { branch: Some("side".into()), ..Default::default() }).unwrap().commits[0].hash.clone();
    git_in(d, &["checkout", "main"]);
    perform(d, &Action::CherryPick { hash: side.clone(), record_origin: true, mainline: None }).unwrap();
    let head = details(d, &snapshot(d, &Filter::default()).unwrap().head.unwrap()).unwrap();
    assert!(head.message.contains("cherry picked from commit"), "{}", head.message);
    // The merge commit on main reverts against its first parent.
    let merge = snapshot(d, &Filter::default()).unwrap().commits.iter().find(|c| c.parents.len() == 2).unwrap().hash.clone();
    perform(d, &Action::Revert { hash: merge, mainline: Some(1) }).unwrap();
    perform(d, &Action::Merge { target: "side".into(), no_ff: true }).unwrap();
    assert_eq!(snapshot(d, &Filter::default()).unwrap().commits[0].parents.len(), 2);
    let zip = d.join("out.zip");
    perform(d, &Action::Archive { what: "main".into(), path: zip.clone() }).unwrap();
    assert!(std::fs::metadata(&zip).unwrap().len() > 0);
}

#[test]
fn tracking_says_how_far_behind_a_branch_is() {
    let origin = repo();
    let t = tempfile::tempdir().unwrap();
    let clone = t.path().join("clone");
    git_in(t.path(), &["clone", origin.path().to_str().unwrap(), clone.to_str().unwrap()]);
    let c = clone.as_path();
    assert_eq!(tracking(c, "main").map(|t| (t.behind, t.ahead)), Some((0, 0)));
    commit(origin.path(), "n.txt", "n\n", "new on origin");
    commit(origin.path(), "m.txt", "m\n", "newer on origin");
    perform(c, &Action::Fetch).unwrap();
    let tr = tracking(c, "main").unwrap();
    assert_eq!((tr.upstream.as_str(), tr.behind, tr.ahead), ("origin/main", 2, 0));
    perform(c, &Action::Pull).unwrap();
    assert_eq!(tracking(c, "main").unwrap().behind, 0);
    git_in(c, &["checkout", "-b", "local"]);
    assert_eq!(tracking(c, "local"), None);
}
