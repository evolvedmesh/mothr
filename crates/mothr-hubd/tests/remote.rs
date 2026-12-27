//! A desktop's `HubClient` against a hub on "another computer": a `mothr-hubd` of its own home,
//! listening on an address and reached by its pairing link (what the SSH forward leads to is the
//! same thing, a base address and a token). The chats arrive as outlines and their transcripts
//! page in on request, repos are read through the hub's git route, and a watch tells when one
//! changed. Runs a stand-in for Claude Code (a Python script speaking stream-json).

#![cfg(unix)]

use mothr_client::local::{Feed, Frame, HubClient, Options, Target};
use mothr_client::pages::Pages;
use mothr_core::*;
use mothr_git::rpc::Call;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

const FAKE_CLAUDE: &str = r#"#!/usr/bin/env python3
import json, sys
if len(sys.argv) > 1 and sys.argv[1] == "--version":
    print("2.0.0 (Claude Code)"); sys.exit(0)
def out(o):
    print(json.dumps(o), flush=True)
for line in sys.stdin:
    m = json.loads(line)
    if m.get("type") == "control_request":
        out({"type": "control_response", "response": {"subtype": "success", "request_id": m["request_id"], "response": {"models": [], "commands": []}}})
    elif m.get("type") == "user":
        for i in range(1, 6):
            out({"type": "assistant", "message": {"id": "m%d" % i, "role": "assistant", "content": [{"type": "text", "text": "tick %d" % i}]}})
        out({"type": "result", "subtype": "success", "usage": {}})
"#;

const TOKEN: &str = "remote-test-token-0123456789-abcdefghijklmnop";

fn git(dir: &Path, args: &[&str]) {
    let ok = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(["-c", "user.name=t", "-c", "user.email=t@t", "-c", "commit.gpgsign=false"])
        .args(args)
        .stdout(Stdio::null())
        .status()
        .unwrap()
        .success();
    assert!(ok, "git {args:?}");
}

fn free_port() -> u16 {
    std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap().local_addr().unwrap().port()
}

/// Kills the hub when the test ends, however it ends.
struct Hub(std::process::Child);

