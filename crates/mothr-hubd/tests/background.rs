//! The background hub as a real process: a chat whose agent keeps working while no desktop is
//! connected, a desktop that comes back and finds the whole transcript, settings that round-trip,
//! and quitting with "keep chats running" off, which stops everything. Runs `mothr-hubd` on a
//! throwaway `MOTHR_HOME` with a stand-in for Claude Code (a Python script speaking stream-json).

#![cfg(unix)]

use mothr_client::local::{Feed, HubClient, Options};
use mothr_core::*;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use tokio::sync::mpsc::UnboundedReceiver;

/// Answers the handshake, then says "tick 1" … "tick 12", a third of a second apart, to one prompt.
const FAKE_CLAUDE: &str = r#"#!/usr/bin/env python3
import json, os, sys, time
if len(sys.argv) > 1 and sys.argv[1] == "--version":
    print("2.0.0 (Claude Code)"); sys.exit(0)
def out(o):
    print(json.dumps(o), flush=True)
for line in sys.stdin:
    m = json.loads(line)
    if m.get("type") == "control_request":
        out({"type": "control_response", "response": {"subtype": "success", "request_id": m["request_id"], "response": {"models": [], "commands": []}}})
    elif m.get("type") == "user":
        # Only the chat's own agent: Mothr also starts one to name the chat, which ends at once.
        open(os.environ["FAKE_PID_FILE"], "w").write(str(os.getpid()))
        for i in range(1, 13):
            time.sleep(0.33)
            out({"type": "assistant", "message": {"id": "m%d" % i, "role": "assistant", "content": [{"type": "text", "text": "tick %d" % i}]}})
        out({"type": "result", "subtype": "success", "usage": {}})
"#;

fn alive(pid: u32) -> bool {
    Path::new(&format!("/proc/{pid}")).exists() && std::fs::read_to_string(format!("/proc/{pid}/stat")).is_ok_and(|s| !s.contains(") Z "))
}

