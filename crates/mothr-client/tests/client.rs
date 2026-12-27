//! The client against the real remote server and an in-memory hub.

use futures::executor::block_on;
use mothr_client::{Change, Client, ClientError, ConnectionState, SessionChange};
use mothr_core::*;
use mothr_remote::{RemoteServer, generate_token};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::broadcast;

struct FakeHub {
    tx: broadcast::Sender<HubEvent>,
    sessions: Mutex<Vec<SessionState>>,
    dispatched: Mutex<Vec<AppCommand>>,
}

impl FakeHub {
    fn new() -> Arc<Self> {
        let (tx, _) = broadcast::channel(256);
        let mut meta = SessionMeta::new(AgentKind::ClaudeCode, SessionKind::Chat, PathBuf::from("/tmp/demo"), PermissionMode::Ask);
        meta.title = "Demo session".into();
        meta.status = SessionStatus::Idle;
        Arc::new(Self { tx, sessions: Mutex::new(vec![SessionState::new(meta)]), dispatched: Mutex::new(vec![]) })
    }
    fn id(&self) -> SessionId {
        self.sessions.lock().unwrap()[0].meta.id
    }
}

impl HubApi for FakeHub {
    fn snapshot(&self) -> HubSnapshot {
        HubSnapshot { sessions: self.sessions.lock().unwrap().clone(), ..Default::default() }
    }
    fn session(&self, id: SessionId) -> Option<SessionState> {
        self.sessions.lock().unwrap().iter().find(|s| s.meta.id == id).cloned()
    }
    fn subscribe(&self) -> broadcast::Receiver<HubEvent> {
        self.tx.subscribe()
    }
    fn dispatch(&self, command: AppCommand) -> anyhow::Result<Option<SessionId>> {
        if let AppCommand::Delete { .. } = command {
            anyhow::bail!("refused");
        }
        let new = matches!(command, AppCommand::NewSession { .. });
        self.dispatched.lock().unwrap().push(command);
        Ok(new.then(uuid::Uuid::new_v4))
    }
    fn search_projects(&self, query: &str, _limit: usize) -> Vec<ProjectHit> {
        vec![ProjectHit {
            project: ProjectRef::from_path(PathBuf::from(format!("/home/u/{query}"))),
            score: 1,
            name_indices: vec![],
            path_indices: vec![],
            display_path: format!("~/{query}"),
        }]
    }
    fn list_dir(&self, _project: &std::path::Path, dir: &str) -> anyhow::Result<DirListing> {
        if dir == "missing" {
            anyhow::bail!("“missing” doesn't exist");
        }
        Ok(DirListing {
            path: dir.into(),
            entries: vec![
                FileEntry { name: "src".into(), path: "src".into(), dir: true, size: 0 },
                FileEntry { name: "README.md".into(), path: "README.md".into(), dir: false, size: 2048 },
            ],
            truncated: false,
            readme: Some("README.md".into()),
        })
    }
    fn read_file(&self, _project: &std::path::Path, file: &str) -> anyhow::Result<FileContent> {
        Ok(FileContent { path: file.into(), size: 12, language: language_for(file).into(), text: Some("# Hi\n\nThere\n".into()), truncated: false })
    }
    fn find_files(&self, _project: &std::path::Path, _query: &str, _limit: usize) -> anyhow::Result<Vec<FileHit>> {
        Ok(vec![FileHit { path: "src/ui/sidebar.rs".into(), indices: vec![7, 9, 10] }])
    }
    fn worktree_status(&self, _id: SessionId) -> anyhow::Result<mothr_core::WorktreeStatus> {
        Ok(mothr_core::WorktreeStatus { exists: true, uncommitted: 1, unmerged: 2 })
    }
    fn chat_changes(&self, _id: SessionId, query: ChangesQuery<'_>) -> anyhow::Result<GitChanges> {
        let file = |path: &str, status, added, removed| GitFile {
            path: path.into(),
            old_path: None,
            status,
            added,
            removed,
            binary: false,
            untracked: false,
            mode: None,
            clipped: false,
            patch: if query.patches || query.only.is_some() { format!("diff --git a/{path} b/{path}\nindex 1..2 100644\n--- a/{path}\n+++ b/{path}\n@@ -1 +1 @@\n-old\n+new\n") } else { String::new() },
        };
        let mut files = vec![file("src/lib.rs", GitFileStatus::Modified, 1, 1), file("gen/out.txt", GitFileStatus::Added, 4, 0)];
        files[1].untracked = true;
        if let Some(only) = query.only {
            files.retain(|f| f.path == only);
        }
        if query.uncommitted {
            files.truncate(1);
        }
        Ok(GitChanges { against: "main".into(), worktree: true, files, omitted: 2 })
    }
}

