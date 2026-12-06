//! The desktop app's link to Mothr's background hub (`mothr-hubd`).
//!
//! The hub runs in a process of its own, so chats keep running when the desktop closes. This is
//! the other end: it finds the hub (starting it when none runs), connects to the API of
//! `mothr-remote` on the hub's loopback endpoint, hands the desktop the same snapshot and events
//! a phone gets ([`Feed`]), and has blocking calls for what the desktop asks of the hub
//! (commands, settings, project search, files). The desktop applies the events with the same
//! reducer as everyone ([`mothr_core::SessionState::apply`]).
//!
//! Only the address and the token of the hub are needed to talk to it, which is how a desktop
//! will one day work with a hub on another computer. What isn't there yet: the transport is
//! plain `ws://` and `http://`, the desktop takes whole transcripts in its snapshot (it needs
//! them all; phones fetch the chats they open), and [`find_hub_binary`] and the spawning are for
//! a hub on this computer.
//!
//! The blocking calls use the runtime given to [`HubClient::start`]: call them from the UI
//! thread or a background thread, never from a task running on that runtime.

use crate::model::ServerMsg;
use crate::socket;
use futures::stream::{SplitSink, SplitStream};
use futures::{SinkExt, StreamExt};
use mothr_core::{
    AgentKind, AppCommand, ChangesQuery, DirListing, GitChanges, FileContent, FileHit, HubEvent, HubInfo, HubSnapshot, HubState, PastChat, ProjectHit, ProjectRef, RemoteState, SessionId, SessionState,
    Settings, SkillListing, Welcome, WorktreeStatus,
};
use parking_lot::{Mutex, RwLock};
use serde::de::DeserializeOwned;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;
use tokio::runtime::Handle;
use tokio::sync::{mpsc, oneshot};
use tokio_tungstenite::tungstenite::Message;

/// Hearing nothing for this long means the hub is gone (it pings every 20 s).
const SILENCE_LIMIT: Duration = Duration::from_secs(50);
/// How long a freshly started hub gets to say it listens.
const START_WAIT: Duration = Duration::from_secs(25);
/// How long a hub asked to exit gets to do it (it saves the chats first).
const STOP_WAIT: Duration = Duration::from_secs(25);

/// What the link tells the desktop, in order.
#[derive(Debug)]
pub enum Feed {
    /// Everything as it is now: on connecting, and again whenever the hub says to start over.
    Snapshot(Box<HubSnapshot>),
    Event(Box<HubEvent>),
    /// The link to the hub dropped, or came back.
    Link(Link),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Link {
    Lost(String),
    Back,
}

/// Why the desktop has no hub.
#[derive(Debug, Clone, PartialEq)]
pub enum StartError {
    /// A hub with chats running that this version can't talk to: the user decides whether to
    /// stop it (see [`HubClient::replace`]).
    NeedsRestart(Box<HubInfo>),
    Failed(String),
}

impl std::fmt::Display for StartError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            StartError::NeedsRestart(info) => write!(f, "The background hub (Mothr {}) has chats running and needs a restart to work with this version", info.version),
            StartError::Failed(e) => f.write_str(e),
        }
    }
}

impl std::error::Error for StartError {}

#[derive(Debug, Clone)]
pub struct Options {
    /// This build's version: a hub of another one is replaced when it has nothing to do.
    pub version: String,
    /// The hub's program, to start it when none runs. See [`find_hub_binary`].
    pub binary: Option<PathBuf>,
}

#[derive(Debug, Clone)]
struct Endpoint {
    state: HubState,
    info: HubInfo,
}

/// Find the hub that runs for this `MOTHR_HOME`, if one does.
async fn probe(http: &reqwest::Client) -> Result<Option<Endpoint>, StartError> {
    let Some(state) = HubState::read() else { return Ok(None) };
    let reply = http.get(format!("{}/api/hub", state.base_url())).bearer_auth(&state.token).timeout(Duration::from_secs(4)).send().await;
    match reply {
        Ok(res) if res.status().is_success() => match res.json::<HubInfo>().await {
            Ok(info) => Ok(Some(Endpoint { state, info })),
            Err(e) => Err(StartError::Failed(format!("the background hub answered something unexpected: {e}"))),
        },
        // A left-over file (the hub was killed), or one a different program's port has taken over.
        Ok(_) => Ok(None),
        Err(e) if e.is_connect() => Ok(None),
        Err(e) => Err(StartError::Failed(format!("the background hub isn't answering: {e}"))),
    }
}

