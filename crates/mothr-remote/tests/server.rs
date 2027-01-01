//! End-to-end tests of the remote server against an in-memory hub.

use futures::{SinkExt, StreamExt};
use reqwest::StatusCode;
use reqwest::header::{AUTHORIZATION, COOKIE, LOCATION, SET_COOKIE};
use serde_json::{Value, json};
use mothr_core::*;
use mothr_remote::{RemoteServer, generate_token};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::broadcast;
use tokio_tungstenite::tungstenite::Message;

struct FakeHub {
    tx: broadcast::Sender<HubEvent>,
    sessions: Mutex<Vec<SessionState>>,
    dispatched: Mutex<Vec<AppCommand>>,
}

impl FakeHub {
    fn new() -> Arc<Self> {
        let (tx, _) = broadcast::channel(256);
        let mut meta = SessionMeta::new(
            AgentKind::ClaudeCode,
            SessionKind::Chat,
            PathBuf::from("/tmp/demo"),
            PermissionMode::Ask,
        );
        meta.title = "Demo session".into();
        let mut state = SessionState::new(meta);
        state.apply(&SessionEvent::Upsert {
            entry: Entry::User {
                id: "u1".into(),
                text: "hello".into(),
                attachments: vec![],
                at: chrono::Utc::now(), agent_ref: None, prev_ref: None
            },
        });
        Arc::new(Self {
            tx,
            sessions: Mutex::new(vec![state]),
            dispatched: Mutex::new(vec![]),
        })
    }
    fn first_id(&self) -> SessionId {
        self.sessions.lock().unwrap()[0].meta.id
    }
}

impl HubApi for FakeHub {
    fn snapshot(&self) -> HubSnapshot {
        HubSnapshot {
            sessions: self.sessions.lock().unwrap().clone(),
            agents: vec![AgentInstall {
                kind: AgentKind::ClaudeCode,
                binary: Some("/usr/bin/claude".into()),
                version: Some("2.0".into()),
                transport: Some(Transport::ClaudeStreamJson {
                    program: "/usr/bin/claude".into(),
                }),
                note: None,
            }],
            ..Default::default()
        }
    }
    fn session(&self, id: SessionId) -> Option<SessionState> {
        self.sessions
            .lock()
            .unwrap()
            .iter()
            .find(|s| s.meta.id == id)
            .cloned()
    }
    fn subscribe(&self) -> broadcast::Receiver<HubEvent> {
        self.tx.subscribe()
    }
    fn dispatch(&self, command: AppCommand) -> anyhow::Result<Option<SessionId>> {
        let is_new = matches!(command, AppCommand::NewSession { .. });
        if let AppCommand::Delete { .. } = command {
            anyhow::bail!("delete refused by fake hub");
        }
        self.dispatched.lock().unwrap().push(command);
        Ok(is_new.then(uuid::Uuid::new_v4))
    }
    fn search_projects(&self, query: &str, limit: usize) -> Vec<ProjectHit> {
        (0..limit.min(2))
            .map(|i| ProjectHit {
                project: ProjectRef::from_path(PathBuf::from(format!("/home/u/{query}{i}"))),
                score: 100 - i as u32,
                name_indices: vec![0],
                path_indices: vec![],
                display_path: format!("~/{query}{i}"),
            })
            .collect()
    }
    fn list_dir(&self, project: &std::path::Path, dir: &str) -> anyhow::Result<DirListing> {
        if project != std::path::Path::new("/home/u/shep") || !dir.is_empty() {
            anyhow::bail!("no such folder");
        }
        Ok(DirListing {
            path: String::new(),
            entries: vec![FileEntry { name: "README.md".into(), path: "README.md".into(), dir: false, size: 8 }],
            truncated: false,
            readme: Some("README.md".into()),
        })
    }
    fn read_file(&self, _project: &std::path::Path, file: &str) -> anyhow::Result<FileContent> {
        Ok(FileContent { path: file.into(), size: 8, language: language_for(file).into(), text: Some("# Shep\n".into()), truncated: false })
    }
}

