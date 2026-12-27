//! What a chat's checkout holds, read from git: edits a script made (not the agent's edit tool),
//! committed work on the chat's branch, and a commit of just some of the files. Runs against a
//! throwaway `MOTHR_HOME` and a stand-in agent.
#![cfg(unix)]

use mothr_core::*;
use mothr_hub::Hub;
use std::path::Path;
use std::process::Command;
use std::sync::Arc;
use std::time::{Duration, Instant};

fn git(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(["-c", "user.name=Tester", "-c", "user.email=t@example.com", "-c", "commit.gpgsign=false"])
        .args(args)
        .output()
        .unwrap();
    assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8_lossy(&out.stdout).into_owned()
}

fn wait(what: &str, mut done: impl FnMut() -> bool) {
    let until = Instant::now() + Duration::from_secs(30);
    while !done() {
        assert!(Instant::now() < until, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn paths(c: &GitChanges) -> Vec<&str> {
    c.files.iter().map(|f| f.path.as_str()).collect()
}

#[test]
fn a_worktree_chat_shows_what_a_script_changed() {
    let home = std::env::temp_dir().join(format!("mothr-changes-test-{}-{}", std::process::id(), chrono::Utc::now().timestamp_nanos_opt().unwrap_or(0)));
    std::fs::create_dir_all(&home).unwrap();
    // SAFETY: this test binary runs this one test, so nothing else reads the environment.
    unsafe { std::env::set_var("MOTHR_HOME", &home) };
    let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().unwrap();

    let repo = home.join("app");
    std::fs::create_dir_all(&repo).unwrap();
    git(&repo, &["init", "-b", "main"]);
    std::fs::write(repo.join("a.txt"), "one\n").unwrap();
    std::fs::write(repo.join("b.txt"), "bee\n").unwrap();
    git(&repo, &["add", "-A"]);
    git(&repo, &["commit", "-m", "first"]);

    let agent = home.join("claude-stand-in");
    std::fs::write(&agent, "#!/bin/sh\n[ \"$1\" = \"--version\" ] && echo \"2.0.0 (Claude Code)\" && exit 0\nexec sleep 60\n").unwrap();
    std::fs::set_permissions(&agent, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    let mut settings = Settings { project_roots: vec![home.clone()], usage_poll_secs: 0, ..Default::default() };
    settings.agents.insert(AgentKind::ClaudeCode, AgentOverride { program: Some(agent.clone()), ..Default::default() });
    let hub: Arc<Hub> = Hub::start(rt.handle().clone(), settings);
    wait("the stand-in agent to be found", || hub.snapshot().agents.iter().any(|a| a.kind == AgentKind::ClaudeCode && a.transport.is_some()));

    let new_chat = |worktree: Option<WorktreeRequest>| {
        hub.dispatch(AppCommand::NewSession {
            agent: AgentKind::ClaudeCode,
            kind: SessionKind::Chat,
            project: repo.clone(),
            mode: PermissionMode::Ask,
            model: None,
            effort: None,
            context: None,
            prompt: Some("work".into()),
            workspace: None,
            extra_projects: vec![],
            worktree,
            account: None,
        })
        .unwrap()
        .unwrap()
    };
    let id = new_chat(Some(WorktreeRequest::default()));
    wait("the worktree", || hub.session(id).unwrap().meta.worktree.is_some_and(|w| !w.creating));
    let w = hub.session(id).unwrap().meta.worktree.unwrap();

    assert!(hub.chat_changes(id, ChangesQuery { patches: true, ..Default::default() }).unwrap().files.is_empty());

    // The agent's shell commands: a rewritten file, a generated one, a deleted one.
    std::fs::write(w.path.join("a.txt"), "one\ntwo\n").unwrap();
    std::fs::create_dir_all(w.path.join("gen")).unwrap();
    std::fs::write(w.path.join("gen/out.txt"), "generated\n").unwrap();
    std::fs::remove_file(w.path.join("b.txt")).unwrap();

    let list = hub.chat_changes(id, ChangesQuery::default()).unwrap();
    assert!(list.worktree);
    assert_eq!(list.against, "main");
    assert_eq!(paths(&list), ["a.txt", "b.txt", "gen/out.txt"]);
    assert!(list.files.iter().all(|f| f.patch.is_empty()), "the list has no patches");
    let one = hub.chat_changes(id, ChangesQuery { only: Some("a.txt"), ..Default::default() }).unwrap();
    assert_eq!(paths(&one), ["a.txt"]);
    assert!(one.files[0].patch.contains("+two"));
    let all = hub.chat_changes(id, ChangesQuery { patches: true, ..Default::default() }).unwrap();
    assert!(all.files.iter().all(|f| !f.patch.is_empty()));

    // Commit two of the three files; the third stays a change.
    hub.dispatch(AppCommand::GitCommit { id, message: "feat: some".into(), paths: Some(vec!["a.txt".into(), "gen/out.txt".into()]) }).unwrap();
    wait("the commit", || git(&w.path, &["log", "--format=%s", "-1"]).trim() == "feat: some");
    let after = hub.chat_changes(id, ChangesQuery::default()).unwrap();
    // Committed work on the branch is still the chat's change; the deletion is still uncommitted.
    assert_eq!(paths(&after), ["a.txt", "b.txt", "gen/out.txt"]);
    assert_eq!(git(&w.path, &["status", "--porcelain"]).trim(), "D b.txt");
    // What a commit would take is only what isn't committed.
    let todo = hub.chat_changes(id, ChangesQuery { uncommitted: true, ..Default::default() }).unwrap();
    assert_eq!((paths(&todo), todo.worktree), (vec!["b.txt"], false));

    // A chat on the main checkout compares with its last commit, and only sees what is uncommitted.
    let plain = new_chat(None);
    std::fs::write(repo.join("c.txt"), "mine\n").unwrap();
    let on_main = hub.chat_changes(plain, ChangesQuery::default()).unwrap();
    assert_eq!((on_main.worktree, on_main.against.as_str(), paths(&on_main)), (false, "HEAD", vec!["c.txt"]));
    assert!(hub.chat_changes(SessionId::new_v4(), ChangesQuery::default()).is_err());
}
