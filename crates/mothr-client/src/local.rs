//! The desktop app's link to Mothr's background hub (`mothr-hubd`).
//!
//! The hub runs in a process of its own, so chats keep running when the desktop closes. This is
//! the other end: it finds the hub (starting it when none runs), connects to the API of
//! `mothr-remote` on the hub's loopback endpoint, hands the desktop the same snapshot and events
//! a phone gets ([`Feed`]), and has blocking calls for what the desktop asks of the hub
//! (commands, settings, project search, files). The desktop applies the events with the same
//! reducer as everyone ([`mothr_core::SessionState::apply`]).
//!
//! Only the address and the token of the hub are needed to talk to it, so the same client works
//! with a hub on another computer ([`Target`]): one reached by a pairing link (an address and a
//! token), or one this app starts over SSH and reaches through a forwarded port
//! ([`crate::ssh`]). A hub on this computer sends whole transcripts in its snapshot; a remote
//! one is asked for outlines (`transcripts=on_demand`), and the chat on screen asks for its
//! pages through [`HubClient::request_transcript`] (see [`crate::pages`]).
//!
//! The blocking calls use the runtime given to [`HubClient::start`]: call them from the UI
//! thread or a background thread, never from a task running on that runtime.

use crate::model::ServerMsg;
use crate::socket;
use crate::ssh::{Forward, Ssh};
use futures::stream::{SplitSink, SplitStream};
use futures::{SinkExt, StreamExt};
use mothr_core::{
    AgentKind, AppCommand, ChangesQuery, ChatFile, DirListing, Entry, GitChanges, FileContent, FileHit, HubEvent, HubInfo, HubSnapshot, HubState, PastChat, ProjectHit, ProjectRef, RemoteState, SessionId, SessionState,
    Settings, SkillListing, SshTarget, Unloaded, Welcome, WorktreeStatus,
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
use tokio_tungstenite::tungstenite::{Error as WsError, Message};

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
    /// `true`: the chats are outlines, and transcripts come when asked for.
    Snapshot(Box<HubSnapshot>, bool),
    Event(Box<HubEvent>),
    /// A page of a chat's transcript that was asked for.
    Transcript(Box<Page>),
    /// The link to the hub dropped, or came back.
    Link(Link),
}

