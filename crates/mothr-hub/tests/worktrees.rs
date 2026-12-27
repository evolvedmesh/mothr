//! A chat in its own git worktree: made in the background, the agent started in it, kept across
//! restarts, and removed only when asked. Runs against a throwaway `MOTHR_HOME`, with a stand-in
//! for Claude Code that records where it was started.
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
    let until = Instant::now() + Duration::from_secs(20);
    while !done() {
        assert!(Instant::now() < until, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn start(rt: &tokio::runtime::Runtime, home: &Path, agent: &Path) -> Arc<Hub> {
    let mut settings = Settings { project_roots: vec![home.to_path_buf()], usage_poll_secs: 0, ..Default::default() };
    settings.agents.insert(AgentKind::ClaudeCode, AgentOverride { program: Some(agent.to_path_buf()), ..Default::default() });
    let hub = Hub::start(rt.handle().clone(), settings);
    wait("the stand-in agent to be found", || hub.snapshot().agents.iter().any(|a| a.kind == AgentKind::ClaudeCode && a.transport.is_some()));
    hub
}

fn new_chat(project: &Path, prompt: &str, worktree: Option<WorktreeRequest>) -> AppCommand {
    AppCommand::NewSession {
        agent: AgentKind::ClaudeCode,
        kind: SessionKind::Chat,
        project: project.to_path_buf(),
        mode: PermissionMode::Ask,
        model: None,
        effort: None,
        context: None,
        prompt: Some(prompt.into()),
        workspace: None,
        extra_projects: vec![],
        worktree,
        account: None,
    }
}

#[test]
fn a_chat_runs_in_its_own_worktree() {
    let home = std::env::temp_dir().join(format!("mothr-wt-test-{}-{}", std::process::id(), chrono::Utc::now().timestamp_nanos_opt().unwrap_or(0)));
    std::fs::create_dir_all(&home).unwrap();
    // SAFETY: this test binary runs this one test, so nothing else reads the environment.
    unsafe { std::env::set_var("MOTHR_HOME", &home) };
    let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().unwrap();

    // A repo with a file only the checkout of it has, and a plain folder.
    let repo = home.join("app");
    std::fs::create_dir_all(&repo).unwrap();
    git(&repo, &["init", "-b", "main"]);
    std::fs::write(repo.join("a.txt"), "one\n").unwrap();
    std::fs::write(repo.join(".gitignore"), ".env\n").unwrap();
    std::fs::write(repo.join(".worktreeinclude"), ".env\n").unwrap();
    git(&repo, &["add", "-A"]);
    git(&repo, &["commit", "-m", "first"]);
    std::fs::write(repo.join(".env"), "KEY=1\n").unwrap();
    let plain = home.join("plain");
    std::fs::create_dir_all(&plain).unwrap();

    // The stand-in: answers `--version`, otherwise records its working directory and waits.
    let marker = home.join("started-in.txt");
    let agent = home.join("claude-stand-in");
    std::fs::write(&agent, format!("#!/bin/sh\n[ \"$1\" = \"--version\" ] && echo \"2.0.0 (Claude Code)\" && exit 0\npwd >> '{}'\nexec sleep 60\n", marker.display())).unwrap();
    std::fs::set_permissions(&agent, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();

    let hub = start(&rt, &home, &agent);

    // Not a repo: refused up front, nothing made.
    let err = hub.dispatch(new_chat(&plain, "hello", Some(WorktreeRequest::default()))).unwrap_err();
    assert!(err.to_string().contains("git"), "{err}");
    assert!(hub.snapshot().sessions.is_empty());

    // A chat in a worktree: its branch is named from the prompt, its folder is under Mothr's data.
    let id = hub.dispatch(new_chat(&repo, "Fix the login bug", Some(WorktreeRequest::default()))).unwrap().unwrap();
    let w = hub.session(id).unwrap().meta.worktree.expect("the chat has a worktree at once");
    assert_eq!(w.branch, "mothr/fix-the-login-bug");
    assert_eq!(w.base, "main");
    assert!(w.path.starts_with(worktrees_dir()));
    wait("the worktree to be made", || hub.session(id).unwrap().meta.worktree.is_some_and(|w| !w.creating));
    assert!(w.path.join("a.txt").is_file());
    assert_eq!(std::fs::read_to_string(w.path.join(".env")).unwrap(), "KEY=1\n", ".worktreeinclude files come along");
    assert_eq!(git(&w.path, &["rev-parse", "--abbrev-ref", "HEAD"]).trim(), "mothr/fix-the-login-bug");
    assert_eq!(git(&repo, &["rev-parse", "--abbrev-ref", "HEAD"]).trim(), "main", "the repo's own checkout is left alone");

    // The agent starts in the worktree, not in the repo.
    let started = |p: &Path| std::fs::read_to_string(&marker).unwrap_or_default().lines().any(|l| Path::new(l) == p);
    wait("the agent to start in the worktree", || started(&w.path));
    assert!(!started(&repo));
    let meta = hub.session(id).unwrap().meta;
    assert_eq!(meta.cwd(), w.path);
    assert_eq!(meta.project, repo, "the chat still belongs to the repo it came from");
    // The folder can be browsed (the web client and the phone ask for it by path).
    assert!(hub.list_dir(&w.path, "").unwrap().entries.iter().any(|e| e.name == "a.txt"));

    // A second chat with the same words gets a name of its own.
    let second = hub.dispatch(new_chat(&repo, "Fix the login bug", Some(WorktreeRequest::default()))).unwrap().unwrap();
    assert_eq!(hub.session(second).unwrap().meta.worktree.unwrap().branch, "mothr/fix-the-login-bug-2");
    // A chat without the option runs in the repo itself.
    let plain_chat = hub.dispatch(new_chat(&repo, "no worktree", None)).unwrap().unwrap();
    assert!(hub.session(plain_chat).unwrap().meta.worktree.is_none());
    wait("the chat to start in the repo", || started(&repo));

    // What it holds is saved with the chat, and read back after a restart (nothing is re-made).
    hub.shutdown();
    drop(hub);
    let hub = start(&rt, &home, &agent);
    let loaded = hub.session(id).unwrap().meta;
    assert_eq!(loaded.worktree, Some(Worktree { creating: false, ..w.clone() }));
    assert_eq!(loaded.status, SessionStatus::Ended);

    // Removing asks first: changes that aren't committed stop it, and the chat stays.
    std::fs::write(w.path.join("wip.txt"), "wip").unwrap();
    assert_eq!(hub.worktree_status(id).unwrap(), WorktreeStatus { exists: true, uncommitted: 1, unmerged: 0 });
    let err = hub.dispatch(AppCommand::RemoveWorktree { id, delete_branch: false, force: false }).unwrap_err();
    assert!(err.to_string().contains("1 uncommitted file"), "{err}");
    assert!(w.path.is_dir());
    // Deleting a chat never removes its worktree.
    hub.dispatch(AppCommand::Delete { id: second }).unwrap();
    assert!(hub.session(second).is_none());
    let second_path = git(&repo, &["worktree", "list", "--porcelain"]);
    assert!(second_path.contains("fix-the-login-bug-2"), "still there: {second_path}");

    // Agreed: the folder goes, the branch stays, the chat can't go on.
    hub.dispatch(AppCommand::RemoveWorktree { id, delete_branch: false, force: true }).unwrap();
    wait("the worktree to be removed", || hub.session(id).unwrap().meta.worktree.is_some_and(|w| w.removed));
    assert!(!w.path.exists());
    assert!(git(&repo, &["branch", "--list"]).contains("mothr/fix-the-login-bug"));
    let err = hub.dispatch(AppCommand::Resume { id }).unwrap_err();
    assert!(err.to_string().contains("worktree is gone"), "{err}");

    hub.shutdown();
    drop(hub);
    rt.shutdown_background();
    let _ = std::fs::remove_dir_all(&home);
}