async fn start(hub: Arc<FakeHub>, port: u16) -> (RemoteServer, String, String) {
    let token = generate_token();
    let settings = RemoteSettings {
        enabled: true,
        bind: "127.0.0.1".into(),
        port,
        token: token.clone(),
        tunnel: TunnelKind::None,
        ..Default::default()
    };
    let server = RemoteServer::start(hub, settings)
        .await
        .expect("server starts");
    let base = server.status().local_url.expect("local url");
    (server, base, token)
}

fn client() -> reqwest::Client {
    reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .unwrap()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn http_auth_and_api() {
    let hub = FakeHub::new();
    let (server, base, token) = start(hub.clone(), 0).await;
    assert!(base.starts_with("http://127.0.0.1:"), "{base}");
    let status = server.status();
    assert!(status.running);
    assert_eq!(status.tunnel, TunnelKind::None);
    assert_eq!(
        server.pairing_url().unwrap(),
        format!("{base}?token={token}")
    );
    let http = client();

    // Unauthorized API access, with the brute-force delay.
    let t0 = std::time::Instant::now();
    let res = http
        .get(format!("{base}api/snapshot"))
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::UNAUTHORIZED);
    assert!(t0.elapsed() >= Duration::from_millis(450));
    let res = http
        .get(format!("{base}api/snapshot"))
        .header(AUTHORIZATION, "Bearer wrong")
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::UNAUTHORIZED);

    // Bearer and query token.
    let res = http
        .get(format!("{base}api/snapshot"))
        .bearer_auth(&token)
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    let snap: HubSnapshot = res.json().await.unwrap();
    assert_eq!(snap.sessions.len(), 1);
    assert_eq!(snap.sessions[0].meta.title, "Demo session");
    let res = http
        .get(format!("{base}api/snapshot?token={token}"))
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::OK);

    // Cookie pairing flow.
    let res = http.get(&base).send().await.unwrap();
    assert_eq!(res.status(), StatusCode::UNAUTHORIZED);
    assert!(res.text().await.unwrap().contains("Pair with Mothr"));
    let res = http.get(format!("{base}?token=nope")).send().await.unwrap();
    assert_eq!(res.status(), StatusCode::UNAUTHORIZED);
    let res = http
        .get(format!("{base}?token={token}"))
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::SEE_OTHER);
    assert_eq!(res.headers()[LOCATION], "/");
    let cookie = res.headers()[SET_COOKIE].to_str().unwrap().to_string();
    assert!(
        cookie.starts_with(&format!("mothr_token={token};")),
        "{cookie}"
    );
    assert!(
        cookie.contains("HttpOnly") && cookie.contains("SameSite=Strict"),
        "{cookie}"
    );
    let cookie_header = format!("other=1; mothr_token={token}");
    let res = http
        .get(&base)
        .header(COOKIE, &cookie_header)
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    let csp = res.headers()["content-security-policy"].to_str().unwrap();
    assert!(csp.contains("script-src 'self' 'wasm-unsafe-eval';"), "{csp}");
    // With or without the web app built in, it is a page of Mothr's.
    assert!(res.text().await.unwrap().contains("<title>Mothr</title>"));
    assert_eq!(http.get(format!("{base}web/other-build/mothr.js")).send().await.unwrap().status(), StatusCode::NOT_FOUND);
    let res = http
        .get(format!("{base}api/snapshot"))
        .header(COOKIE, &cookie_header)
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::OK);

    // Manifest: public, token start_url only when authenticated.
    let m: Value = http
        .get(format!("{base}manifest.webmanifest"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(m["start_url"], "/");
    assert_eq!(m["display"], "standalone");
    let m: Value = http
        .get(format!("{base}manifest.webmanifest"))
        .header(COOKIE, &cookie_header)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(m["start_url"], format!("/?token={token}"));

    // Sessions and project search.
    let id = hub.first_id();
    let res = http
        .get(format!("{base}api/sessions/{id}"))
        .bearer_auth(&token)
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    let s: SessionState = res.json().await.unwrap();
    assert_eq!(s.entries.len(), 1);
    let res = http
        .get(format!("{base}api/sessions/{}", uuid::Uuid::new_v4()))
        .bearer_auth(&token)
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::NOT_FOUND);
    let hits: Vec<ProjectHit> = http
        .get(format!("{base}api/projects?q=shep&limit=5"))
        .bearer_auth(&token)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(hits.len(), 2);
    assert_eq!(hits[0].project.name, "shep0");

    // Project files.
    let listing: DirListing = http
        .get(format!("{base}api/projects/files"))
        .query(&[("project", "/home/u/shep"), ("path", "")])
        .bearer_auth(&token)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(listing.readme.as_deref(), Some("README.md"));
    let file: FileContent = http
        .get(format!("{base}api/projects/file"))
        .query(&[("project", "/home/u/shep"), ("path", "README.md")])
        .bearer_auth(&token)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(file.is_markdown());
    let res = http
        .get(format!("{base}api/projects/files"))
        .query(&[("project", "/elsewhere"), ("path", "")])
        .bearer_auth(&token)
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::BAD_REQUEST);
    let res = http
        .get(format!("{base}api/projects/files"))
        .query(&[("project", "/home/u/shep")])
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::UNAUTHORIZED);

    // Commands.
    let cmd = AppCommand::NewSession {
        agent: AgentKind::Codex,
        kind: SessionKind::Chat,
        project: "/home/u/x".into(),
        mode: PermissionMode::AcceptEdits,
        model: None,
        effort: None,
        context: None,
        prompt: Some("hi".into()),
        workspace: None,
        extra_projects: vec![],
        worktree: None,
        account: None,
    };
    let res = http
        .post(format!("{base}api/command"))
        .bearer_auth(&token)
        .json(&cmd)
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    let reply: Value = res.json().await.unwrap();
    assert_eq!(reply["ok"], true);
    assert!(reply["session_id"].is_string());
    assert_eq!(hub.dispatched.lock().unwrap().last(), Some(&cmd));
    let res = http
        .post(format!("{base}api/command"))
        .bearer_auth(&token)
        .json(&AppCommand::Delete { id })
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::UNPROCESSABLE_ENTITY);
    let reply: Value = res.json().await.unwrap();
    assert_eq!(reply["ok"], false);
    assert!(reply["error"].as_str().unwrap().contains("refused"));
    let res = http
        .post(format!("{base}api/command"))
        .bearer_auth(&token)
        .body("{\"type\":\"bogus\"}")
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::BAD_REQUEST);
    let res = http
        .post(format!("{base}api/command"))
        .json(&cmd)
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::UNAUTHORIZED);

    server.stop().await;
    assert!(
        http.get(format!("{base}api/snapshot"))
            .bearer_auth(&token)
            .send()
            .await
            .is_err()
    );
}

