//! Permission modes: a chat only ever holds a mode its agent has, and the mode last chosen for an
//! agent is where its next new chat starts (when the setting is on). Runs against a throwaway
//! `MOTHR_HOME`.

use mothr_core::*;
use mothr_hub::Hub;

fn save(home: &std::path::Path, agent: AgentKind, mode: PermissionMode) -> SessionId {
    let meta = SessionMeta::new(agent, SessionKind::Chat, home.to_path_buf(), mode);
    let id = meta.id;
    std::fs::write(sessions_dir().join(format!("{id}.json")), serde_json::to_vec(&SessionState::new(meta)).unwrap()).unwrap();
    id
}

#[test]
fn chats_keep_to_their_agents_modes_and_the_last_one_is_remembered() {
    let home = std::env::temp_dir().join(format!("mothr-modes-test-{}-{}", std::process::id(), chrono::Utc::now().timestamp_nanos_opt().unwrap_or(0)));
    std::fs::create_dir_all(&home).unwrap();
    // SAFETY: this test binary runs this one test, so nothing else reads the environment.
    unsafe { std::env::set_var("MOTHR_HOME", &home) };
    let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(1).enable_all().build().unwrap();

    // Chats saved when every agent shared one list of modes.
    std::fs::create_dir_all(sessions_dir()).unwrap();
    let copilot = save(&home, AgentKind::Copilot, PermissionMode::AcceptEdits);
    let hermes = save(&home, AgentKind::Hermes, PermissionMode::AllowAll);
    let claude = save(&home, AgentKind::ClaudeCode, PermissionMode::AllowAll);

    let settings = Settings { project_roots: vec![home.clone()], usage_poll_secs: 3600, remember_permission_mode: true, ..Default::default() };
    let hub = Hub::start(rt.handle().clone(), settings);
    let mode = |id| hub.session(id).unwrap().meta.permission_mode;
    assert_eq!(mode(copilot), PermissionMode::Ask, "Copilot has no accept-edits mode");
    assert_eq!(mode(hermes), PermissionMode::DontAsk, "Hermes' nearest to allow-all");
    assert_eq!(mode(claude), PermissionMode::AllowAll, "Claude Code has it, as Bypass Permissions");

    let set = |id, mode| hub.dispatch(AppCommand::Session { id, command: SessionCommand::SetMode { mode } });
    let (snap, mut rx) = hub.snapshot_and_subscribe();
    assert_eq!(snap.new_chat_modes[&AgentKind::Copilot], PermissionMode::Ask);

    // Another agent's mode is refused and changes nothing.
    let err = set(copilot, PermissionMode::AcceptEdits).unwrap_err().to_string();
    assert!(err.contains("GitHub Copilot"), "{err}");
    assert!(set(claude, PermissionMode::Autopilot).is_err());
    assert_eq!(mode(copilot), PermissionMode::Ask);
    assert_eq!(hub.settings().last_modes.len(), 0);

    // Its own is taken and becomes where the next Copilot chat starts, which every client is told.
    set(copilot, PermissionMode::Autopilot).unwrap();
    set(copilot, PermissionMode::Plan).unwrap();
    assert_eq!(mode(copilot), PermissionMode::Plan);
    assert_eq!(hub.snapshot().new_chat_modes[&AgentKind::Copilot], PermissionMode::Plan);
    assert_eq!(hub.snapshot().new_chat_modes[&AgentKind::ClaudeCode], PermissionMode::Ask);
    let told = std::iter::from_fn(|| rx.try_recv().ok()).any(|e| matches!(e, HubEvent::NewChatModes { modes } if modes[&AgentKind::Copilot] == PermissionMode::Plan));
    assert!(told, "clients hear about the new start mode");

    // A mode that approves everything isn't carried into the next chat.
    set(claude, PermissionMode::AcceptEdits).unwrap();
    set(claude, PermissionMode::AllowAll).unwrap();
    assert_eq!(hub.snapshot().new_chat_modes[&AgentKind::ClaudeCode], PermissionMode::AcceptEdits);

    // Off, nothing is kept.
    let mut s = hub.settings();
    s.remember_permission_mode = false;
    hub.update_settings(s);
    set(copilot, PermissionMode::Ask).unwrap();
    assert_eq!(hub.settings().last_modes[&AgentKind::Copilot], PermissionMode::Plan);
    assert_eq!(hub.snapshot().new_chat_modes[&AgentKind::Copilot], PermissionMode::Ask);
}