/// A page of a chat's transcript (see [`crate::pages::Pages`]).
#[derive(Debug)]
pub struct Page {
    pub session_id: SessionId,
    /// The newest page carries the chat itself (without its entries).
    pub state: Option<Box<SessionState>>,
    pub entries: Vec<Entry>,
    /// What's above the page; none when it reaches the top.
    pub unloaded: Option<Unloaded>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Link {
    Lost(String),
    /// The hub answers but no longer takes the token of the link this computer was added with
    /// (it was replaced, or the hub was set up again). Trying again won't help: pair again.
    Rejected,
    Back,
}

/// What to tell about a hub that no longer takes the token it was paired with.
pub const REJECTED: &str = "This computer doesn't accept the link anymore. Pair again.";

/// Whether a failed WebSocket handshake was the hub refusing the token.
fn token_refused(e: &WsError) -> bool {
    matches!(e, WsError::Http(res) if matches!(res.status().as_u16(), 401 | 403))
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

/// Where the hub is.
#[derive(Debug, Clone, Default)]
pub enum Target {
    /// This computer's: found through `hub.json`, started when none runs.
    #[default]
    Local,
    /// Another computer's, by a pairing link: `http(s)://host[:port]` and its token.
    Link { base: String, token: String },
    /// Another computer's, started and forwarded over SSH. `hubd` is this computer's own hub
    /// program, put there when that computer is the same kind and has none of this version.
    Ssh { target: SshTarget, hubd: Option<PathBuf> },
}

#[derive(Debug, Clone)]
pub struct Options {
    /// This build's version: a hub of another one is replaced when it has nothing to do.
    pub version: String,
    /// The hub's program, to start it when none runs. See [`find_hub_binary`].
    pub binary: Option<PathBuf>,
    pub target: Target,
}

impl Options {
    /// For the hub on this computer.
    pub fn local(version: String, binary: Option<PathBuf>) -> Self {
        Self { version, binary, target: Target::Local }
    }
}

/// How a hub is reached, and what that keeps alive.
enum Host {
    Local,
    Link,
    Ssh(Box<SshHost>),
}

struct SshHost {
    ssh: Ssh,
    hubd: Option<PathBuf>,
    forward: tokio::sync::Mutex<Option<Forward>>,
}

#[derive(Debug, Clone)]
struct Endpoint {
    /// `http://host:port`, without a trailing slash.
    base: String,
    token: String,
    info: HubInfo,
}

/// `ws://` or `wss://` for an `http(s)://` base.
fn ws_base(base: &str) -> String {
    match base.strip_prefix("https://") {
        Some(rest) => format!("wss://{rest}"),
        None => format!("ws://{}", base.trim_start_matches("http://")),
    }
}

/// Ask a hub about itself. `Ok(None)`: nothing answers there.
async fn probe_at(http: &reqwest::Client, base: &str, token: &str) -> Result<Option<HubInfo>, StartError> {
    let reply = http.get(format!("{base}/api/hub")).bearer_auth(token).timeout(Duration::from_secs(8)).send().await;
    match reply {
        Ok(res) if res.status().is_success() => match res.json::<HubInfo>().await {
            Ok(info) => Ok(Some(info)),
            Err(e) => Err(StartError::Failed(format!("the hub answered something unexpected: {e}"))),
        },
        Ok(res) if res.status() == reqwest::StatusCode::UNAUTHORIZED || res.status() == reqwest::StatusCode::FORBIDDEN => {
            Err(StartError::Failed("the hub didn't accept the token. Pair again with a fresh link".into()))
        }
        // An older hub has no such route; a left-over file, or a port another program took.
        Ok(res) if res.status() == reqwest::StatusCode::NOT_FOUND => Err(StartError::Failed("that isn't a hub this version of Mothr can talk to. Update Mothr there".into())),
        Ok(_) => Ok(None),
        Err(e) if e.is_connect() => Ok(None),
        Err(e) => Err(StartError::Failed(format!("the hub isn't answering: {e}"))),
    }
}

/// Find the hub that runs for this `MOTHR_HOME`, if one does.
async fn probe(http: &reqwest::Client) -> Result<Option<Endpoint>, StartError> {
    let Some(state) = HubState::read() else { return Ok(None) };
    let base = state.base_url();
    Ok(probe_at(http, &base, &state.token).await?.map(|info| Endpoint { base, token: state.token, info }))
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
    mothr_core::process::spawn_background(binary, &log_path, &mothr_core::data_dir().to_string_lossy()).map_err(|e| StartError::Failed(format!("couldn't start the background hub ({}): {e}", binary.display())))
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
async fn stop_hub(http: &reqwest::Client, ep: &Endpoint, pid_file: bool) -> Result<(), StartError> {
    let _ = http.post(format!("{}/api/hub/shutdown", ep.base)).bearer_auth(&ep.token).json(&serde_json::json!({})).timeout(Duration::from_secs(5)).send().await;
    let deadline = tokio::time::Instant::now() + STOP_WAIT;
    loop {
        // On this computer the hub's state file goes first; elsewhere it stops answering.
        let gone = if pid_file { !HubState::read().is_some_and(|s| s.pid == ep.info.pid) } else { !matches!(probe_at(http, &ep.base, &ep.token).await, Ok(Some(_))) };
        if gone {
            return Ok(());
        }
        if tokio::time::Instant::now() >= deadline {
            return Err(StartError::Failed(format!("the background hub (process {}) didn't stop", ep.info.pid)));
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

/// What to do with a hub found running: `Some` to use it.
fn welcomed(ep: Endpoint, options: &Options, stale: bool, replace_busy: bool) -> Result<Option<Endpoint>, StartError> {
    match mothr_core::welcome(&ep.info, &options.version, stale) {
        Welcome::Connect | Welcome::ConnectOutdated => Ok(Some(ep)),
        Welcome::Replace => Ok(None),
        Welcome::NeedsRestart if replace_busy => Ok(None),
        Welcome::NeedsRestart => Err(StartError::NeedsRestart(Box::new(ep.info))),
    }
}

/// A hub this build can use: the one running, or a new one. `replace_busy`: also stop a hub
/// that has chats running and can't be talked to.
async fn attach(http: &reqwest::Client, options: &Options, host: &Host, replace_busy: bool) -> Result<Endpoint, StartError> {
    match (&options.target, host) {
        (Target::Link { base, token }, _) => attach_link(http, options, base, token).await,
        (Target::Ssh { .. }, Host::Ssh(h)) => attach_ssh(http, options, &h.ssh, h.hubd.as_deref(), &h.forward, replace_busy).await,
        _ => attach_local(http, options, replace_busy).await,
    }
}

async fn attach_local(http: &reqwest::Client, options: &Options, replace_busy: bool) -> Result<Endpoint, StartError> {
    for _ in 0..3 {
        let Some(ep) = probe(http).await? else { return start_hub(http, options.binary.as_deref()).await };
        let stale = options.binary.as_deref().is_some_and(|b| newer_than(b, ep.info.started_at));
        let info = ep.info.clone();
        if let Some(ep) = welcomed(ep.clone(), options, stale, replace_busy)? {
            return Ok(ep);
        }
        tracing::info!("replacing the background hub (Mothr {}, protocol {})", info.version, info.protocol);
        stop_hub(http, &ep, true).await?;
    }
    Err(StartError::Failed("the background hub keeps coming back as another version".into()))
}

/// A hub reached by a pairing link: it is somebody else's to start and stop, so what can be
/// talked to is used.
async fn attach_link(http: &reqwest::Client, options: &Options, base: &str, token: &str) -> Result<Endpoint, StartError> {
    let Some(info) = probe_at(http, base, token).await? else {
        return Err(StartError::Failed(format!("can't reach {base}. Is Mothr running there with Remote on?")));
    };
    if !(mothr_core::MIN_PROTOCOL..=mothr_core::PROTOCOL).contains(&info.protocol) {
        return Err(StartError::Failed(format!("that computer runs Mothr {}, which this version ({}) can't talk to. Update Mothr on one of them", info.version, options.version)));
    }
    Ok(Endpoint { base: base.trim_end_matches('/').to_string(), token: token.to_string(), info })
}

/// This build's hub program for a computer, found or put there, and its path there.
async fn ensure_remote_hubd(ssh: &Ssh, options: &Options, local_hubd: Option<&Path>) -> Result<String, StartError> {
    let fail = |e: anyhow::Error| StartError::Failed(format!("{e:#}"));
    let probe = ssh.probe().await.map_err(fail)?;
    let newer = |have: &str| semver::Version::parse(have).ok().zip(semver::Version::parse(&options.version).ok()).is_some_and(|(have, ours)| have > ours);
    if let (Some(bin), Some(have)) = (&probe.bin, &probe.version)
        && (have == &options.version || newer(have))
    {
        return Ok(bin.clone());
    }
    // Put this version there: this computer's own program when the other is the same kind of
    // system, else the release's.
    let scratch = std::env::temp_dir().join(format!("mothr-hubd-upload-{}", std::process::id()));
    let _ = tokio::fs::remove_dir_all(&scratch).await;
    let result = async {
        let source = match local_hubd.filter(|_| probe.is_this_system()) {
            Some(own) => own.to_path_buf(),
            None => {
                let (os, arch) = probe.platform().ok_or_else(|| anyhow::anyhow!("There is no Mothr hub for {} {} yet. Linux (x86-64) and macOS (Apple silicon) computers can run one", probe.os, probe.arch))?;
                download_hubd(&options.version, os, arch, &scratch).await?
            }
        };
        ssh.upload_hubd(&source).await?;
        anyhow::Ok(())
    }
    .await;
    let _ = tokio::fs::remove_dir_all(&scratch).await;
    result.map_err(fail)?;
    ssh.probe().await.map_err(fail)?.bin.ok_or_else(|| StartError::Failed(format!("mothr-hubd didn't install on {}", ssh.host())))
}

/// The release's hub program for a system, verified and unpacked into `scratch`.
async fn download_hubd(version: &str, os: &str, arch: &str, scratch: &Path) -> anyhow::Result<PathBuf> {
    use anyhow::Context as _;
    let version = semver::Version::parse(version).with_context(|| format!("{version} isn't a release version"))?;
    let client = mothr_update::Client::new(&format!("mothr/{version}"))?;
    let release = client.release(&version).await?;
    let asset = mothr_update::hubd_asset(&version, os, arch);
    let archive = scratch.join(&asset);
    client.download_verified(&release, &asset, &archive).await?;
    let mut tar = tokio::process::Command::new("tar");
    tar.arg("-xzf").arg(&archive).arg("-C").arg(scratch);
    mothr_core::process::no_window(tar.as_std_mut());
    let out = tar.output().await.context("couldn't run tar")?;
    anyhow::ensure!(out.status.success(), "couldn't unpack {asset}: {}", String::from_utf8_lossy(&out.stderr).trim());
    let dir = asset.trim_end_matches(".tar.gz");
    let binary = scratch.join(dir).join("mothr-hubd");
    anyhow::ensure!(binary.is_file(), "{asset} has no mothr-hubd");
    Ok(binary)
}

async fn attach_ssh(http: &reqwest::Client, options: &Options, ssh: &Ssh, local_hubd: Option<&Path>, forward: &tokio::sync::Mutex<Option<Forward>>, replace_busy: bool) -> Result<Endpoint, StartError> {
    let fail = |e: anyhow::Error| StartError::Failed(format!("{e:#}"));
    let bin = ensure_remote_hubd(ssh, options, local_hubd).await?;
    for _ in 0..3 {
        let state = ssh.start_hub(&bin).await.map_err(fail)?;
        let mut forward = forward.lock().await;
        // The same forward while it carries to the hub's port; a new one when the hub moved.
        let reusable = forward.as_mut().is_some_and(|f| f.alive() && f.remote_port() == state.port);
        let local_port = match forward.as_ref().filter(|_| reusable) {
            Some(f) => f.local_port(),
            None => {
                *forward = None;
                let f = ssh.forward(state.port).await.map_err(fail)?;
                let port = f.local_port();
                *forward = Some(f);
                port
            }
        };
        let base = format!("http://127.0.0.1:{local_port}");
        let Some(info) = probe_at(http, &base, &state.token).await? else {
            return Err(StartError::Failed(format!("the hub on {} isn't answering", ssh.host())));
        };
        let ep = Endpoint { base, token: state.token, info };
        if let Some(ep) = welcomed(ep.clone(), options, false, replace_busy)? {
            return Ok(ep);
        }
        tracing::info!("replacing the hub on {} (Mothr {}, protocol {})", ssh.host(), ep.info.version, ep.info.protocol);
        stop_hub(http, &ep, false).await?;
        *forward = None;
    }
    Err(StartError::Failed(format!("the hub on {} keeps coming back as another version", ssh.host())))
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
    base: String,
    token: String,
}

/// The desktop's connection to the hub.
pub struct HubClient {
    rt: Handle,
    http: reqwest::Client,
    options: Options,
    host: Host,
    creds: RwLock<Creds>,
    info: RwLock<HubInfo>,
    settings: RwLock<Settings>,
    settings_out: mpsc::UnboundedSender<Settings>,
    feed: mpsc::UnboundedSender<Feed>,
    /// Set when the desktop is going away: no reconnecting, no starting a hub again.
    closing: AtomicBool,
    /// Requests for the live connection to send (transcript pages).
    ask: Mutex<Option<mpsc::UnboundedSender<String>>>,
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
        let host = match &options.target {
            Target::Local => Host::Local,
            Target::Link { .. } => Host::Link,
            Target::Ssh { target, hubd } => Host::Ssh(Box::new(SshHost { ssh: Ssh::new(target.clone()), hubd: hubd.clone(), forward: tokio::sync::Mutex::new(None) })),
        };
        let ep = attach(&http, &options, &host, replace_busy).await?;
        let (feed, feed_rx) = mpsc::unbounded_channel();
        let (settings_out, settings_in) = mpsc::unbounded_channel();
        let this = Arc::new(Self {
            rt: rt.clone(),
            http,
            options,
            host,
            creds: RwLock::new(Creds { base: ep.base.clone(), token: ep.token.clone() }),
            info: RwLock::new(ep.info),
            settings: RwLock::new(Settings::default()),
            settings_out,
            feed,
            closing: AtomicBool::new(false),
            ask: Mutex::new(None),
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
        format!("{}{route}", self.creds().base)
    }

    /// Whether the hub is on this computer (so its files and repos can be read directly).
    pub fn is_local(&self) -> bool {
        matches!(self.options.target, Target::Local)
    }

    /// Whether chats come as outlines, with transcripts asked for one at a time.
    fn on_demand(&self) -> bool {
        !self.is_local()
    }

    /// Ask for a page of a chat's transcript: the newest, or the one ending before an entry.
    /// It arrives as a [`Feed::Transcript`]. Does nothing while there is no connection (the
    /// chat is asked for again when there is one).
    pub fn request_transcript(&self, session_id: SessionId, before: Option<String>) {
        let mut ask = serde_json::json!({ "id": 0, "op": "transcript", "session_id": session_id });
        if let Some(before) = before {
            ask["before"] = serde_json::Value::String(before);
        }
        if let Some(tx) = &*self.ask.lock() {
            let _ = tx.send(ask.to_string());
        }
    }

    /// POST a JSON body to a route of the hub and read its JSON answer (blocking).
    pub fn post<T: DeserializeOwned>(&self, route: &str, body: &serde_json::Value) -> anyhow::Result<T> {
        self.block(self.send(self.http.post(self.url(route)).json(body).timeout(Duration::from_secs(60))))
    }

    /// GET a route of the hub (blocking).
    pub fn get<T: DeserializeOwned>(&self, route: &str, query: &[(&str, String)]) -> anyhow::Result<T> {
        self.block(self.get_json(route, query))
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

    // ------------------------------------------------------------------ screens and nearby

    /// How screen sharing is doing on the hub's computer.
    pub async fn screen_status(&self) -> anyhow::Result<mothr_core::ScreenStatus> {
        self.get_json("/api/screen", &[]).await
    }

    /// Ask the hub's computer for a stream of its screen.
    pub async fn screen_session(&self, req: &mothr_core::SessionRequest) -> anyhow::Result<mothr_core::SessionGrant> {
        self.send(self.http.post(self.url("/api/screen/session")).json(req).timeout(Duration::from_secs(30))).await
    }

    /// Other computers' hubs the hub found on its network and tailnet.
    pub async fn nearby(&self) -> anyhow::Result<Vec<mothr_core::Nearby>> {
        self.get_json("/api/nearby", &[]).await
    }

    /// Who the hub is to other computers.
    pub async fn identity(&self) -> anyhow::Result<mothr_core::Hello> {
        self.get_json("/api/hub/identity", &[]).await
    }

    /// Let a computer that asked join the hub's computer, or not.
    pub async fn answer_join(&self, id: &str, allow: bool) -> anyhow::Result<()> {
        self.send::<serde_json::Value>(self.http.post(self.url(&format!("/api/hub/joins/{id}"))).json(&serde_json::json!({ "allow": allow }))).await.map(drop)
    }

    /// Where the hub is.
    pub fn target(&self) -> &Target {
        &self.options.target
    }

    /// Whether the desktop's version of Mothr differs from the hub's (a restart brings the update).
    pub fn hub_is_outdated(&self) -> bool {
        let info = self.info.read();
        info.version != self.options.version || (self.is_local() && self.options.binary.as_deref().is_some_and(|b| newer_than(b, info.started_at)))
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

    /// Every file a chat and its subagents made for the user.
    pub fn chat_files(&self, id: SessionId) -> anyhow::Result<Vec<ChatFile>> {
        self.block(self.get_json(&format!("/api/sessions/{id}/files"), &[]))
    }

    /// All of them in one zip (blocking).
    pub fn chat_files_zip(&self, id: SessionId) -> anyhow::Result<Vec<u8>> {
        self.block(self.fetch_bytes(&format!("/api/sessions/{id}/files.zip"), &[], "the hub couldn't pack the files"))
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

    /// Where the hub is, as one string (a cache of its files is kept under it).
    pub fn origin(&self) -> String {
        match &self.options.target {
            Target::Local => "local".into(),
            Target::Link { base, .. } => base.trim_end_matches('/').to_string(),
            Target::Ssh { target, .. } => format!("ssh://{}{}", target.host, target.port.map(|p| format!(":{p}")).unwrap_or_default()),
        }
    }

    /// A file of the hub's computer, by its whole path (blocking).
    pub fn fetch_file(&self, path: &Path) -> anyhow::Result<Vec<u8>> {
        self.block(self.fetch_bytes("/api/fs/file", &[("path", path.display().to_string())], "the hub couldn't read that file"))
    }

    async fn fetch_bytes(&self, route: &str, query: &[(&str, String)], refused: &str) -> anyhow::Result<Vec<u8>> {
        let res = self.http.get(self.url(route)).query(query).bearer_auth(self.creds().token).timeout(Duration::from_secs(120)).send().await.map_err(describe)?;
        if !res.status().is_success() {
            let body = res.json::<serde_json::Value>().await.ok();
            anyhow::bail!(body.as_ref().and_then(|v| v.get("error")?.as_str().map(str::to_string)).unwrap_or_else(|| refused.into()));
        }
        Ok(res.bytes().await.map_err(describe)?.to_vec())
    }

    /// Put a file on the hub's computer, where its agents can read it; its path there (blocking).
    pub fn upload_file(&self, name: &str, bytes: Vec<u8>) -> anyhow::Result<PathBuf> {
        #[derive(serde::Deserialize)]
        struct Stored {
            path: PathBuf,
        }
        let stored: Stored = self.block(self.send(self.http.post(self.url("/api/fs/upload")).query(&[("name", name)]).body(bytes).timeout(Duration::from_secs(300))))?;
        Ok(stored.path)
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
        let url = format!("{}{route}{sep}token={}", ws_base(&creds.base), creds.token);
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

    /// Let go of the hub: no more reconnecting, and a forwarded port is closed. The hub itself
    /// carries on.
    pub fn close(&self) {
        self.closing.store(true, Ordering::SeqCst);
        for t in self.task.lock().drain(..) {
            t.abort();
        }
        *self.ask.lock() = None;
    }

    /// The desktop is quitting. Without `keep_running` the hub stops the chats and exits too
    /// (unless another desktop app uses it); this returns once it has, or after a few seconds.
    pub fn quit(&self, keep_running: bool) {
        self.close();
        // Another computer's hub is not this app's to stop.
        if keep_running || !self.is_local() {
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

/// Ask the hub at `url` (found nearby, see [`mothr_core::Nearby`]) to let this computer join.
pub async fn ask_to_join(url: &str, ask: &mothr_core::JoinAsk) -> anyhow::Result<mothr_core::JoinAnswer> {
    let http = reqwest::Client::builder().connect_timeout(Duration::from_secs(4)).timeout(Duration::from_secs(30)).build()?;
    let res = http.post(format!("{}/api/join", url.trim_end_matches('/'))).json(ask).send().await.map_err(describe)?;
    anyhow::ensure!(res.status().is_success(), "that computer's Mothr can't be joined ({}). Update Mothr there", res.status());
    res.json().await.map_err(describe)
}

/// How a request to join, made with [`ask_to_join`], is going.
pub async fn join_status(url: &str, ticket: &str) -> anyhow::Result<mothr_core::JoinAnswer> {
    let http = reqwest::Client::builder().connect_timeout(Duration::from_secs(4)).timeout(Duration::from_secs(15)).build()?;
    let res = http.get(format!("{}/api/join/{ticket}", url.trim_end_matches('/'))).send().await.map_err(describe)?;
    res.json().await.map_err(describe)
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
    let mut said_rejected = false;
    loop {
        let Some(client) = this.upgrade() else { return };
        if client.closing.load(Ordering::SeqCst) {
            return;
        }
        let mut rejected = false;
        let creds = client.creds();
        let desktop = if client.on_demand() { "&transcripts=on_demand" } else { "" };
        let url = format!("{}/api/ws?token={}&client=desktop{desktop}", ws_base(&creds.base), creds.token);
        let reason = match tokio::time::timeout(Duration::from_secs(10), socket::open(&url)).await {
            Ok(Ok((ws, heard))) => {
                backoff = Duration::from_millis(300);
                said_rejected = false;
                let (mut sink, mut stream) = ws.split();
                let (ask_tx, mut ask_rx) = mpsc::unbounded_channel::<String>();
                *client.ask.lock() = Some(ask_tx);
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
                    let next = tokio::select! {
                        next = socket::next_unless_silent(&mut stream, &heard, SILENCE_LIMIT) => next,
                        Some(ask) = ask_rx.recv() => {
                            let _ = sink.send(Message::text(ask)).await;
                            continue;
                        }
                    };
                    match next {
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
            Ok(Err(e)) if token_refused(&e) => {
                rejected = true;
                REJECTED.to_string()
            }
            Ok(Err(e)) => e.to_string(),
            Err(_) => "the background hub didn't answer".to_string(),
        };
        let Some(client) = this.upgrade() else { return };
        *client.ask.lock() = None;
        if client.closing.load(Ordering::SeqCst) {
            return;
        }
        // A link that was up, then lost, and now refused says so once more: it won't come back
        // by itself.
        if rejected && !said_rejected {
            said_rejected = true;
            was_lost = true;
            let _ = client.feed.send(Feed::Link(Link::Rejected));
        } else if !was_lost {
            was_lost = true;
            let _ = client.feed.send(Feed::Link(Link::Lost(reason.clone())));
        }
        tracing::info!("lost the link to the background hub: {reason}");
        tokio::time::sleep(backoff).await;
        backoff = (backoff * 2).min(Duration::from_secs(5));
        // Find the hub again; start one if it went away (it may have been asked to restart, or
        // crashed): the chats it had are ended, and can be resumed.
        match attach(&client.http, &client.options, &client.host, false).await {
            Ok(ep) => {
                *client.creds.write() = Creds { base: ep.base, token: ep.token };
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
        ServerMsg::Snapshot { data, on_demand, .. } => {
            let _ = client.feed.send(Feed::Snapshot(data, on_demand));
        }
        ServerMsg::Event { data } => {
            if let HubEvent::Settings { settings } = &*data {
                *client.settings.write() = (**settings).clone();
            }
            let _ = client.feed.send(Feed::Event(data));
        }
        ServerMsg::Transcript { session_id, state, entries, unloaded } => {
            let _ = client.feed.send(Feed::Transcript(Box::new(Page { session_id, state, entries, unloaded })));
        }
        ServerMsg::Ack { .. } => {}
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

#[cfg(test)]
mod tests {
    use super::*;
    use tokio_tungstenite::tungstenite::http::Response;

    fn refused(status: u16) -> WsError {
        WsError::Http(Box::new(Response::builder().status(status).body(None).expect("a response")))
    }

    #[test]
    fn a_hub_that_refuses_the_token_is_told_apart_from_one_that_is_gone() {
        assert!(token_refused(&refused(401)));
        assert!(token_refused(&refused(403)));
        assert!(!token_refused(&refused(502)));
        assert!(!token_refused(&WsError::ConnectionClosed));
    }
}