/// Whether the hub's program on disk is newer than the process that started at `started`.
fn newer_than(binary: &Path, started: chrono::DateTime<chrono::Utc>) -> bool {
    std::fs::metadata(binary).and_then(|m| m.modified()).is_ok_and(|m| chrono::DateTime::<chrono::Utc>::from(m) > started + chrono::Duration::seconds(2))
}

/// Start the hub, detached: it must outlive this process.
fn spawn(binary: &Path) -> Result<(), StartError> {
    let log_path = HubState::log_path();
    if let Some(dir) = log_path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let log = std::fs::OpenOptions::new().create(true).append(true).open(&log_path).map_err(|e| StartError::Failed(format!("couldn't open {}: {e}", log_path.display())))?;
    let mut cmd = std::process::Command::new(binary);
    cmd.stdin(std::process::Stdio::null())
        .stdout(log.try_clone().map(std::process::Stdio::from).unwrap_or_else(|_| std::process::Stdio::null()))
        .stderr(std::process::Stdio::from(log));
    mothr_core::process::no_window(&mut cmd);
    mothr_core::process::detached(&mut cmd);
    let mut child = cmd.spawn().map_err(|e| StartError::Failed(format!("couldn't start the background hub ({}): {e}", binary.display())))?;
    // So it doesn't linger as a zombie when the hub exits while this app runs.
    std::thread::spawn(move || {
        let _ = child.wait();
    });
    Ok(())
}