fn wait_for(what: &str, secs: u64, mut ok: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(secs);
    while Instant::now() < deadline {
        if ok() {
            return;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    panic!("timed out waiting for {what}");
}

/// What the desktop holds: the chats, kept by the same reducer.
#[derive(Default)]
struct Mirror {
    sessions: Vec<SessionState>,
    agents: Vec<AgentInstall>,
}

impl Mirror {
    fn apply(&mut self, feed: Feed) {
        match feed {
            Feed::Snapshot(s, _) => {
                self.sessions = s.sessions;
                self.agents = s.agents;
            }
            Feed::Event(e) => match *e {
                HubEvent::Agents { agents } => self.agents = agents,
                HubEvent::SessionCreated { state } => self.sessions.push(*state),
                HubEvent::Session { id, event } => {
                    if let Some(s) = self.sessions.iter_mut().find(|s| s.meta.id == id) {
                        s.apply(&event);
                    }
                }
                HubEvent::SessionMeta { meta } => {
                    if let Some(s) = self.sessions.iter_mut().find(|s| s.meta.id == meta.id) {
                        s.meta = meta;
                    }
                }
                _ => {}
            },
            Feed::Link(_) | Feed::Transcript(_) => {}
        }
    }

    fn ticks(&self) -> Vec<String> {
        self.sessions
            .iter()
            .flat_map(|s| s.entries.iter())
            .filter_map(|e| match e {
                Entry::Assistant { text, .. } => Some(text.clone()),
                _ => None,
            })
            .collect()
    }
}

/// Feed `mirror` until `done` says so.
async fn follow(feed: &mut UnboundedReceiver<Feed>, mirror: &mut Mirror, what: &str, done: impl Fn(&Mirror) -> bool) {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
    while !done(mirror) {
        match tokio::time::timeout_at(deadline, feed.recv()).await {
            Ok(Some(item)) => mirror.apply(item),
            _ => panic!("timed out waiting for {what}"),
        }
    }
}

fn options() -> Options {
    Options::local(env!("CARGO_PKG_VERSION").into(), Some(PathBuf::from(env!("CARGO_BIN_EXE_mothr-hubd"))))
}

#[test]
fn a_chat_keeps_working_while_the_desktop_is_away_and_everything_stops_when_asked() {
    let home = std::env::temp_dir().join(format!("mothr-hubd-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&home);
    std::fs::create_dir_all(&home).unwrap();
    let agent = home.join("claude-stand-in");
    std::fs::write(&agent, FAKE_CLAUDE).unwrap();
    std::fs::set_permissions(&agent, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    let pid_file = home.join("agent.pid");
    // SAFETY: this test binary runs this one test, so nothing else reads the environment.
    unsafe {
        std::env::set_var("MOTHR_HOME", &home);
        std::env::set_var("FAKE_PID_FILE", &pid_file);
    }
    let mut settings = Settings { project_roots: vec![home.clone()], usage_poll_secs: 0, github_actions: false, ..Default::default() };
    settings.agents.insert(AgentKind::ClaudeCode, AgentOverride { program: Some(agent.clone()), ..Default::default() });
    settings.save().unwrap();

    let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().unwrap();

    // The first desktop starts the hub (detached) and starts a chat.
    let (hub, mut feed) = rt.block_on(HubClient::start(rt.handle().clone(), options())).expect("the hub starts");
    let hub_pid = HubState::read().expect("the hub wrote its state").pid;
    assert_eq!(hub.info().pid, hub_pid);
    let mut seen = Mirror::default();
    rt.block_on(follow(&mut feed, &mut seen, "the stand-in agent to be found", |m| m.agents.iter().any(|a| a.kind == AgentKind::ClaudeCode && a.transport.is_some())));
    let id = hub
        .dispatch(AppCommand::NewSession {
            agent: AgentKind::ClaudeCode,
            kind: SessionKind::Chat,
            project: home.clone(),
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
        .expect("the chat starts")
        .expect("with an id");
    rt.block_on(follow(&mut feed, &mut seen, "the first tick", |m| m.ticks().iter().any(|t| t == "tick 1")));
    let agent_pid: u32 = std::fs::read_to_string(&pid_file).unwrap().trim().parse().unwrap();
    assert!(alive(agent_pid));

    // The desktop goes away, as when its window closes with "keep chats running" on.
    hub.quit(true);
    drop(feed);
    drop(hub);
    std::thread::sleep(Duration::from_millis(1500));
    assert!(alive(hub_pid), "the hub outlives the desktop");
    assert!(alive(agent_pid), "and so does the agent");

    // The next desktop finds the same hub, and the transcript has every tick, once, in order.
    let (hub, mut feed) = rt.block_on(HubClient::start(rt.handle().clone(), options())).expect("the hub is found");
    assert_eq!(hub.info().pid, hub_pid, "the same hub, not a new one");
    let mut seen = Mirror::default();
    let all: Vec<String> = (1..=12).map(|i| format!("tick {i}")).collect();
    rt.block_on(follow(&mut feed, &mut seen, "the whole count", |m| m.ticks() == all));
    rt.block_on(follow(&mut feed, &mut seen, "the chat to be ready again", |m| m.sessions.iter().any(|s| s.meta.id == id && s.meta.status == SessionStatus::Idle)));
    assert_eq!(seen.ticks(), all);

    // Settings go to the hub and come back from it.
    let mut s = hub.settings();
    s.warn_threshold = 0.9;
    s.keep_chats_running = false;
    hub.update_settings(s);
    assert!(!hub.settings().keep_chats_running, "the change is visible at once");
    wait_for("the hub to have saved the settings", 10, || Settings::load().warn_threshold == 0.9 && !Settings::load().keep_chats_running);
    assert!(!rt.block_on(hub.remote_state()).unwrap().status.running);

    // A shell's raw bytes: a late viewer is replayed what was written, and keystrokes get there.
    hub.dispatch(AppCommand::TerminalOpen { id, cwd: Some(home.clone()) }).unwrap();
    rt.block_on(async {
        let (mut tx, mut rx) = hub.open_stream(&format!("/api/terminals/{id}/stream")).await.expect("the terminal streams").split();
        assert!(tx.binary(b"echo mothr-fi''rst\r".to_vec()).await);
        let mut bytes = Vec::new();
        let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
        while !String::from_utf8_lossy(&bytes).contains("mothr-first") {
            match tokio::time::timeout_at(deadline, rx.next()).await {
                // Frames are a tag byte (0: bytes the shell wrote) and the bytes.
                Ok(Some(mothr_client::local::Frame::Binary(b))) if b.first() == Some(&0) => bytes.extend_from_slice(&b[1..]),
                Ok(Some(_)) => {}
                _ => panic!("the shell never answered: {}", String::from_utf8_lossy(&bytes)),
            }
        }
    });

    // A new chat is working when the desktop quits with the setting off: all of it stops.
    hub.dispatch(AppCommand::Session { id, command: SessionCommand::Prompt { text: "again".into(), attachments: vec![], delivery: Delivery::Normal } }).unwrap();
    rt.block_on(follow(&mut feed, &mut seen, "a new tick", |m| m.ticks().len() > 12));
    hub.quit(hub.settings().keep_chats_running);
    wait_for("the hub to exit", 10, || !alive(hub_pid));
    wait_for("the agent to stop", 10, || !alive(agent_pid));
    assert!(HubState::read().is_none(), "the hub took its state file with it");
    // The chats were saved on the way out.
    let saved = std::fs::read_to_string(sessions_dir().join(format!("{id}.json"))).unwrap();
    assert!(saved.contains("tick 12"));

    drop(hub);
    rt.shutdown_background();
    let _ = std::fs::remove_dir_all(&home);
}
