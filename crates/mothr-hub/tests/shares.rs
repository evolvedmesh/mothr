//! A chat's files and their public links: the list, the frozen copy, its password and end, and
//! that everything is gone once a link is stopped. Runs against a throwaway `MOTHR_HOME`.

use mothr_core::*;
use mothr_hub::Hub;
use std::time::{Duration, Instant};

fn until<T>(what: &str, mut look: impl FnMut() -> Option<T>) -> T {
    let start = Instant::now();
    loop {
        if let Some(t) = look() {
            return t;
        }
        assert!(start.elapsed() < Duration::from_secs(20), "timed out: {what}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn files_are_listed_shared_updated_and_withdrawn() {
    let home = std::env::temp_dir().join(format!("mothr-shares-test-{}-{}", std::process::id(), chrono::Utc::now().timestamp_nanos_opt().unwrap_or(0)));
    let repo = home.join("repo");
    std::fs::create_dir_all(&repo).unwrap();
    // SAFETY: this test binary runs this one test, so nothing else reads the environment.
    unsafe { std::env::set_var("MOTHR_HOME", &home) };
    let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(1).enable_all().build().unwrap();
    let settings = Settings { project_roots: vec![home.clone()], usage_poll_secs: 0, ..Default::default() };

    // A chat with a report, whose subagent made notes.
    let (report, notes) = (repo.join("report.md"), repo.join("notes.md"));
    std::fs::write(&report, "# Report\n\nFirst.\n").unwrap();
    std::fs::write(&notes, "# Notes\n").unwrap();
    let shown = |path: &std::path::Path, title: &str| Entry::Artifact { id: artifact_id(path), title: title.into(), kind: ArtifactKind::Document, path: path.to_path_buf(), versions: vec![], at: chrono::Utc::now(), url: None };
    let mut lead = SessionState::new(SessionMeta::new(AgentKind::ClaudeCode, SessionKind::Chat, repo.clone(), PermissionMode::Ask));
    lead.entries.push(shown(&report, "Report"));
    let mut helper = SessionState::new(SessionMeta::new(AgentKind::ClaudeCode, SessionKind::Chat, repo.clone(), PermissionMode::Ask));
    helper.meta.parent = Some(lead.meta.id);
    helper.entries.push(shown(&notes, "Notes"));
    std::fs::create_dir_all(sessions_dir()).unwrap();
    for s in [&lead, &helper] {
        std::fs::write(sessions_dir().join(format!("{}.json", s.meta.id)), serde_json::to_vec(s).unwrap()).unwrap();
    }
    let hub = Hub::start(rt.handle().clone(), settings.clone());
    let id = lead.meta.id;
    let files = hub.chat_files(id).unwrap();
    let mut names: Vec<(String, SessionId)> = files.iter().map(|f| (f.title.clone(), f.session)).collect();
    names.sort_by(|a, b| a.0.cmp(&b.0));
    assert_eq!(names, [("Notes".to_string(), helper.meta.id), ("Report".to_string(), id)]);
    assert!(hub.chat_files(SessionId::new_v4()).is_err());

    // Share it with a password.
    let entry = artifact_id(&report);
    let share = |password: Option<&str>| hub.dispatch(AppCommand::ShareFile { id, entry: entry.clone(), expiry: Some(ShareExpiry::Day), password: password.map(str::to_string), downloads: true });
    assert!(share(Some("short")).is_err());
    assert!(hub.dispatch(AppCommand::ShareFile { id, entry: "art-nope".into(), expiry: None, password: None, downloads: true }).is_err());
    assert!(!hub.share_demand().borrow().active);
    share(Some("open sesame")).unwrap();
    let s = until("the share", || hub.shares().list.first().cloned());
    until("the demand", || hub.share_demand().borrow().active.then_some(()));
    assert!(s.password && s.expires_at.is_some() && s.token.len() == 32);
    let page = hub.page(&s.token).unwrap();
    let copy = page.view.clone().unwrap().path;
    assert!(copy.starts_with(shares_dir()) && std::fs::read_to_string(&copy).unwrap().contains("First."));
    assert_eq!(page.downloads.iter().map(|d| d.name.as_str()).collect::<Vec<_>>(), ["Report.pdf", "Report.docx", "Report.md"]);
    assert!(page.unlock.is_some() && hub.check_password(&s.id, "open sesame") && !hub.check_password(&s.id, "open sesame!"));
    assert!(hub.page("nope").is_none() && hub.page(&s.token[..31]).is_none());
    let index = until("the index", || std::fs::read_to_string(data_dir().join("shares.json")).ok());
    assert!(!index.contains("sesame"));
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        assert_eq!(std::fs::metadata(data_dir().join("shares.json")).unwrap().permissions().mode() & 0o777, 0o600);
        assert_eq!(std::fs::metadata(&copy).unwrap().permissions().mode() & 0o777, 0o600);
        assert_eq!(std::fs::metadata(shares_dir().join(&s.id)).unwrap().permissions().mode() & 0o777, 0o700);
    }

    // The file goes on changing; the link doesn't, until it is updated under the same address.
    std::thread::sleep(Duration::from_millis(20));
    std::fs::write(&report, "# Report\n\nSecond.\n").unwrap();
    assert!(std::fs::read_to_string(&copy).unwrap().contains("First."));
    assert!(s.is_behind(hub.chat_files(id).unwrap().iter().find(|f| f.entry == entry).unwrap()));
    share(None).unwrap();
    let again = until("the update", || hub.shares().list.first().filter(|n| n.updated_at > s.updated_at).cloned());
    assert_eq!((&again.token, again.password, again.expires_at), (&s.token, true, s.expires_at));
    assert!(std::fs::read_to_string(hub.page(&s.token).unwrap().view.unwrap().path).unwrap().contains("Second."));
    until("the old copy goes", || (!copy.exists()).then_some(()));

    // Another password locks out who had the old one; none opens it. Without downloads there are none.
    let change = |expiry, password: Option<&str>, downloads| hub.dispatch(AppCommand::ChangeShare { share: s.id.clone(), expiry, password: password.map(str::to_string), downloads });
    let unlock = hub.page(&s.token).unwrap().unlock;
    assert!(change(None, Some("short"), None).is_err());
    change(None, Some("something else"), None).unwrap();
    until("the new password", || (hub.page(&s.token).unwrap().unlock != unlock).then_some(()));
    assert!(!hub.check_password(&s.id, "open sesame"));
    change(Some(ShareExpiry::Never), Some(""), Some(false)).unwrap();
    let page = hub.page(&s.token).unwrap();
    assert!(page.unlock.is_none() && page.downloads.is_empty());
    assert_eq!(hub.shares().list[0].expires_at, None);

    // Opens are counted, and everything is still there after a restart.
    hub.opened(&s.id);
    hub.shutdown();
    drop(hub);
    let hub = Hub::start(rt.handle().clone(), settings.clone());
    assert_eq!((hub.shares().list.len(), hub.shares().list[0].opens), (1, 1));
    assert!(hub.page(&s.token).is_some() && hub.share_demand().borrow().active);

    // Stopping it leaves nothing.
    hub.dispatch(AppCommand::StopShare { share: s.id.clone() }).unwrap();
    assert!(hub.page(&s.token).is_none() && !shares_dir().join(&s.id).exists() && !hub.share_demand().borrow().active);

    // A deleted chat takes its links along, and its subagents'.
    for (session, file) in [(id, &report), (helper.meta.id, &notes)] {
        hub.dispatch(AppCommand::ShareFile { id: session, entry: artifact_id(file), expiry: None, password: None, downloads: true }).unwrap();
    }
    until("both shares", || (hub.shares().list.len() == 2).then_some(()));
    hub.dispatch(AppCommand::Delete { id }).unwrap();
    assert!(hub.shares().list.is_empty());
    assert_eq!(std::fs::read_dir(shares_dir()).unwrap().count(), 0);

    hub.shutdown();
    drop(hub);
    let _ = std::fs::remove_dir_all(&home);
}
