//! Drafts (unsent new chats) are kept by the hub: saved to disk as they change, shared with
//! every view, and still there after a restart. Runs against a throwaway `MOTHR_HOME`.

use mothr_core::*;
use mothr_hub::Hub;

#[test]
fn drafts_are_saved_shared_and_survive_a_restart() {
    let home = std::env::temp_dir().join(format!("mothr-drafts-test-{}-{}", std::process::id(), chrono::Utc::now().timestamp_nanos_opt().unwrap_or(0)));
    std::fs::create_dir_all(&home).unwrap();
    // SAFETY: this test binary runs this one test, so nothing else reads the environment.
    unsafe { std::env::set_var("MOTHR_HOME", &home) };
    let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(1).enable_all().build().unwrap();
    let settings = Settings { project_roots: vec![home.clone()], usage_poll_secs: 3600, ..Default::default() };

    let hub = Hub::start(rt.handle().clone(), settings.clone());
    let mut rx = hub.subscribe();
    let mut draft = Draft::new(DraftId::new_v4());
    draft.text = "# Plan\n\n- fix the upload test".into();
    draft.agent = Some(AgentKind::ClaudeCode);
    hub.dispatch(AppCommand::SaveDraft { draft: draft.clone() }).unwrap();
    assert!(matches!(rx.try_recv(), Ok(HubEvent::Draft { draft: d }) if d == draft));
    // The same draft again changes nothing and isn't sent again.
    hub.dispatch(AppCommand::SaveDraft { draft: draft.clone() }).unwrap();
    assert!(rx.try_recv().is_err());
    assert_eq!(hub.snapshot().drafts, vec![draft.clone()]);
    assert!(drafts_dir().join(format!("{}.json", draft.id)).exists());

    // Too long to keep: refused, and the saved one stays.
    let mut huge = draft.clone();
    huge.text = "x".repeat(2 << 20);
    assert!(hub.dispatch(AppCommand::SaveDraft { draft: huge }).is_err());

    // A second hub (the app started again) has it.
    hub.shutdown();
    drop(hub);
    let hub = Hub::start(rt.handle().clone(), settings.clone());
    assert_eq!(hub.snapshot().drafts, vec![draft.clone()]);

    // Saving it emptied deletes it, as does deleting it; saving it again brings it back.
    let mut rx = hub.subscribe();
    let mut emptied = draft.clone();
    emptied.text = " ".into();
    hub.dispatch(AppCommand::SaveDraft { draft: emptied }).unwrap();
    assert!(matches!(rx.try_recv(), Ok(HubEvent::DraftRemoved { id }) if id == draft.id));
    assert!(hub.snapshot().drafts.is_empty());
    hub.dispatch(AppCommand::SaveDraft { draft: draft.clone() }).unwrap();
    hub.dispatch(AppCommand::DeleteDraft { id: draft.id }).unwrap();
    assert!(!drafts_dir().join(format!("{}.json", draft.id)).exists());
    hub.shutdown();
    drop(hub);
    let hub = Hub::start(rt.handle().clone(), settings);
    assert!(hub.snapshot().drafts.is_empty());
    hub.shutdown();
    let _ = std::fs::remove_dir_all(&home);
}