/// Start the hub and wait until it listens.
async fn start_hub(http: &reqwest::Client, binary: Option<&Path>) -> Result<Endpoint, StartError> {
    let binary = binary.ok_or_else(|| StartError::Failed("Mothr's background hub (mothr-hubd) isn't installed next to Mothr".into()))?;
    spawn(binary)?;
    let deadline = tokio::time::Instant::now() + START_WAIT;
    loop {
        if let Some(ep) = probe(http).await? {
            return Ok(ep);
        }
        if tokio::time::Instant::now() >= deadline {
            return Err(StartError::Failed(format!("the background hub didn't start; see {}", HubState::log_path().display())));
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

/// Ask a hub to exit and wait until it has.
async fn stop_hub(http: &reqwest::Client, ep: &Endpoint) -> Result<(), StartError> {
    let _ = http
        .post(format!("{}/api/hub/shutdown", ep.state.base_url()))
        .bearer_auth(&ep.state.token)
        .json(&serde_json::json!({}))
        .timeout(Duration::from_secs(5))
        .send()
        .await;
    let deadline = tokio::time::Instant::now() + STOP_WAIT;
    while HubState::read().is_some_and(|s| s.pid == ep.state.pid) {
        if tokio::time::Instant::now() >= deadline {
            return Err(StartError::Failed(format!("the background hub (process {}) didn't stop", ep.state.pid)));
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    Ok(())
}

/// A hub this build can use: the one running, or a new one. `replace_busy`: also stop a hub
/// that has chats running and can't be talked to.
async fn attach(http: &reqwest::Client, options: &Options, replace_busy: bool) -> Result<Endpoint, StartError> {
    for _ in 0..3 {
        let Some(ep) = probe(http).await? else { return start_hub(http, options.binary.as_deref()).await };
        let stale = options.binary.as_deref().is_some_and(|b| newer_than(b, ep.info.started_at));
        match mothr_core::welcome(&ep.info, &options.version, stale) {
            Welcome::Connect | Welcome::ConnectOutdated => return Ok(ep),
            Welcome::Replace => {}
            Welcome::NeedsRestart if replace_busy => {}
            Welcome::NeedsRestart => return Err(StartError::NeedsRestart(Box::new(ep.info))),
        }
        tracing::info!("replacing the background hub (Mothr {}, protocol {})", ep.info.version, ep.info.protocol);
        stop_hub(http, &ep).await?;
    }
    Err(StartError::Failed("the background hub keeps coming back as another version".into()))
}

/// Where this build's hub program is: `MOTHR_HUBD`, else next to the running program (the
/// installs and `target/<profile>` while developing).
pub fn find_hub_binary() -> Option<PathBuf> {
    if let Some(p) = std::env::var_os("MOTHR_HUBD").filter(|p| !p.is_empty()) {
        return Some(PathBuf::from(p));
    }
    let exe = std::env::current_exe().ok()?;
    let name = if cfg!(windows) { "mothr-hubd.exe" } else { "mothr-hubd" };
    Some(exe.parent()?.join(name)).filter(|p| p.is_file())
}

#[derive(Debug, Clone)]
struct Creds {
    port: u16,
    token: String,
}

/// The desktop's connection to the hub.
pub struct HubClient {
    rt: Handle,
    http: reqwest::Client,
    options: Options,
    creds: RwLock<Creds>,
    info: RwLock<HubInfo>,
    settings: RwLock<Settings>,
    settings_out: mpsc::UnboundedSender<Settings>,
    feed: mpsc::UnboundedSender<Feed>,
    /// Set when the desktop is going away: no reconnecting, no starting a hub again.
    closing: AtomicBool,
    task: Mutex<Vec<tokio::task::JoinHandle<()>>>,
}

impl Drop for HubClient {
    fn drop(&mut self) {
        for t in self.task.lock().drain(..) {
            t.abort();
        }
    }
}

impl HubClient {
    /// Find the hub (starting it if none runs), read its settings and start listening. The
    /// feed's first message is the snapshot.
    pub async fn start(rt: Handle, options: Options) -> Result<(Arc<Self>, mpsc::UnboundedReceiver<Feed>), StartError> {
        Self::start_inner(rt, options, false).await
    }

    /// [`Self::start`], stopping a hub with chats running that can't be talked to (after the
    /// user said so).
    pub async fn replace(rt: Handle, options: Options) -> Result<(Arc<Self>, mpsc::UnboundedReceiver<Feed>), StartError> {
        Self::start_inner(rt, options, true).await
    }

    async fn start_inner(rt: Handle, options: Options, replace_busy: bool) -> Result<(Arc<Self>, mpsc::UnboundedReceiver<Feed>), StartError> {
        let http = reqwest::Client::builder().connect_timeout(Duration::from_secs(3)).timeout(Duration::from_secs(20)).build().map_err(|e| StartError::Failed(e.to_string()))?;
        let ep = attach(&http, &options, replace_busy).await?;
        let (feed, feed_rx) = mpsc::unbounded_channel();
        let (settings_out, settings_in) = mpsc::unbounded_channel();
        let this = Arc::new(Self {
            rt: rt.clone(),
            http,
            options,
            creds: RwLock::new(Creds { port: ep.state.port, token: ep.state.token.clone() }),
            info: RwLock::new(ep.info),
            settings: RwLock::new(Settings::default()),
            settings_out,
            feed,
            closing: AtomicBool::new(false),
            task: Mutex::new(vec![]),
        });
        let settings = this.get_json::<Settings>("/api/settings", &[]).await.map_err(|e| StartError::Failed(format!("couldn't read the settings from the hub: {e:#}")))?;
        *this.settings.write() = settings;
        let tasks = vec![rt.spawn(run_feed(Arc::downgrade(&this))), rt.spawn(run_settings_writer(Arc::downgrade(&this), settings_in))];
        *this.task.lock() = tasks;
        Ok((this, feed_rx))
    }

    /// The runtime the link runs on.
    pub fn runtime(&self) -> Handle {
        self.rt.clone()
    }

    fn creds(&self) -> Creds {
        self.creds.read().clone()
    }

    fn url(&self, route: &str) -> String {
        format!("http://127.0.0.1:{}{route}", self.creds().port)
    }

    /// Run `f` to the end from a thread that isn't a task of the runtime.
    fn block<F: Future>(&self, f: F) -> F::Output {
        self.rt.block_on(f)
    }

    async fn send<T: DeserializeOwned>(&self, req: reqwest::RequestBuilder) -> anyhow::Result<T> {
        let res = req.bearer_auth(self.creds().token).send().await.map_err(describe)?;
        let status = res.status();
        if !status.is_success() {
            let body = res.json::<serde_json::Value>().await.ok();
            let reason = body.as_ref().and_then(|v| v.get("error")?.as_str().map(str::to_string)).unwrap_or_else(|| format!("the hub refused that ({status})"));
            anyhow::bail!(reason);
        }
        res.json().await.map_err(describe)
    }

    async fn get_json<T: DeserializeOwned>(&self, route: &str, query: &[(&str, String)]) -> anyhow::Result<T> {
        self.send(self.http.get(self.url(route)).query(query)).await
    }

    // -------------------------------------------------------------------------------- state

    /// The settings, as the hub has them (kept here, so this is cheap to call while drawing).
    pub fn settings(&self) -> Settings {
        self.settings.read().clone()
    }

    /// Replace the settings. They're what [`Self::settings`] returns at once, and reach the
    /// hub (which saves them, and starts or stops its phone server to match) in order.
    pub fn update_settings(&self, new: Settings) {
        *self.settings.write() = new.clone();
        let _ = self.settings_out.send(new);
    }

    /// What the hub said about itself when last asked.
    pub fn info(&self) -> HubInfo {
        self.info.read().clone()
    }

    /// Ask the hub about itself now.
    pub async fn fetch_info(&self) -> anyhow::Result<HubInfo> {
        let info: HubInfo = self.get_json("/api/hub", &[]).await?;
        *self.info.write() = info.clone();
        Ok(info)
    }

    /// Where the hub keeps its skill library.
    pub fn skills_dir(&self) -> PathBuf {
        self.info.read().skills_dir.clone()
    }

    /// The phone and web server of the hub.
    pub async fn remote_state(&self) -> anyhow::Result<RemoteState> {
        self.get_json("/api/hub/remote", &[]).await
    }

    /// Whether the desktop's version of Mothr differs from the hub's (a restart brings the update).
    pub fn hub_is_outdated(&self) -> bool {
        let info = self.info.read();
        info.version != self.options.version || self.options.binary.as_deref().is_some_and(|b| newer_than(b, info.started_at))
    }

    // ----------------------------------------------------------------------------- commands

    /// Execute a command. `NewSession` returns the new id.
    pub fn dispatch(&self, command: AppCommand) -> anyhow::Result<Option<SessionId>> {
        #[derive(serde::Deserialize)]
        struct Reply {
            ok: bool,
            #[serde(default)]
            session_id: Option<SessionId>,
            #[serde(default)]
            error: Option<String>,
        }
        self.block(async {
            let res = self.http.post(self.url("/api/command")).bearer_auth(self.creds().token).json(&command).timeout(Duration::from_secs(15)).send().await.map_err(describe)?;
            let reply: Reply = res.json().await.map_err(describe)?;
            if reply.ok { Ok(reply.session_id) } else { Err(anyhow::anyhow!(reply.error.unwrap_or_else(|| "the hub refused that".into()))) }
        })
    }

    pub fn session(&self, id: SessionId) -> Option<SessionState> {
        self.block(self.get_json(&format!("/api/sessions/{id}"), &[])).ok()
    }

    pub fn search_projects(&self, query: &str, limit: usize) -> Vec<ProjectHit> {
        self.block(self.get_json("/api/projects", &[("q", query.to_string()), ("limit", limit.to_string())])).unwrap_or_default()
    }

    /// The project at `path`, if the hub knows it.
    pub fn project(&self, path: &Path) -> Option<ProjectRef> {
        self.block(self.get_json::<Option<ProjectRef>>("/api/projects/get", &[("path", path.display().to_string())])).ok().flatten()
    }

    /// Add a folder to the projects by hand.
    pub fn add_project(&self, path: PathBuf) -> Option<ProjectRef> {
        self.block(self.send::<Option<ProjectRef>>(self.http.post(self.url("/api/projects/add")).json(&serde_json::json!({ "path": path })))).ok().flatten()
    }

    pub fn past_chats(&self, agent: AgentKind) -> anyhow::Result<Vec<PastChat>> {
        self.block(self.get_json("/api/past_chats", &[("agent", agent.id().to_string())]))
    }

    pub fn worktree_status(&self, id: SessionId) -> anyhow::Result<WorktreeStatus> {
        self.block(self.get_json(&format!("/api/sessions/{id}/worktree"), &[]))
    }

    /// The files changed in a chat's checkout, read from git on the hub's computer.
    pub fn chat_changes(&self, id: SessionId, query: ChangesQuery<'_>) -> anyhow::Result<GitChanges> {
        let mut params = vec![];
        if let Some(path) = query.only {
            params.push(("path", path.to_string()));
        }
        if query.patches {
            params.push(("patches", "true".to_string()));
        }
        if query.uncommitted {
            params.push(("uncommitted", "true".to_string()));
        }
        self.block(self.get_json(&format!("/api/sessions/{id}/changes"), &params))
    }

    pub fn list_dir(&self, project: &Path, dir: &str) -> anyhow::Result<DirListing> {
        self.block(self.get_json("/api/projects/files", &[("project", project.display().to_string()), ("path", dir.to_string())]))
    }

    pub fn read_file(&self, project: &Path, file: &str) -> anyhow::Result<FileContent> {
        self.block(self.get_json("/api/projects/file", &[("project", project.display().to_string()), ("path", file.to_string())]))
    }

    pub fn find_files(&self, project: &Path, query: &str, limit: usize) -> anyhow::Result<Vec<FileHit>> {
        self.block(self.get_json("/api/projects/find", &[("project", project.display().to_string()), ("q", query.to_string()), ("limit", limit.to_string())]))
    }

    /// Search the open skills index. Await the receiver from any executor.
    pub fn search_skills(self: &Arc<Self>, query: String) -> oneshot::Receiver<anyhow::Result<Vec<SkillListing>>> {
        self.in_background(move |this| async move { this.get_json("/api/skills/search", &[("q", query)]).await })
    }

    /// Every skill in a GitHub repo ("owner/name"). Await the receiver from any executor.
    pub fn browse_skills(self: &Arc<Self>, repo: String) -> oneshot::Receiver<anyhow::Result<Vec<SkillListing>>> {
        self.in_background(move |this| async move { this.get_json("/api/skills/browse", &[("repo", repo)]).await })
    }

    /// Skills other agents keep on the hub's computer, ready to add to the library.
    pub fn local_agent_skills(self: &Arc<Self>) -> oneshot::Receiver<Vec<SkillListing>> {
        let (tx, rx) = oneshot::channel();
        let this = self.clone();
        self.rt.spawn(async move {
            let _ = tx.send(this.get_json("/api/skills/local", &[]).await.unwrap_or_default());
        });
        rx
    }

    fn in_background<T: Send + 'static, F: Future<Output = anyhow::Result<T>> + Send + 'static>(self: &Arc<Self>, f: impl FnOnce(Arc<Self>) -> F) -> oneshot::Receiver<anyhow::Result<T>> {
        let (tx, rx) = oneshot::channel();
        let job = f(self.clone());
        self.rt.spawn(async move {
            let _ = tx.send(job.await);
        });
        rx
    }

    /// File a new-chat draft's terminal under the chat it became.
    pub fn rekey_terminal(&self, draft: mothr_core::TerminalId, chat: SessionId) {
        let _ = self.block(self.send::<serde_json::Value>(self.http.post(self.url(&format!("/api/terminals/{draft}/rekey"))).json(&serde_json::json!({ "to": chat }))));
    }

    /// Open a WebSocket on the hub (`route` starts with `/`, and may carry a query).
    pub async fn open_stream(&self, route: &str) -> anyhow::Result<Stream> {
        let creds = self.creds();
        let sep = if route.contains('?') { '&' } else { '?' };
        let url = format!("ws://127.0.0.1:{}{route}{sep}token={}", creds.port, creds.token);
        let (ws, _) = tokio::time::timeout(Duration::from_secs(10), socket::open(&url)).await.map_err(|_| anyhow::anyhow!("the hub didn't answer"))??;
        Ok(Stream { ws })
    }

    // --------------------------------------------------------------------------- the hub itself

    /// End the agent of every running chat (the chats stay, ended).
    pub fn stop_chats(&self) -> anyhow::Result<()> {
        self.block(self.send::<serde_json::Value>(self.http.post(self.url("/api/hub/stop_chats")))).map(|_| ())
    }

    /// Stop the hub (and with it every chat) and start a new one: the link follows by itself.
    pub fn restart_hub(&self) -> anyhow::Result<()> {
        self.block(self.send::<serde_json::Value>(self.http.post(self.url("/api/hub/shutdown")).json(&serde_json::json!({})))).map(|_| ())
    }

    /// The desktop is quitting. Without `keep_running` the hub stops the chats and exits too
    /// (unless another desktop app uses it); this returns once it has, or after a few seconds.
    pub fn quit(&self, keep_running: bool) {
        self.closing.store(true, Ordering::SeqCst);
        if keep_running {
            return;
        }
        let pid = self.info.read().pid;
        let _ = self.block(self.send::<serde_json::Value>(self.http.post(self.url("/api/hub/shutdown")).json(&serde_json::json!({ "only_client": true })).timeout(Duration::from_secs(5))));
        self.block(async {
            let deadline = tokio::time::Instant::now() + Duration::from_secs(8);
            while HubState::read().is_some_and(|s| s.pid == pid) && tokio::time::Instant::now() < deadline {
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
        });
    }
}

fn describe(e: reqwest::Error) -> anyhow::Error {
    if e.is_timeout() {
        anyhow::anyhow!("the background hub didn't answer in time")
    } else if e.is_connect() {
        anyhow::anyhow!("can't reach the background hub")
    } else {
        anyhow::anyhow!(e)
    }
}

/// PUT the settings the desktop changed, one after the other (only the latest of a burst).
async fn run_settings_writer(this: std::sync::Weak<HubClient>, mut changes: mpsc::UnboundedReceiver<Settings>) {
    while let Some(mut latest) = changes.recv().await {
        while let Ok(newer) = changes.try_recv() {
            latest = newer;
        }
        let Some(this) = this.upgrade() else { return };
        if let Err(e) = this.send::<serde_json::Value>(this.http.put(this.url("/api/settings")).json(&latest)).await {
            tracing::warn!("the hub didn't take the settings: {e:#}");
            let toast = HubEvent::Toast { level: mothr_core::NoticeLevel::Error, text: format!("Couldn't save the settings: {e:#}") };
            let _ = this.feed.send(Feed::Event(Box::new(toast)));
        }
    }
}

/// Keep the link to the hub up: connect, pass on what it says, and when it drops find the hub
/// again (it may have been restarted, or have exited).
async fn run_feed(this: std::sync::Weak<HubClient>) {
    let mut backoff = Duration::from_millis(300);
    let mut was_lost = false;
    loop {
        let Some(client) = this.upgrade() else { return };
        if client.closing.load(Ordering::SeqCst) {
            return;
        }
        let creds = client.creds();
        let url = format!("ws://127.0.0.1:{}/api/ws?token={}", creds.port, creds.token);
        let reason = match tokio::time::timeout(Duration::from_secs(10), socket::open(&url)).await {
            Ok(Ok((ws, heard))) => {
                backoff = Duration::from_millis(300);
                let (_sink, mut stream) = ws.split();
                // The settings and the info may have changed while the link was down.
                if was_lost && let Ok(s) = client.get_json::<Settings>("/api/settings", &[]).await {
                    *client.settings.write() = s;
                }
                if let Ok(info) = client.get_json::<HubInfo>("/api/hub", &[]).await {
                    *client.info.write() = info;
                }
                let feed = client.feed.clone();
                if was_lost {
                    was_lost = false;
                    let _ = feed.send(Feed::Link(Link::Back));
                }
                drop(client);
                loop {
                    match socket::next_unless_silent(&mut stream, &heard, SILENCE_LIMIT).await {
                        None => break "the background hub stopped answering".to_string(),
                        Some(None) => break "the background hub closed the connection".to_string(),
                        Some(Some(Err(e))) => break e.to_string(),
                        Some(Some(Ok(Message::Close(_)))) => break "the background hub closed the connection".to_string(),
                        Some(Some(Ok(Message::Text(text)))) => {
                            if let Some(this) = this.upgrade() {
                                pass_on(&this, text.as_str());
                            } else {
                                return;
                            }
                        }
                        Some(Some(Ok(_))) => {}
                    }
                }
            }
            Ok(Err(e)) => e.to_string(),
            Err(_) => "the background hub didn't answer".to_string(),
        };
        let Some(client) = this.upgrade() else { return };
        if client.closing.load(Ordering::SeqCst) {
            return;
        }
        if !was_lost {
            was_lost = true;
            let _ = client.feed.send(Feed::Link(Link::Lost(reason.clone())));
        }
        tracing::info!("lost the link to the background hub: {reason}");
        tokio::time::sleep(backoff).await;
        backoff = (backoff * 2).min(Duration::from_secs(5));
        // Find the hub again; start one if it went away (it may have been asked to restart, or
        // crashed): the chats it had are ended, and can be resumed.
        match attach(&client.http, &client.options, false).await {
            Ok(ep) => {
                *client.creds.write() = Creds { port: ep.state.port, token: ep.state.token };
                *client.info.write() = ep.info;
            }
            Err(e) => tracing::warn!("{e}"),
        }
    }
}

fn pass_on(client: &HubClient, text: &str) {
    let msg = match serde_json::from_str::<ServerMsg>(text) {
        Ok(m) => m,
        Err(e) => {
            tracing::debug!("ignoring a message from the hub: {e}");
            return;
        }
    };
    match msg {
        ServerMsg::Snapshot { data, .. } => {
            let _ = client.feed.send(Feed::Snapshot(data));
        }
        ServerMsg::Event { data } => {
            if let HubEvent::Settings { settings } = &*data {
                *client.settings.write() = (**settings).clone();
            }
            let _ = client.feed.send(Feed::Event(data));
        }
        ServerMsg::Transcript { .. } | ServerMsg::Ack { .. } => {}
    }
}

/// A WebSocket to the hub.
pub struct Stream {
    ws: socket::Socket,
}

/// A message on a [`Stream`].
#[derive(Debug, PartialEq, Eq)]
pub enum Frame {
    Binary(Vec<u8>),
    Text(String),
}

pub struct StreamTx(SplitSink<socket::Socket, Message>);
pub struct StreamRx(SplitStream<socket::Socket>);

impl Stream {
    pub fn split(self) -> (StreamTx, StreamRx) {
        let (tx, rx) = self.ws.split();
        (StreamTx(tx), StreamRx(rx))
    }
}

impl StreamTx {
    /// False when the connection is gone.
    pub async fn binary(&mut self, bytes: Vec<u8>) -> bool {
        self.0.send(Message::Binary(bytes.into())).await.is_ok()
    }

    pub async fn text(&mut self, text: String) -> bool {
        self.0.send(Message::text(text)).await.is_ok()
    }
}

impl StreamRx {
    /// The next message, or `None` when the connection ended.
    pub async fn next(&mut self) -> Option<Frame> {
        loop {
            match self.0.next().await? {
                Ok(Message::Binary(b)) => return Some(Frame::Binary(b.to_vec())),
                Ok(Message::Text(t)) => return Some(Frame::Text(t.as_str().to_string())),
                Ok(Message::Close(_)) | Err(_) => return None,
                Ok(_) => {}
            }
        }
    }
}
