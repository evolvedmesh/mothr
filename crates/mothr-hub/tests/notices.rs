//! What the hub has to say before anyone is connected (its settings file couldn't be read in
//! full, say) goes to the first client that connects, once. Runs against a throwaway `MOTHR_HOME`.

use mothr_core::*;
use mothr_hub::Hub;

#[test]
fn the_first_client_hears_what_happened_before_it_came() {
    let home = std::env::temp_dir().join(format!("mothr-notices-test-{}", std::process::id()));
    std::fs::create_dir_all(&home).unwrap();
    // SAFETY: this test binary runs this one test, so nothing else reads the environment.
    unsafe { std::env::set_var("MOTHR_HOME", &home) };
    let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(1).enable_all().build().unwrap();
    let settings = Settings { project_roots: vec![home.clone()], usage_poll_secs: 3600, ..Default::default() };
    let hub = Hub::start(rt.handle().clone(), settings);
    hub.notify_on_connect(NoticeLevel::Warning, "settings were reset".into());

    let (_, mut first) = hub.snapshot_and_subscribe();
    let toasts = |rx: &mut tokio::sync::broadcast::Receiver<HubEvent>| std::iter::from_fn(|| rx.try_recv().ok()).filter_map(|e| if let HubEvent::Toast { text, .. } = e { Some(text) } else { None }).collect::<Vec<_>>();
    assert_eq!(toasts(&mut first), ["settings were reset"]);

    let (_, mut second) = hub.snapshot_and_subscribe();
    assert!(toasts(&mut second).is_empty(), "told once, not at every connection");
}