impl Drop for Hub {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[test]
fn a_desktop_works_with_a_hub_on_another_computer() {
    let root = std::env::temp_dir().join(format!("mothr-remote-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let home = root.join("remote-home");
    let work = root.join("work");
    std::fs::create_dir_all(&home).unwrap();
    std::fs::create_dir_all(&work).unwrap();
    let agent = root.join("claude-stand-in");
    std::fs::write(&agent, FAKE_CLAUDE).unwrap();
    std::fs::set_permissions(&agent, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    // The remote computer's settings: where its agent is, and the token its link carries.
    // SAFETY: this test binary runs this one test, so nothing else reads the environment.
    unsafe { std::env::set_var("MOTHR_HOME", &home) };
    let mut settings = Settings { project_roots: vec![work.clone()], usage_poll_secs: 0, github_actions: false, ..Default::default() };
    settings.remote.token = TOKEN.into();
    settings.agents.insert(AgentKind::ClaudeCode, AgentOverride { program: Some(agent), ..Default::default() });
    settings.save().unwrap();
    unsafe { std::env::remove_var("MOTHR_HOME") };

    let repo = work.join("repo");
    std::fs::create_dir_all(&repo).unwrap();
    git(&repo, &["init", "-q", "-b", "main"]);
    std::fs::write(repo.join("a.txt"), "one\n").unwrap();
    git(&repo, &["add", "."]);
    git(&repo, &["commit", "-q", "-m", "first"]);

    let port = free_port();
    let child = Command::new(env!("CARGO_BIN_EXE_mothr-hubd"))
        .args(["--listen", &format!("127.0.0.1:{port}"), "--service"])
        .env("MOTHR_HOME", &home)
        .env("MOTHR_HUB_LOG", "stderr")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let hub_process = Hub(child);

    let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().unwrap();
    let options = Options { version: env!("CARGO_PKG_VERSION").into(), binary: None, target: Target::Link { base: format!("http://127.0.0.1:{port}"), token: TOKEN.into() } };
    // The hub takes a moment to listen.
    let deadline = Instant::now() + Duration::from_secs(30);
    let (hub, mut feed) = loop {
        match rt.block_on(HubClient::start(rt.handle().clone(), options.clone())) {
            Ok(linked) => break linked,
            Err(e) if Instant::now() < deadline => {
                let _ = e;
                std::thread::sleep(Duration::from_millis(200));
            }
            Err(e) => panic!("never connected: {e}"),
        }
    };
    assert!(!hub.is_local());

    rt.block_on(async {
        // Chats come as outlines, for a hub that isn't this computer's.
        let first = loop {
            if let Feed::Snapshot(snapshot, on_demand) = tokio::time::timeout(Duration::from_secs(20), feed.recv()).await.expect("a snapshot").expect("the feed") {
                break (snapshot, on_demand);
            }
        };
        assert!(first.1, "the hub was asked for outlines");
        let mut sessions: Vec<SessionState> = first.0.sessions;
        // The hub looks for its agents when it starts.
        let mut found = first.0.agents.iter().any(|a| a.kind == AgentKind::ClaudeCode && a.transport.is_some());
        while !found {
            if let Feed::Event(e) = tokio::time::timeout(Duration::from_secs(30), feed.recv()).await.expect("the agents to be found").expect("the feed")
                && let HubEvent::Agents { agents } = *e
            {
                found = agents.iter().any(|a| a.kind == AgentKind::ClaudeCode && a.transport.is_some());
            }
        }
        let mut pages = Pages::default();
        pages.snapshot(true, vec![]);

        // A chat of five lines.
        let starter = hub.clone();
        let project = repo.clone();
        let id = tokio::task::spawn_blocking(move || {
            starter.dispatch(AppCommand::NewSession {
                agent: AgentKind::ClaudeCode,
                kind: SessionKind::Chat,
                project,
                mode: PermissionMode::Ask,
                model: None,
                effort: None,
                context: None,
                prompt: Some("count".into()),
                workspace: None,
                extra_projects: vec![],
                worktree: None,
                account: None,
            })
        })
        .await
        .unwrap()
        .expect("the chat starts")
        .expect("with an id");
        let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
        loop {
            let item = tokio::time::timeout_at(deadline, feed.recv()).await.expect("the chat to finish").expect("the feed");
            if let Feed::Event(e) = item {
                match *e {
                    HubEvent::SessionCreated { state } => {
                        assert!(state.entries.len() <= 1, "a chat created comes as an outline");
                        sessions.push(*state);
                    }
                    HubEvent::Session { id: sid, event } => {
                        if let Some(s) = sessions.iter_mut().find(|s| s.meta.id == sid) {
                            pages.apply(s, &event);
                        }
                    }
                    HubEvent::SessionMeta { meta } => {
                        if let Some(s) = sessions.iter_mut().find(|s| s.meta.id == meta.id) {
                            s.meta = meta;
                        }
                    }
                    _ => {}
                }
            }
            if sessions.iter().any(|s| s.meta.id == id && s.meta.status == SessionStatus::Idle && s.entries.iter().any(|e| matches!(e, Entry::Assistant { text, .. } if text == "tick 5"))) {
                break;
            }
        }
        // Opening the chat asks for its transcript: the page arrives with the chat itself.
        pages.open(id);
        let want = pages.next_requests(|i| sessions.iter().any(|s| s.meta.id == i)).pop().expect("the open chat is asked for");
        hub.request_transcript(want.session_id, want.before);
        loop {
            let Feed::Transcript(page) = tokio::time::timeout(Duration::from_secs(20), feed.recv()).await.expect("a page").expect("the feed") else { continue };
            let s = sessions.iter_mut().find(|s| s.meta.id == page.session_id).unwrap();
            assert!(pages.transcript(s, page.state, page.entries, page.unloaded));
            break;
        }
        let texts: Vec<String> = sessions.iter().find(|s| s.meta.id == id).unwrap().entries.iter().filter_map(|e| if let Entry::Assistant { text, .. } = e { Some(text.clone()) } else { None }).collect();
        assert_eq!(texts, ["tick 1", "tick 2", "tick 3", "tick 4", "tick 5"]);
        assert!(pages.has_transcript(id));
    });

    // Git runs on the hub's computer, by path.
    let snapshot: mothr_git::Snapshot = hub.post("/api/git", &serde_json::to_value(Call::Snapshot { repo: repo.clone(), filter: mothr_git::Filter::default() }).unwrap()).expect("git answers");
    assert_eq!(snapshot.branch.as_deref(), Some("main"));
    assert_eq!(snapshot.commits.iter().map(|c| c.subject.as_str()).collect::<Vec<_>>(), ["first"]);
    let message: String = hub
        .post("/api/git", &serde_json::to_value(Call::Perform { repo: repo.clone(), action: mothr_git::Action::CreateBranch { name: "topic".into(), at: "HEAD".into(), checkout: false, replace: false } }).unwrap())
        .expect("the action runs");
    let _ = message;
    let branches: Vec<String> = hub.post("/api/git", &serde_json::to_value(Call::LocalBranches { repo: repo.clone() }).unwrap()).unwrap();
    assert!(branches.contains(&"topic".to_string()), "{branches:?}");
    let nope = hub.post::<serde_json::Value>("/api/git", &serde_json::to_value(Call::Snapshot { repo: root.join("nowhere"), filter: mothr_git::Filter::default() }).unwrap());
    assert!(nope.is_err(), "a folder that isn't a repo is an error, not a hang");

    // Designs, and files by path: what the Design page and the artifact panel read.
    mothr_design::ensure_scaffold(&repo, "Acme").unwrap();
    let found: Vec<mothr_design::FoundFiles> = hub.post("/api/design/found", &serde_json::json!({ "candidates": [repo.clone()] })).expect("designs are found");
    assert_eq!(found.iter().filter(|f| f.project == repo).count(), 1);
    let files: mothr_design::DesignFiles = hub.post("/api/design/files", &serde_json::json!({ "project": repo.clone() })).unwrap();
    assert!(files.system.is_some_and(|s| s.contains("Acme")));
    let made: serde_json::Value = hub.post("/api/design/workspace", &serde_json::json!({ "name": "login-1206-101500" })).unwrap();
    assert!(made["path"].as_str().is_some_and(|p| p.ends_with("designs/login-1206-101500") && Path::new(p).is_dir()));
    assert!(hub.post::<serde_json::Value>("/api/design/workspace", &serde_json::json!({ "name": "../escape" })).is_err());
    let readme = repo.join("a.txt");
    let bytes = hub.fetch_file(&readme).expect("a file is fetched by its whole path");
    assert_eq!(bytes, std::fs::read(&readme).unwrap());
    assert!(hub.fetch_file(Path::new("relative.txt")).is_err());
    #[derive(serde::Deserialize)]
    struct Stat {
        modified_ms: Option<u64>,
    }
    let stat: Stat = hub.get("/api/fs/stat", &[("path", readme.display().to_string())]).unwrap();
    assert!(stat.modified_ms.is_some());
    let sent = hub.upload_file("../shot.png", b"png".to_vec()).expect("an attachment is stored on the hub's computer");
    assert!(sent.starts_with(home.join("data/images")) && sent.to_string_lossy().ends_with("-shot.png"), "{sent:?}");
    assert_eq!(std::fs::read(&sent).unwrap(), b"png");

    // A watch says when the repo changed.
    rt.block_on(async {
        let (_tx, mut rx) = hub.open_stream(&format!("/api/watch?kind=repo&path={}", repo.display())).await.expect("the watch opens").split();
        // Let the watcher settle, then commit.
        tokio::time::sleep(Duration::from_millis(500)).await;
        git(&repo, &["commit", "-q", "--allow-empty", "-m", "second"]);
        let told = tokio::time::timeout(Duration::from_secs(15), async {
            loop {
                match rx.next().await {
                    Some(Frame::Text(t)) if t == "changed" => return true,
                    Some(_) => {}
                    None => return false,
                }
            }
        })
        .await;
        assert_eq!(told, Ok(true), "the watch tells about the commit");
    });

    // The phone pairs with the same hub by the same link (no desktop app anywhere): the phone
    // client's own connection, with transcripts on demand.
    {
        let link = format!("http://127.0.0.1:{port}/?token={TOKEN}");
        let phone = mothr_client::MothrClient::new(link).expect("the link is a pairing link");
        phone.connect();
        let deadline = Instant::now() + Duration::from_secs(20);
        let mut rev = 0;
        while !phone.connection().loaded {
            assert!(Instant::now() < deadline, "the phone never got the hub's chats");
            rev = phone.wait_for_change(rev, 500);
        }
        let chats = phone.chat_groups(String::new());
        let chat = chats.iter().flat_map(|g| g.chats.iter()).find(|c| c.title == "count").expect("the phone lists the chat");
        let id = chat.id.clone();
        while phone.chat(id.clone()).is_none_or(|d| d.loading) {
            assert!(Instant::now() < deadline, "the phone never got the transcript");
            rev = phone.wait_for_change(rev, 500);
        }
        phone.disconnect();
    }

    // The desktop leaving leaves the other computer's hub alone.
    let pid = hub_process.0.id();
    hub.quit(false);
    drop(hub);
    std::thread::sleep(Duration::from_millis(500));
    assert!(Path::new(&format!("/proc/{pid}")).exists(), "the hub carries on");

    drop(hub_process);
    rt.shutdown_background();
    let _: PathBuf = root.clone();
    let _ = std::fs::remove_dir_all(&root);
}
