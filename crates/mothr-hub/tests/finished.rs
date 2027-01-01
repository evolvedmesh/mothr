//! A chat whose turn ended is unread on every device right away, so each can tell its user. Runs
//! against a throwaway `MOTHR_HOME` and a stand-in for the `claude` binary.
#![cfg(unix)]

use mothr_core::*;
use mothr_hub::Hub;
use std::time::{Duration, Instant};

/// Answers a prompt with one line.
const CLAUDE: &str = r#"#!/bin/sh
if [ "$1" = --version ]; then echo '2.1.0 (Claude Code)'; exit; fi
while read -r line; do
  case "$line" in
    *'"type":"user"'*)
      echo '{"type":"system","subtype":"init","session_id":"s","model":"m","tools":[],"cwd":"/"}'
      echo '{"type":"result","subtype":"success","is_error":false,"result":"done","session_id":"s"}';;
    *'"initialize"'*) echo '{"type":"control_response","response":{"subtype":"success","request_id":"mothr-1","response":{}}}';;
  esac
done
"#;

#[test]
fn everyone_hears_that_a_chat_is_unread() {
    use std::os::unix::fs::PermissionsExt;
    let home = std::env::temp_dir().join(format!("mothr-finished-test-{}", std::process::id()));
    std::fs::create_dir_all(&home).unwrap();
    // SAFETY: this test binary runs this one test, so nothing else reads the environment.
    unsafe { std::env::set_var("MOTHR_HOME", &home) };
    let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().unwrap();
    let claude = home.join("claude");
    std::fs::write(&claude, CLAUDE).unwrap();
    std::fs::set_permissions(&claude, std::fs::Permissions::from_mode(0o755)).unwrap();
    let mut settings = Settings { project_roots: vec![home.clone()], usage_poll_secs: 0, ..Default::default() };
    for kind in AgentKind::ALL {
        settings.agents.insert(kind, AgentOverride { disabled: kind != AgentKind::ClaudeCode, ..Default::default() });
    }
    settings.agents.get_mut(&AgentKind::ClaudeCode).unwrap().program = Some(claude);
    let hub = Hub::start(rt.handle().clone(), settings);
    let (_, mut events) = hub.snapshot_and_subscribe();
    let deadline = Instant::now() + Duration::from_secs(20);
    while !hub.snapshot().agents.iter().any(|a| a.kind == AgentKind::ClaudeCode && a.version.is_some()) {
        assert!(Instant::now() < deadline, "the agent was never found");
        std::thread::sleep(Duration::from_millis(20));
    }
    hub.dispatch(AppCommand::NewSession {
        agent: AgentKind::ClaudeCode,
        kind: SessionKind::Chat,
        project: home.clone(),
        mode: PermissionMode::Ask,
        model: None,
        effort: None,
        context: None,
        prompt: Some("hello".into()),
        workspace: None,
        extra_projects: vec![],
        worktree: None,
        account: None,
    })
    .unwrap();
    // What a device holds, kept up with events alone.
    let mut held: Option<SessionState> = None;
    loop {
        match events.try_recv() {
            Ok(HubEvent::SessionCreated { state }) => held = Some(*state),
            Ok(HubEvent::Session { event, .. }) => _ = held.as_mut().unwrap().apply(&event),
            Ok(HubEvent::SessionMeta { meta }) => held.as_mut().unwrap().meta = meta,
            Ok(_) => {}
            Err(_) => std::thread::sleep(Duration::from_millis(10)),
        }
        let told = held.as_ref().map(|s| s.attention()).unwrap_or_default();
        if told.iter().any(|a| a.kind == NotifyKind::Finished) {
            break;
        }
        assert!(Instant::now() < deadline, "never heard: {:?}", held.map(|s| s.meta));
    }
    let _ = std::fs::remove_dir_all(&home);
}