async fn next_json<S>(ws: &mut S) -> Value
where
    S: futures::Stream<Item = Result<Message, tokio_tungstenite::tungstenite::Error>> + Unpin,
{
    loop {
        let msg = tokio::time::timeout(Duration::from_secs(5), ws.next())
            .await
            .expect("message in time")
            .unwrap()
            .unwrap();
        if let Message::Text(t) = msg {
            return serde_json::from_str(t.as_str()).unwrap();
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn websocket_snapshot_events_and_commands() {
    let hub = FakeHub::new();
    let (server, base, token) = start(hub.clone(), 0).await;
    let ws_base = base.replacen("http://", "ws://", 1);
    let mut status = server.subscribe_status();

    // No token: the upgrade is refused.
    assert!(
        tokio_tungstenite::connect_async(format!("{ws_base}api/ws"))
            .await
            .is_err()
    );

    let (mut ws, _) = tokio_tungstenite::connect_async(format!("{ws_base}api/ws?token={token}"))
        .await
        .unwrap();
    let first = next_json(&mut ws).await;
    assert_eq!(first["type"], "snapshot");
    assert_eq!(
        first["data"]["sessions"][0]["meta"]["title"],
        "Demo session"
    );
    tokio::time::timeout(
        Duration::from_secs(5),
        status.wait_for(|s| s.connected_clients == 1),
    )
    .await
    .unwrap()
    .unwrap();

    // Hub broadcasts are forwarded verbatim.
    let id = hub.first_id();
    let event = HubEvent::Session {
        id,
        event: SessionEvent::AppendText {
            entry_id: "a1".into(),
            thinking: false,
            delta: "Hel".into(),
        },
    };
    hub.tx.send(event.clone()).unwrap();
    let msg = next_json(&mut ws).await;
    assert_eq!(msg["type"], "event");
    let got: HubEvent = serde_json::from_value(msg["data"].clone()).unwrap();
    assert_eq!(got, event);

    // Commands from the client are dispatched and acked with the client's id.
    let cmd = AppCommand::Session {
        id,
        command: SessionCommand::Prompt {
            text: "go".into(),
            attachments: vec![], delivery: Default::default()
        },
    };
    ws.send(Message::Text(
        json!({ "id": 7, "command": cmd }).to_string().into(),
    ))
    .await
    .unwrap();
    let ack = next_json(&mut ws).await;
    assert_eq!(ack, json!({ "type": "ack", "id": 7, "ok": true }));
    assert_eq!(hub.dispatched.lock().unwrap().last(), Some(&cmd));

    ws.send(Message::Text(
        json!({ "id": 8, "command": { "type": "nope" } })
            .to_string()
            .into(),
    ))
    .await
    .unwrap();
    let ack = next_json(&mut ws).await;
    assert_eq!(ack["id"], 8);
    assert_eq!(ack["ok"], false);

    ws.send(Message::Text(
        json!({ "id": 9, "op": "snapshot" }).to_string().into(),
    ))
    .await
    .unwrap();
    assert_eq!(next_json(&mut ws).await["type"], "snapshot");
    assert_eq!(
        next_json(&mut ws).await,
        json!({ "type": "ack", "id": 9, "ok": true })
    );

    // Lagging clients get a fresh snapshot instead of a gap.
    for i in 0..300 {
        let _ = hub.tx.send(HubEvent::ProjectsIndexed { count: i });
    }
    let mut saw_snapshot = false;
    for _ in 0..300 {
        if next_json(&mut ws).await["type"] == "snapshot" {
            saw_snapshot = true;
            break;
        }
    }
    assert!(saw_snapshot, "lag should trigger a snapshot");

    ws.close(None).await.unwrap();
    drop(ws);
    tokio::time::timeout(
        Duration::from_secs(5),
        status.wait_for(|s| s.connected_clients == 0),
    )
    .await
    .unwrap()
    .unwrap();

    // A connected client is closed when the server stops.
    let (mut ws, _) = tokio_tungstenite::connect_async(format!("{ws_base}api/ws?token={token}"))
        .await
        .unwrap();
    assert_eq!(next_json(&mut ws).await["type"], "snapshot");
    server.stop().await;
    let end = tokio::time::timeout(Duration::from_secs(5), async {
        while let Some(Ok(m)) = ws.next().await {
            if let Message::Close(_) = m {
                return true;
            }
        }
        true
    })
    .await;
    assert!(end.unwrap());
    assert!(!status.borrow().running);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn transcripts_come_on_demand_a_page_at_a_time() {
    let hub = FakeHub::new();
    let id = hub.first_id();
    let entries: Vec<Entry> = (0..100)
        .map(|i| Entry::Assistant { id: format!("a{i}"), text: format!("{i} {}", "x".repeat(20_000)), streaming: false })
        .collect();
    hub.sessions.lock().unwrap()[0].entries.extend(entries);
    let all = hub.sessions.lock().unwrap()[0].entries.clone();
    let (server, base, token) = start(hub.clone(), 0).await;
    let url = format!("{}api/ws?token={token}", base.replacen("http://", "ws://", 1));

    // A client that doesn't opt in (an older app) still gets everything at once.
    let (mut old, _) = tokio_tungstenite::connect_async(&url).await.unwrap();
    let snapshot = next_json(&mut old).await;
    assert_eq!(snapshot["data"]["sessions"][0]["entries"].as_array().unwrap().len(), all.len());
    assert!(snapshot.get("on_demand").is_none());

    let (mut ws, _) = tokio_tungstenite::connect_async(format!("{url}&transcripts=on_demand")).await.unwrap();
    let snapshot = next_json(&mut ws).await;
    assert_eq!(snapshot["on_demand"], true);
    // The first message and the latest line, cut short.
    assert_eq!(snapshot["data"]["sessions"][0]["entries"].as_array().unwrap().len(), 2);
    assert!(snapshot.to_string().len() < 5_000);

    // What happened before the request is delivered before the page.
    hub.tx.send(HubEvent::ProjectsIndexed { count: 1 }).unwrap();
    let ask = |id_: u32, before: Option<&str>| {
        Message::Text(json!({ "id": id_, "op": "transcript", "session_id": id, "before": before }).to_string().into())
    };
    ws.send(ask(1, None)).await.unwrap();
    assert_eq!(next_json(&mut ws).await["type"], "event");

    // Page by page from the newest to the top.
    let mut got: Vec<Entry> = vec![];
    let mut pages = 0;
    loop {
        let msg = next_json(&mut ws).await;
        assert_eq!(msg["type"], "transcript");
        assert!(msg.to_string().len() < 300 << 10, "a page is too large");
        assert_eq!(msg.get("state").is_some(), pages == 0);
        let earlier: Vec<Entry> = serde_json::from_value(msg["entries"].clone()).unwrap();
        got.splice(0..0, earlier);
        pages += 1;
        assert_eq!(next_json(&mut ws).await["ok"], true);
        let Some(unloaded) = msg.get("unloaded") else { break };
        assert_eq!(unloaded["first_prompt"], "hello");
        ws.send(ask(1 + pages, Some(got[0].id()))).await.unwrap();
    }
    assert!(pages > 5);
    assert_eq!(got, all);

    // History changed under the client: it starts again from the newest page.
    ws.send(ask(90, Some("gone"))).await.unwrap();
    let msg = next_json(&mut ws).await;
    assert!(msg.get("state").is_some());
    assert_eq!(msg["entries"].as_array().unwrap().last().unwrap()["id"], "a99");
    next_json(&mut ws).await;

    // An unanswered request is on the newest page however far up it is.
    let waiting = Entry::Question(QuestionRequest { id: "q".into(), questions: vec![], answers: None });
    hub.sessions.lock().unwrap()[0].entries.insert(5, waiting);
    ws.send(ask(91, None)).await.unwrap();
    let msg = next_json(&mut ws).await;
    assert_eq!(msg["entries"][0]["id"], "q");
    next_json(&mut ws).await;

    ws.send(Message::Text(json!({ "id": 92, "op": "transcript", "session_id": uuid::Uuid::new_v4() }).to_string().into()))
        .await
        .unwrap();
    assert_eq!(next_json(&mut ws).await["ok"], false);

    // A chat created with a history (a past chat picked up) is outlined too.
    let state = hub.session(id).unwrap();
    hub.tx.send(HubEvent::SessionCreated { state: Box::new(state) }).unwrap();
    let created = next_json(&mut ws).await;
    // (the first message, the question and the latest line).
    assert_eq!(created["data"]["state"]["entries"].as_array().unwrap().len(), 3);

    server.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn falls_back_to_next_port() {
    let taken = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = taken.local_addr().unwrap().port();
    if port > 65000 {
        return;
    }
    let (server, base, _) = start(FakeHub::new(), port).await;
    let bound = server.local_addr().port();
    assert!(bound > port && bound <= port + 10, "{bound} vs {port}");
    assert!(base.ends_with(&format!(":{bound}/")));
    server.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_server_start_binds_the_exact_port_or_fails() {
    let taken = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = taken.local_addr().unwrap().port();
    let settings = RemoteSettings { enabled: true, bind: "127.0.0.1".into(), port, token: mothr_remote::generate_token(), ..Default::default() };
    let err = RemoteServer::start_with(FakeHub::new(), settings.clone(), |_| axum::Router::new()).await.err().expect("a busy port is an error");
    assert!(err.to_string().contains(&format!("port {port}")) && err.to_string().contains("in use"), "{err}");
    // Once its owner lets go (within the retry), the exact port is bound.
    let release = std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(600));
        drop(taken);
    });
    let server = RemoteServer::start_with(FakeHub::new(), settings, |_| axum::Router::new()).await.unwrap();
    release.join().unwrap();
    assert_eq!(server.local_addr().port(), port);
    server.stop().await;
}

#[tokio::test]
async fn rejects_missing_token() {
    let settings = RemoteSettings {
        token: String::new(),
        port: 0,
        ..Default::default()
    };
    assert!(RemoteServer::start(FakeHub::new(), settings).await.is_err());
}

#[tokio::test]
async fn serves_only_stored_images() {
    let home = std::env::temp_dir().join(format!("mothr-img-test-{}", std::process::id()));
    // SAFETY: no other test in this binary reads the data directory.
    unsafe { std::env::set_var("MOTHR_HOME", &home) };
    let path = mothr_core::save_image(b"\x89PNG-not-really", "image/png").unwrap();
    let name = path.file_name().unwrap().to_string_lossy().into_owned();
    // A secret next to the images folder must stay unreachable.
    std::fs::write(home.join("data").join("secret.png"), b"secret").unwrap();

    let (server, base, token) = start(FakeHub::new(), 0).await;
    let http = client();
    let get = |p: String| http.get(format!("{base}api/images/{p}")).bearer_auth(&token).send();

    let res = http.get(format!("{base}api/images/{name}")).send().await.unwrap();
    assert_eq!(res.status(), StatusCode::UNAUTHORIZED);

    let res = get(name.clone()).await.unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    assert_eq!(res.headers()["content-type"], "image/png");
    assert_eq!(res.bytes().await.unwrap().as_ref(), b"\x89PNG-not-really");

    for bad in ["..%2Fsecret.png", "%2E%2E%2Fsecret.png", "secret.png", "x.svg", ".hidden.png", "nope.png"] {
        assert_eq!(get(bad.to_string()).await.unwrap().status(), StatusCode::NOT_FOUND, "{bad}");
    }
    drop(server);
    let _ = std::fs::remove_dir_all(&home);
}

#[tokio::test]
async fn serves_artifacts_of_a_chat_and_exports_them() {
    let dir = std::env::temp_dir().join(format!("mothr-artifact-test-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let doc = dir.join("notes.md");
    std::fs::write(&doc, "# Notes\n\nHello.\n").unwrap();

    let hub = FakeHub::new();
    let id = hub.first_id();
    hub.sessions.lock().unwrap()[0].apply(&SessionEvent::Upsert {
        entry: Entry::Artifact { id: "art-1".into(), title: "Notes".into(), kind: ArtifactKind::Document, path: doc, versions: vec![], at: chrono::Utc::now(), url: None },
    });
    let (server, base, token) = start(hub, 0).await;
    let http = client();
    let get = |q: &str| http.get(format!("{base}api/sessions/{id}/artifacts/art-1{q}")).bearer_auth(&token).send();

    let res = http.get(format!("{base}api/sessions/{id}/artifacts/art-1")).send().await.unwrap();
    assert_eq!(res.status(), StatusCode::UNAUTHORIZED);

    let res = get("").await.unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    assert!(res.headers()["content-type"].to_str().unwrap().starts_with("text/markdown"));
    assert!(res.headers()["content-security-policy"].to_str().unwrap().starts_with("sandbox"));
    assert_eq!(res.text().await.unwrap(), "# Notes\n\nHello.\n");

    let res = get("?format=pdf&download=true").await.unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    assert_eq!(res.headers()["content-disposition"], "attachment; filename=\"Notes.pdf\"");
    assert!(res.bytes().await.unwrap().starts_with(b"%PDF"));

    // Formats the kind doesn't offer, other versions, other entries and other chats: nothing.
    assert_eq!(get("?format=pptx").await.unwrap().status(), StatusCode::BAD_REQUEST);
    assert_eq!(get("?version=3").await.unwrap().status(), StatusCode::NOT_FOUND);
    let other = http.get(format!("{base}api/sessions/{id}/artifacts/u1")).bearer_auth(&token).send().await.unwrap();
    assert_eq!(other.status(), StatusCode::NOT_FOUND);
    let none = http.get(format!("{base}api/sessions/{}/artifacts/art-1", SessionId::new_v4())).bearer_auth(&token).send().await.unwrap();
    assert_eq!(none.status(), StatusCode::NOT_FOUND);
    drop(server);
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn serves_a_design_made_as_files_as_one_page() {
    let dir = std::env::temp_dir().join(format!("mothr-design-page-test-{}", std::process::id()));
    std::fs::create_dir_all(dir.join("mothr-design")).unwrap();
    std::fs::write(
        dir.join("mothr-design/system.json"),
        r##"{"name":"Acme","tokens":{"colors":{"primary":"#6366F1"}},"components":[{"name":"Button","node":{"type":"button","text":"Go","style":{"bg":"$primary"}}}]}"##,
    )
    .unwrap();
    let hub = FakeHub::new();
    let id = hub.first_id();
    {
        let mut sessions = hub.sessions.lock().unwrap();
        sessions[0].meta.kind = SessionKind::Design;
        sessions[0].meta.project = dir.clone();
    }
    let (server, base, token) = start(hub, 0).await;
    let http = client();
    let url = format!("{base}api/sessions/{id}/design");

    assert_eq!(http.get(&url).send().await.unwrap().status(), StatusCode::UNAUTHORIZED);
    let res = http.get(&url).bearer_auth(&token).send().await.unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    assert!(res.headers()["content-type"].to_str().unwrap().starts_with("text/html"));
    assert!(res.headers()["content-security-policy"].to_str().unwrap().starts_with("sandbox"));
    let html = res.text().await.unwrap();
    assert!(html.contains("<title>Acme</title>") && html.contains("#6366f1"), "{html}");
    // Not a design, or no such chat: nothing.
    let none = http.get(format!("{base}api/sessions/{}/design", SessionId::new_v4())).bearer_auth(&token).send().await.unwrap();
    assert_eq!(none.status(), StatusCode::NOT_FOUND);
    drop(server);
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_computer_joins_once_its_owner_allows_it() {
    let token = generate_token();
    let settings = RemoteSettings { enabled: true, bind: "127.0.0.1".into(), port: 0, token: token.clone(), ..Default::default() };
    let door = mothr_remote::Door::new("hub-desk".into(), "desk".into());
    door.set_screen(true);
    // Port 0 is "any free port" for start(); start_with_door binds exactly, so pick one first.
    let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    let settings = RemoteSettings { port, ..settings };
    let server = RemoteServer::start_with_door(FakeHub::new(), settings, door.clone(), None, |_| axum::Router::new()).await.unwrap();
    let base = format!("http://127.0.0.1:{}", server.local_addr().port());
    let http = client();

    // Anyone may ask who it is, and nothing more.
    let hello: Hello = http.get(format!("{base}/api/hello")).send().await.unwrap().json().await.unwrap();
    assert_eq!((hello.app.as_str(), hello.id.as_str(), hello.name.as_str(), hello.screen), ("mothr", "hub-desk", "desk", true));
    assert_eq!(http.get(format!("{base}/api/snapshot")).send().await.unwrap().status(), StatusCode::UNAUTHORIZED);

    // Loopback isn't the tailnet: the request waits for an answer.
    let ask = JoinAsk { id: "hub-laptop".into(), name: "laptop".into() };
    let answer: JoinAnswer = http.post(format!("{base}/api/join")).json(&ask).send().await.unwrap().json().await.unwrap();
    let JoinAnswer::Waiting { ticket } = answer else { panic!("should wait, got {answer:?}") };
    let check = |ticket: String| {
        let (http, base) = (http.clone(), base.clone());
        async move { http.get(format!("{base}/api/join/{ticket}")).send().await.unwrap().json::<JoinAnswer>().await.unwrap() }
    };
    assert!(matches!(check(ticket.clone()).await, JoinAnswer::Waiting { .. }));

    let waiting = door.waiting();
    assert_eq!(waiting.len(), 1);
    assert_eq!(waiting[0].name, "laptop");
    assert!(door.answer(&waiting[0].id, true));
    let JoinAnswer::Approved { token: given, name, id } = check(ticket.clone()).await else { panic!("should be approved") };
    assert_eq!((given.as_str(), name.as_str(), id.as_str()), (token.as_str(), "desk", "hub-desk"));
    // The token it got opens the API; the ticket is spent.
    let res = http.get(format!("{base}/api/snapshot")).bearer_auth(&given).send().await.unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    assert_eq!(check(ticket).await, JoinAnswer::Unknown);
    server.stop().await;
}

#[tokio::test]
async fn a_server_without_a_door_says_nothing() {
    let (server, base, _) = start(FakeHub::new(), 0).await;
    let http = client();
    assert_eq!(http.get(format!("{base}api/hello")).send().await.unwrap().status(), StatusCode::NOT_FOUND);
    let res = http.post(format!("{base}api/join")).json(&JoinAsk::default()).send().await.unwrap();
    assert_eq!(res.status(), StatusCode::NOT_FOUND);
    server.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn browsers_subscribe_to_pushes() {
    let hub = FakeHub::new();
    let token = generate_token();
    let settings = RemoteSettings { enabled: true, bind: "127.0.0.1".into(), port: 0, token: token.clone(), ..Default::default() };
    let file = std::env::temp_dir().join(format!("mothr-push-{}.json", uuid::Uuid::new_v4()));
    let server = RemoteServer::start_with_push(hub.clone(), settings, file.clone()).await.unwrap();
    let base = server.status().local_url.unwrap();
    let http = client();
    let api = format!("{base}api/push");

    // The browser fetches these two without the page's cookie.
    let worker = http.get(format!("{base}sw.js")).send().await.unwrap();
    assert!(worker.headers()["content-type"].to_str().unwrap().starts_with("text/javascript"));
    assert!(worker.text().await.unwrap().contains("notificationclick"));
    let icon = http.get(format!("{base}icon.png")).send().await.unwrap();
    assert_eq!((icon.status(), &icon.headers()["content-type"]), (StatusCode::OK, &"image/png".parse().unwrap()));

    assert_eq!(http.get(&api).send().await.unwrap().status(), StatusCode::UNAUTHORIZED);
    let key: Value = http.get(&api).bearer_auth(&token).send().await.unwrap().json().await.unwrap();
    // An uncompressed P-256 point, as base64url.
    assert_eq!(key["key"].as_str().unwrap().len(), 87);

    let p256dh = "BCVxsr7N_eNgVRqvHtD0zTZsEc6-VV-JvLexhqUzORcxaOzi6-AYWXvTBHm4bjyPjs7Vd8pZGH6SRpkNtoIAiw4";
    let on = |endpoint: &str| json!({ "subscription": { "endpoint": endpoint, "keys": { "p256dh": p256dh, "auth": "BTBZMqHH6r4Tts7J_aSIgg" } }, "prefs": { "github_inbox": "notify" } });
    let plain = http.post(&api).bearer_auth(&token).json(&on("http://push.example/1")).send().await.unwrap();
    assert_eq!(plain.status(), StatusCode::BAD_REQUEST);
    assert!(hub.dispatched.lock().unwrap().is_empty());
    let done = http.post(&api).bearer_auth(&token).json(&on("https://push.example/1")).send().await.unwrap();
    assert_eq!(done.status(), StatusCode::OK);
    assert_eq!(*hub.dispatched.lock().unwrap(), [AppCommand::WatchGithubInbox]);
    assert!(std::fs::read_to_string(&file).unwrap().contains("https://push.example/1"));

    let off = http.delete(&api).bearer_auth(&token).json(&json!({ "endpoint": "https://push.example/1" })).send().await.unwrap();
    assert_eq!(off.status(), StatusCode::OK);
    assert!(!std::fs::read_to_string(&file).unwrap().contains("push.example"));
    let _ = std::fs::remove_file(&file);
}