/// Follows the client through its changes, the way a screen does.
fn wait_until(client: &Client, what: &str, ok: impl Fn(&Client) -> bool) {
    let changes = client.changes();
    let deadline = std::time::Instant::now() + Duration::from_secs(15);
    while !ok(client) {
        assert!(std::time::Instant::now() < deadline, "timed out waiting for {what}");
        while changes.try_recv().is_ok() {}
        if !ok(client) {
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}

fn rejected<T: std::fmt::Debug>(answer: Result<T, ClientError>) -> String {
    match answer {
        Err(ClientError::Rejected { reason }) => reason,
        other => panic!("not refused: {other:?}"),
    }
}

/// No runtime anywhere in the test's own thread: the answers are plain futures.
#[test]
fn pairs_streams_and_sends_commands() {
    // Images are served from the profile's images folder; keep it throwaway.
    let home = std::env::temp_dir().join(format!("mothr-client-test-{}", uuid::Uuid::new_v4()));
    // SAFETY: the only test in this binary, set before any thread reads the environment.
    unsafe { std::env::set_var("MOTHR_HOME", &home) };
    std::fs::create_dir_all(images_dir()).unwrap();
    std::fs::write(images_dir().join("shot.png"), b"\x89PNG fake").unwrap();
    let rt = tokio::runtime::Runtime::new().unwrap();
    let hub = FakeHub::new();
    let token = generate_token();
    let settings = RemoteSettings { enabled: true, bind: "127.0.0.1".into(), port: 0, token: token.clone(), tunnel: TunnelKind::None, ..Default::default() };
    let server = rt.block_on(RemoteServer::start(hub.clone(), settings)).unwrap();
    let link = server.pairing_url().unwrap();

    let client = Client::new(&link).unwrap();
    assert_eq!(client.connection().state, ConnectionState::Idle);
    client.connect();
    wait_until(&client, "snapshot", |c| c.connection().loaded);
    assert_eq!(client.connection().state, ConnectionState::Connected);
    assert!(client.connection().computer.is_some_and(|name| !name.is_empty()));
    let id = hub.id();
    client.with(|s| {
        assert_eq!(s.groups("")[0].chats, [id]);
        assert_eq!(s.meta(id).unwrap().title, "Demo session");
    });

    // Opening a chat fetches its transcript.
    assert!(client.with(|s| s.loading(id)));
    client.open_chat(id);
    wait_until(&client, "transcript", |c| c.with(|s| s.transcript(id).is_some()));

    // Live events flow through the shared reducer, and say what they changed.
    let changes = client.changes();
    for d in ["Hi ", "there"] {
        let _ = hub.tx.send(HubEvent::Session { id, event: SessionEvent::AppendText { entry_id: "a".into(), thinking: false, delta: d.into() } });
    }
    wait_until(&client, "streamed text", |c| c.with(|s| matches!(s.transcript(id).unwrap().entries.last(), Some(Entry::Assistant { text, .. }) if text == "Hi there")));
    assert_eq!(block_on(changes.recv()), Ok(Change::Session(id, SessionChange::Entry("a".into()))));

    // A picture the agent produced is fetched by name.
    let path = images_dir().join("shot.png");
    let _ = hub.tx.send(HubEvent::Session { id, event: SessionEvent::Upsert { entry: Entry::Image { id: "img".into(), path, mime: Some("image/png".into()) } } });
    wait_until(&client, "image entry", |c| {
        c.with(|s| matches!(s.transcript(id).unwrap().entries.last(), Some(Entry::Image { path, .. }) if mothr_client::stored_image(path).as_deref() == Some("shot.png")))
    });
    assert_eq!(block_on(client.image("shot.png")).unwrap(), b"\x89PNG fake");
    assert_eq!(rejected(block_on(client.image("gone.png"))), "That image is no longer on the computer");
    let (bytes, mime, name) = block_on(client.bytes("/api/images/shot.png", vec![])).unwrap();
    assert_eq!((bytes.len(), mime.as_deref(), name), (9, Some("image/png"), None));

    // Commands reach the hub as they are, and a new chat's id comes back.
    let say = |text: &str| AppCommand::Session { id, command: SessionCommand::Prompt { text: text.into(), attachments: vec![], delivery: Delivery::Steer } };
    assert_eq!(block_on(client.command(say("hello"))), Ok(None));
    assert_eq!(hub.dispatched.lock().unwrap().last(), Some(&say("hello")));
    let new = AppCommand::NewSession {
        agent: AgentKind::Copilot,
        kind: SessionKind::Chat,
        project: PathBuf::new(),
        mode: PermissionMode::Plan,
        model: Some("claude-opus-5.5".into()),
        effort: Some("high".into()),
        context: None,
        prompt: Some("hi".into()),
        workspace: None,
        extra_projects: vec![],
        worktree: Some(WorktreeRequest::default()),
        account: None,
    };
    assert!(matches!(block_on(client.command(new.clone())), Ok(Some(_))));
    assert_eq!(hub.dispatched.lock().unwrap().last(), Some(&new));
    assert_eq!(rejected(block_on(client.command(AppCommand::Delete { id }))), "refused");
    // Not waiting for the answer doesn't call a command off.
    drop(client.command(AppCommand::RefreshUsage));
    wait_until(&client, "the dropped command", |_| hub.dispatched.lock().unwrap().last() == Some(&AppCommand::RefreshUsage));

    // Keys arrive in the order they were typed, however many are on their way.
    let typed: Vec<AppCommand> = (0..200).map(|i| AppCommand::TerminalInput { id, data: i.to_string() }).collect();
    let answers: Vec<_> = typed.iter().map(|c| client.command(c.clone())).collect();
    for answer in answers {
        assert_eq!(block_on(answer), Ok(None));
    }
    let keys: Vec<AppCommand> = hub.dispatched.lock().unwrap().iter().filter(|c| matches!(c, AppCommand::TerminalInput { .. })).cloned().collect();
    assert_eq!(keys, typed);

    assert_eq!(block_on(client.search_projects("web")).unwrap()[0].display_path, "~/web");
    assert_eq!(block_on(client.find_projects("web & co", 500)).unwrap()[0].project.name, "web & co");

    // Drafts: shown at once, saved through the hub; deleting can be undone.
    let shown = |c: &Client| c.with(|s| s.drafts.iter().map(|d| d.text.clone()).collect::<Vec<_>>());
    let mut draft = Draft::new(DraftId::new_v4());
    draft.text = "Fix the upload test".into();
    let saved = client.save_draft(draft.clone());
    assert_eq!(shown(&client), ["Fix the upload test"]);
    block_on(saved).unwrap();
    block_on(client.delete_draft(draft.id)).unwrap();
    assert!(shown(&client).is_empty());
    block_on(client.undo_delete_draft(draft.id)).unwrap();
    assert_eq!(shown(&client), ["Fix the upload test"]);
    assert!(matches!(block_on(client.undo_delete_draft(draft.id)), Err(ClientError::Invalid { .. })));
    draft.text.clear();
    block_on(client.save_draft(draft.clone())).unwrap();
    assert!(shown(&client).is_empty(), "an empty draft is none");
    {
        let d = hub.dispatched.lock().unwrap();
        let drafts: Vec<bool> = d.iter().filter_map(|c| match c { AppCommand::SaveDraft { .. } => Some(true), AppCommand::DeleteDraft { .. } => Some(false), _ => None }).collect();
        assert_eq!(drafts, [true, false, true, false]);
    }
    // A draft written on the desktop arrives live.
    let mut desk = Draft::new(DraftId::new_v4());
    desk.text = "From the desktop".into();
    let _ = hub.tx.send(HubEvent::Draft { draft: desk.clone() });
    wait_until(&client, "desktop draft", |c| shown(c) == ["From the desktop"]);
    let _ = hub.tx.send(HubEvent::DraftRemoved { id: desk.id });
    wait_until(&client, "desktop draft removed", |c| shown(c).is_empty());
    let _ = hub.tx.send(HubEvent::Toast { level: NoticeLevel::Info, text: "Done".into() });
    wait_until(&client, "a notice", |c| c.with(|s| !s.toasts.is_empty()));
    assert_eq!((client.take_toasts().len(), client.take_toasts().len()), (1, 0));

    // What changed in the checkout, read from git on the desktop: the list, one patch, and what a
    // commit would take.
    let changes = block_on(client.chat_changes(id)).unwrap();
    assert_eq!((changes.against.as_str(), changes.worktree, changes.omitted, changes.files.len()), ("main", true, 2, 2));
    assert!(changes.files.iter().all(|f| f.patch.is_empty()));
    let with_patches = block_on(client.changes_of(id, true, true)).unwrap();
    assert!(with_patches.files.len() == 1 && !with_patches.files[0].patch.is_empty());
    assert!(block_on(client.chat_change_patch(id, "src/lib.rs")).unwrap().patch.ends_with("@@ -1 +1 @@\n-old\n+new\n"));
    assert_eq!(rejected(block_on(client.chat_change_patch(id, "nope.rs"))), "That file has no changes any more");
    assert_eq!(block_on(client.chat_uncommitted(id)).unwrap().files.len(), 1);
    assert_eq!(block_on(client.worktree_status(id)).unwrap().describe().as_deref(), Some("1 uncommitted file and 2 commits not merged or pushed"));

    // Project files.
    let web = Path::new("/home/u/web");
    let dir = block_on(client.list_dir(web, "")).unwrap();
    assert_eq!((dir.entries.len(), dir.readme.as_deref()), (2, Some("README.md")));
    assert!(block_on(client.read_file(web, "README.md")).unwrap().is_markdown());
    assert_eq!(block_on(client.find_files(web, "sb")).unwrap()[0].path, "src/ui/sidebar.rs");
    assert_eq!(block_on(client.find_files(web, " ")), Ok(vec![]));
    assert_eq!(rejected(block_on(client.list_dir(web, "missing"))), "“missing” doesn't exist");

    // A wrong token is reported as unauthorized, not retried forever.
    let bad = Client::new(&link.replace(&token, "wrong-token-wrong-token")).unwrap();
    bad.connect();
    wait_until(&bad, "unauthorized", |c| c.connection().state == ConnectionState::Unauthorized);
    assert_eq!(block_on(bad.command(AppCommand::RefreshUsage)), Err(ClientError::Unauthorized));

    // A long chat arrives a page at a time, newest first, only once it's opened. One entry past
    // WebSocket libraries' usual 16 MiB frame limit still gets through.
    {
        let mut sessions = hub.sessions.lock().unwrap();
        let entry = |i: usize, len: usize| Entry::Assistant { id: format!("e{i}"), text: "x".repeat(len), streaming: false };
        sessions[0].entries = (0..200).map(|i| entry(i, 10_000)).collect();
        sessions[0].entries.push(entry(200, 26 << 20));
        sessions[0].entries.push(entry(201, 3));
    }
    let long = Client::new(&link).unwrap();
    // Opened before there is a connection: fetched once there is.
    long.open_chat(id);
    long.connect();
    let ids = |c: &Client| c.with(|s| s.transcript(id).map_or(vec![], |t| t.entries.iter().map(|e| e.id().to_string()).collect()));
    let range = |from: usize, to: usize| (from..to).map(|i| format!("e{i}")).collect::<Vec<_>>();
    // The huge entry doesn't share its page.
    wait_until(&long, "newest page", |c| ids(c) == range(201, 202));
    let mut pages = 1;
    while long.with(|s| s.has_earlier(id)) {
        let held = ids(&long).len();
        long.load_earlier(id);
        assert!(long.with(|s| s.loading_earlier(id)));
        wait_until(&long, "earlier page", |c| ids(c).len() > held);
        assert_eq!(ids(&long), range(202 - ids(&long).len(), 202));
        pages += 1;
    }
    assert_eq!(ids(&long), range(0, 202));
    assert!(pages > 5, "{pages} pages");
    assert_eq!(long.connection().state, ConnectionState::Connected);

    // After a reconnect the pages already read stay, and the chat catches up.
    long.disconnect();
    assert_eq!(long.connection().state, ConnectionState::Idle);
    hub.sessions.lock().unwrap()[0].entries.push(Entry::Assistant { id: "e202".into(), text: "later".into(), streaming: false });
    assert_eq!(ids(&long).len(), 202);
    long.connect();
    wait_until(&long, "caught up", |c| ids(c) == range(0, 203));
    // A copy keeps the connection; the last one ends it, and with it who listens.
    let (copy, changes) = (long.clone(), long.changes());
    drop(long);
    copy.reconnect_now();
    assert_eq!(copy.connection().state, ConnectionState::Connected);
    drop(copy);
    while block_on(changes.recv()).is_ok() {}

    // The hub going away is noticed, and coming back too.
    let port = client.server().rsplit(':').next().unwrap().parse().unwrap();
    rt.block_on(server.stop());
    wait_until(&client, "lost", |c| c.connection().state == ConnectionState::Reconnecting);
    assert!(client.connection().message.is_some_and(|m| !m.is_empty()));
    let settings = RemoteSettings { enabled: true, bind: "127.0.0.1".into(), port, token, tunnel: TunnelKind::None, ..Default::default() };
    let server = rt.block_on(RemoteServer::start(hub.clone(), settings)).unwrap();
    wait_until(&client, "back", |c| c.connection().state == ConnectionState::Connected);

    drop(client);
    rt.block_on(server.stop());
    let _ = std::fs::remove_dir_all(home);
}
