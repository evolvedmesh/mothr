//! The titles Mothr gives agent conversations outlive the chats, so the resume list can name a
//! conversation the way Mothr did. Runs against a throwaway `MOTHR_HOME`.

use mothr_core::*;
use mothr_hub::Hub;
use std::collections::BTreeMap;

fn titles() -> BTreeMap<String, String> {
    serde_json::from_str(&std::fs::read_to_string(data_dir().join("titles.json")).unwrap_or_default()).unwrap_or_default()
}

#[test]
fn titles_are_remembered_by_agent_conversation() {
    let home = std::env::temp_dir().join(format!("mothr-titles-test-{}-{}", std::process::id(), chrono::Utc::now().timestamp_nanos_opt().unwrap_or(0)));
    std::fs::create_dir_all(&home).unwrap();
    // SAFETY: this test binary runs this one test, so nothing else reads the environment.
    unsafe { std::env::set_var("MOTHR_HOME", &home) };
    let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(1).enable_all().build().unwrap();

    // A Copilot chat Mothr titled, saved before titles were remembered.
    let mut meta = SessionMeta::new(AgentKind::Copilot, SessionKind::Chat, home.clone(), PermissionMode::Ask);
    meta.title = "Fix the flaky upload test".into();
    meta.titled = true;
    meta.agent_session_id = Some("abc-123".into());
    let id = meta.id;
    // And one without a title of its own yet: nothing to remember.
    let mut fresh = SessionMeta::new(AgentKind::Copilot, SessionKind::Chat, home.clone(), PermissionMode::Ask);
    fresh.agent_session_id = Some("def-456".into());
    std::fs::create_dir_all(sessions_dir()).unwrap();
    for m in [meta, fresh] {
        std::fs::write(sessions_dir().join(format!("{}.json", m.id)), serde_json::to_vec(&SessionState::new(m)).unwrap()).unwrap();
    }

    let settings = Settings { project_roots: vec![home.clone()], usage_poll_secs: 3600, ..Default::default() };
    let hub = Hub::start(rt.handle().clone(), settings);
    let t = titles();
    assert_eq!(t.get("copilot:abc-123").map(String::as_str), Some("Fix the flaky upload test"), "known chats are noted on start: {t:?}");
    assert!(!t.contains_key("copilot:def-456"));

    // A rename is noted when the chat is saved.
    hub.dispatch(AppCommand::Rename { id, title: "Upload test, take two".into() }).unwrap();
    hub.shutdown();
    assert_eq!(titles().get("copilot:abc-123").map(String::as_str), Some("Upload test, take two"));

    // Deleting the chat keeps the name of the conversation it carried.
    hub.dispatch(AppCommand::Delete { id }).unwrap();
    hub.shutdown();
    assert_eq!(titles().get("copilot:abc-123").map(String::as_str), Some("Upload test, take two"));

    drop(hub);
    rt.shutdown_background();
    std::fs::remove_dir_all(&home).ok();
}
