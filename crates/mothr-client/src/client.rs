//! The connection to one paired hub: a live link that keeps a [`Store`] current, and requests.

use crate::changes::{Change, Readers};
use crate::http::{Answer, Body, Http, Query, SOON, network, route};
use crate::model::{ServerMsg, Store, Toast};
use crate::net::{self, Incoming, Job, Link, OpenError};
use crate::pages::PageRequest;
use crate::{ClientError, Pairing};
use futures::channel::{mpsc, oneshot};
use futures::future::{AbortHandle, abortable};
use futures::{FutureExt, StreamExt, pin_mut, select_biased};
use mothr_core::{
    AgentKind, AppCommand, ArtifactFormat, ChatFile, DirListing, Draft, DraftId, FileContent, FileHit, GitChanges, GitFile, Hello, JoinAnswer, JoinAsk, PastChat, ProjectHit, SessionId, Settings, WorktreeStatus,
};
use parking_lot::Mutex;
use reqwest::{Method, header};
use serde::de::DeserializeOwned;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;
use web_time::Instant;

/// The server pings every 20 s; hearing nothing for longer than this means the link is dead
/// (common when a phone switches networks).
const SILENCE_LIMIT: Duration = Duration::from_secs(50);
/// After this much silence the hub is asked for a sign of life: a page can't see its pings.
const QUIET: Duration = Duration::from_secs(25);
/// How long the hub has to answer when the app is back on screen and wants to know now.
const CHECK_LIMIT: Duration = Duration::from_secs(5);
/// An address with no route (Tailscale off on the phone) can otherwise hang for minutes.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
const FIRST_RETRY: Duration = Duration::from_millis(500);
const LAST_RETRY: Duration = Duration::from_secs(10);
/// For requests that move a file, or have the computer start an agent.
const LONG: Duration = Duration::from_secs(60);
const DOWNLOAD: Duration = Duration::from_secs(120);
const UPLOAD: Duration = Duration::from_secs(300);
/// Something the hub acknowledges without doing anything (it knows no such request).
const PING: &str = r#"{"id":0,"op":"ping"}"#;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConnectionState {
    Idle,
    Connecting,
    Connected,
    /// Lost the connection; retrying automatically.
    Reconnecting,
    /// The server rejected the pairing token. Re-pair to continue.
    Unauthorized,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConnectionInfo {
    pub state: ConnectionState,
    /// The desktop's address (without the token).
    pub server: String,
    /// The desktop's own name, once it has told us.
    pub computer: Option<String>,
    /// Why there is no connection.
    pub message: Option<String>,
    /// The first snapshot has arrived.
    pub loaded: bool,
    /// How many chats wait for the user.
    pub needs_you: usize,
}

/// A file from the hub.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Download {
    pub name: String,
    pub mime: String,
    pub bytes: Vec<u8>,
}

/// Server reply to a command.
#[derive(Debug, serde::Deserialize)]
struct Reply {
    ok: bool,
    #[serde(default)]
    session_id: Option<SessionId>,
    #[serde(default)]
    error: Option<String>,
}

impl Reply {
    fn result(self) -> Result<Option<SessionId>, ClientError> {
        if self.ok { Ok(self.session_id) } else { Err(ClientError::Rejected { reason: self.error.unwrap_or_else(|| "Mothr refused that".into()) }) }
    }
}

/// What to send on the live link, and the commands sent there that wait for their ack.
struct Outbox {
    tx: mpsc::UnboundedSender<String>,
    last_id: u64,
    waiting: HashMap<u64, oneshot::Sender<Reply>>,
}

impl Outbox {
    fn ask(&self, page: PageRequest) {
        // Its ack carries nothing the page itself doesn't.
        let _ = self.tx.unbounded_send(serde_json::json!({ "id": 0, "op": "transcript", "session_id": page.session_id, "before": page.before }).to_string());
    }
}

struct Task {
    abort: AbortHandle,
    wake: async_channel::Sender<()>,
}

struct State {
    store: Store,
    conn: ConnectionState,
    message: Option<String>,
    /// Goes up when the link is given up, so a task that hasn't noticed yet changes nothing more.
    run: u64,
    task: Option<Task>,
    outbox: Option<Outbox>,
    /// Drafts deleted from here, for undo.
    deleted_drafts: Vec<Draft>,
}

impl State {
    /// Ask for the newest page of the chats on screen, if they need one.
    fn ask_pages(&mut self) {
        if let Some(outbox) = &self.outbox {
            self.store.next_requests().into_iter().for_each(|page| outbox.ask(page));
        }
    }

    fn offline(&mut self) {
        // The commands waiting there learn it by this too.
        self.outbox = None;
        self.store.disconnected();
    }
}

struct Shared {
    state: Mutex<State>,
    readers: Readers,
}

impl Shared {
    /// Change the state for the link `run`, unless that was given up.
    fn during<R>(&self, run: u64, f: impl FnOnce(&mut State) -> R) -> Option<R> {
        let mut state = self.state.lock();
        (state.run == run).then(|| f(&mut state))
    }

    fn set_conn(&self, run: u64, conn: ConnectionState, message: Option<String>) {
        let changed = self.during(run, |st| {
            let changed = (st.conn, &st.message) != (conn, &message);
            (st.conn, st.message) = (conn, message);
            changed
        });
        if changed == Some(true) {
            self.readers.tell(Change::Connection);
        }
    }
}

struct Inner {
    pairing: Pairing,
    http: Http,
    shared: Arc<Shared>,
}

impl Drop for Inner {
    fn drop(&mut self) {
        if let Some(task) = self.shared.state.lock().task.take() {
            task.abort.abort();
        }
    }
}

/// A connection to one paired hub. Clones are the same connection, which ends with the last.
///
/// Requests start at once and are answered by an [`Answer`], a future any executor can wait for.
#[derive(Clone)]
pub struct Client(Arc<Inner>);

impl Client {
    /// Create a client from the pairing link the desktop shows (`https://…/?token=…`).
    /// Doesn't touch the network; call [`Client::connect`].
    ///
    /// In a browser the link may have no token: the page's own hub knows the browser by the
    /// cookie it gave when it was paired, which a page can't read (see [`Client::of_page`]).
    pub fn new(link: &str) -> Result<Self, ClientError> {
        let pairing = if cfg!(target_family = "wasm") { Pairing::address(link) } else { Pairing::parse(link) };
        let pairing = pairing.map_err(|reason| ClientError::InvalidLink { reason })?;
        let state = State { store: Store::default(), conn: ConnectionState::Idle, message: None, run: 0, task: None, outbox: None, deleted_drafts: vec![] };
        Ok(Self(Arc::new(Inner { http: Http::new(&pairing)?, pairing, shared: Arc::new(Shared { state: Mutex::new(state), readers: Readers::default() }) })))
    }

    /// The client of the hub that served this page.
    #[cfg(target_family = "wasm")]
    pub fn of_page() -> Result<Self, ClientError> {
        let location = web_sys::window().map(|w| w.location());
        let address = location.and_then(|l| Some(format!("{}/{}", l.origin().ok()?, l.search().ok()?)));
        Self::new(&address.ok_or_else(|| ClientError::InvalidLink { reason: "This page has no address".into() })?)
    }

    /// The normalized pairing link (save it to reconnect later).
    pub fn link(&self) -> String {
        self.0.pairing.link()
    }

    /// The desktop's address, without the token.
    pub fn server(&self) -> String {
        self.0.pairing.base.clone()
    }

    // ------------------------------------------------------------------------------ the link

    /// Open the live connection. Reconnects automatically until [`Client::disconnect`].
    pub fn connect(&self) {
        let (wake, woken) = async_channel::bounded(1);
        let mut state = self.0.shared.state.lock();
        if state.task.is_some() {
            return;
        }
        state.run += 1;
        let live = Live { run: state.run, pairing: self.0.pairing.clone(), http: self.0.http.clone(), shared: self.0.shared.clone(), woken };
        let (task, abort) = abortable(live.keep());
        state.task = Some(Task { abort, wake });
        drop(state);
        net::spawn(task.map(|_| ()));
    }

    pub fn disconnect(&self) {
        let mut state = self.0.shared.state.lock();
        if let Some(task) = state.task.take() {
            task.abort.abort();
        }
        state.run += 1;
        state.offline();
        (state.conn, state.message) = (ConnectionState::Idle, None);
        drop(state);
        self.0.shared.readers.tell(Change::Connection);
    }

    /// The app is on screen again, or the device has a network again: try now instead of waiting
    /// for the next attempt, and see whether a link that seems fine still carries anything.
    /// Does nothing after [`Client::disconnect`].
    pub fn reconnect_now(&self) {
        if let Some(task) = &self.0.shared.state.lock().task {
            // Full: it is about to look already.
            let _ = task.wake.try_send(());
        }
    }

    pub fn connection(&self) -> ConnectionInfo {
        let st = self.0.shared.state.lock();
        ConnectionInfo {
            state: st.conn,
            server: self.server(),
            computer: st.store.computer.clone(),
            message: st.message.clone(),
            loaded: st.store.loaded,
            needs_you: st.store.needs_you_count(),
        }
    }

    // ----------------------------------------------------------------------------- the store

    /// Read the store, or copy it (`client.with(Store::clone)`). It is locked meanwhile: keep it
    /// short, and don't use the client in `f`.
    pub fn with<R>(&self, f: impl FnOnce(&Store) -> R) -> R {
        f(&self.0.shared.state.lock().store)
    }

    /// Change the store here, ahead of what the hub will say. Nobody is told of it: whoever calls
    /// this knows. The rules of [`Client::with`] apply.
    pub fn update<R>(&self, f: impl FnOnce(&mut Store) -> R) -> R {
        f(&mut self.0.shared.state.lock().store)
    }

    /// What changes from now on. Every call is a listener of its own, until its receiver is
    /// dropped.
    pub fn changes(&self) -> async_channel::Receiver<Change> {
        self.0.shared.readers.add()
    }

    /// Notices from the hub that nobody has taken yet.
    pub fn take_toasts(&self) -> Vec<Toast> {
        self.update(|s| std::mem::take(&mut s.toasts))
    }

    /// The chat on screen: its transcript is fetched, and again after a reconnect.
    pub fn open_chat(&self, id: SessionId) {
        self.open_chats(vec![id]);
    }

    /// [`Client::open_chat`] for several side by side; none when only the chat list shows.
    pub fn open_chats(&self, ids: Vec<SessionId>) {
        let mut st = self.0.shared.state.lock();
        st.store.open(ids);
        st.ask_pages();
    }

    /// Fetch the messages before those held of a chat, a page at a time, while
    /// [`Store::has_earlier`]. Harmless to call again while one is on its way.
    pub fn load_earlier(&self, id: SessionId) {
        let mut st = self.0.shared.state.lock();
        let st = &mut *st;
        if let Some(outbox) = &st.outbox
            && let Some(page) = st.store.earlier_request(id)
        {
            outbox.ask(page);
        }
    }

    // ------------------------------------------------------------------------------ requests

    fn ask<T: Send + 'static, F: Future<Output = Result<T, ClientError>> + Job + 'static>(&self, work: impl FnOnce(Http) -> F) -> Answer<T> {
        Answer::run(work(self.0.http.clone()))
    }

    /// Execute a command. A command that makes a chat answers with its id.
    pub fn command(&self, command: AppCommand) -> Answer<Option<SessionId>> {
        // Keys must reach the shell in the order they were typed, which separate requests don't
        // promise.
        if matches!(command, AppCommand::TerminalInput { .. } | AppCommand::TerminalResize { .. })
            && let Some(outbox) = &mut self.0.shared.state.lock().outbox
        {
            outbox.last_id += 1;
            let (tx, reply) = oneshot::channel();
            outbox.waiting.insert(outbox.last_id, tx);
            let _ = outbox.tx.unbounded_send(serde_json::json!({ "id": outbox.last_id, "command": command }).to_string());
            return Answer::run(async move { reply.await.map_err(|_| network("The connection to Mothr was lost"))?.result() });
        }
        self.ask(|http| async move {
            let body = serde_json::to_value(command).map_err(|e| ClientError::Invalid { reason: e.to_string() })?;
            http.json::<Reply>(Method::POST, "/api/command", &[], Body::Json(body), SOON).await?.result()
        })
    }

    /// GET a JSON route of the hub.
    pub fn get<T: DeserializeOwned + Send + 'static>(&self, route: impl Into<String>, query: Vec<(&'static str, String)>) -> Answer<T> {
        self.get_within(route, query, SOON)
    }

    fn get_within<T: DeserializeOwned + Send + 'static>(&self, route: impl Into<String>, query: Query, limit: Duration) -> Answer<T> {
        let route = route.into();
        self.ask(|http| async move { http.json(Method::GET, &route, &query, Body::None, limit).await })
    }

    /// POST JSON to a route of the hub.
    pub fn post<T: DeserializeOwned + Send + 'static>(&self, route: impl Into<String>, body: serde_json::Value) -> Answer<T> {
        let route = route.into();
        self.ask(|http| async move { http.json(Method::POST, &route, &[], Body::Json(body), LONG).await })
    }

    /// GET a file: its bytes, and its type and name when the hub says them.
    pub fn bytes(&self, route: impl Into<String>, query: Vec<(&'static str, String)>) -> Answer<(Vec<u8>, Option<String>, Option<String>)> {
        let route = route.into();
        self.ask(|http| async move { fetch(&http, &route, &query).await })
    }

    /// Put a file on the computer, where its agents can read it; its path there, for
    /// [`mothr_core::Attachment`].
    pub fn upload(&self, name: String, bytes: Vec<u8>) -> Answer<PathBuf> {
        #[derive(serde::Deserialize)]
        struct Stored {
            path: PathBuf,
        }
        self.ask(|http| async move { Ok(http.json::<Stored>(Method::POST, "/api/fs/upload", &[("name", name)], Body::Bytes(bytes), UPLOAD).await?.path) })
    }

    // -------------------------------------------------------------------- projects and files

    /// The projects that best match `query`.
    pub fn search_projects(&self, query: &str) -> Answer<Vec<ProjectHit>> {
        self.find_projects(query, 30)
    }

    /// Every indexed project matching `query` (all of them, best first, when it's empty), up to
    /// `limit`.
    pub fn find_projects(&self, query: &str, limit: usize) -> Answer<Vec<ProjectHit>> {
        self.get("/api/projects", vec![("q", query.into()), ("limit", limit.to_string())])
    }

    /// One folder of a project (`dir` relative to the project, `""` for its root).
    pub fn list_dir(&self, project: &Path, dir: &str) -> Answer<DirListing> {
        self.get("/api/projects/files", vec![("project", text(project)), ("path", dir.into())])
    }

    /// One file of a project (`path` relative to the project).
    pub fn read_file(&self, project: &Path, path: &str) -> Answer<FileContent> {
        self.get("/api/projects/file", vec![("project", text(project)), ("path", path.into())])
    }

    /// Fuzzy-find files of a project by name or path.
    pub fn find_files(&self, project: &Path, query: &str) -> Answer<Vec<FileHit>> {
        if query.trim().is_empty() {
            return Answer::ready(Ok(vec![]));
        }
        self.get("/api/projects/find", vec![("project", text(project)), ("q", query.into()), ("limit", "40".into())])
    }

    /// Any file of the computer, by its whole path.
    pub fn fetch_file(&self, path: &Path) -> Answer<Vec<u8>> {
        let query = [("path", text(path))];
        self.ask(|http| async move { Ok(fetch(&http, "/api/fs/file", &query).await?.0) })
    }

    /// A picture in a chat (PNG, JPEG, GIF or WebP), by the name [`crate::stored_image`] gives it.
    pub fn image(&self, name: &str) -> Answer<Vec<u8>> {
        let route = route(&["api", "images", name]);
        self.ask(|http| async move {
            match fetch(&http, &route, &[]).await {
                // It says nothing with a 404.
                Err(ClientError::Rejected { .. }) => Err(ClientError::Rejected { reason: "That image is no longer on the computer".into() }),
                other => Ok(other?.0),
            }
        })
    }

    /// What the agent made in a chat: the file itself (`format` None, `version` None for the
    /// newest), an earlier state of it (`version` from 1), or an export of it.
    pub fn artifact(&self, session: SessionId, entry: &str, format: Option<ArtifactFormat>, version: Option<usize>) -> Answer<Download> {
        let mut query = vec![("download", "true".to_string())];
        query.extend(format.map(|f| ("format", f.id().to_string())));
        query.extend(version.map(|v| ("version", v.to_string())));
        self.download(route(&["api", "sessions", &session.to_string(), "artifacts", entry]), query, "artifact")
    }

    /// Where the computer serves that file to look at, for a page on the same site.
    pub fn artifact_route(session: SessionId, entry: &str) -> String {
        route(&["api", "sessions", &session.to_string(), "artifacts", entry])
    }

    /// A design made as Mothr design files, as one self-contained web page.
    pub fn design_page(&self, session: SessionId) -> Answer<Download> {
        self.download(Self::design_route(session), vec![], "design.html")
    }

    pub fn design_route(session: SessionId) -> String {
        format!("/api/sessions/{session}/design")
    }

    fn download(&self, route: String, query: Query, unnamed: &'static str) -> Answer<Download> {
        self.ask(|http| async move {
            let (bytes, mime, name) = fetch(&http, &route, &query).await?;
            Ok(Download { name: name.unwrap_or_else(|| unnamed.into()), mime: mime.unwrap_or_else(|| "application/octet-stream".into()), bytes })
        })
    }

    // ----------------------------------------------------------------------- a chat's checkout

    /// The files that changed in the chat's checkout, read from git on the computer (what a
    /// script or formatter did too, not only the agent's edit tool): the chat's own worktree
    /// against where its branch started, else the checkout against its last commit.
    /// `uncommitted`: only what a commit would take, even in a worktree. `patches`: each file with
    /// its patch, else only the counts ([`Client::chat_change_patch`] has one).
    pub fn changes_of(&self, id: SessionId, uncommitted: bool, patches: bool) -> Answer<GitChanges> {
        let asked = [("uncommitted", uncommitted), ("patches", patches)].into_iter().filter(|(_, on)| *on);
        self.get_within(format!("/api/sessions/{id}/changes"), asked.map(|(name, _)| (name, "true".into())).collect(), LONG)
    }

    /// [`Client::changes_of`]: everything that changed, without patches.
    pub fn chat_changes(&self, id: SessionId) -> Answer<GitChanges> {
        self.changes_of(id, false, false)
    }

    /// [`Client::changes_of`]: what a commit would take, without patches.
    pub fn chat_uncommitted(&self, id: SessionId) -> Answer<GitChanges> {
        self.changes_of(id, true, false)
    }

    /// One changed file of the chat's checkout with its patch.
    pub fn chat_change_patch(&self, id: SessionId, path: &str) -> Answer<GitFile> {
        let query = [("path", path.to_string())];
        self.ask(|http| async move {
            let changes: GitChanges = http.json(Method::GET, &format!("/api/sessions/{id}/changes"), &query, Body::None, SOON).await?;
            changes.files.into_iter().next().ok_or_else(|| ClientError::Rejected { reason: "That file has no changes any more".into() })
        })
    }

    /// Every file a chat and its subagents made for the user.
    pub fn chat_files(&self, id: SessionId) -> Answer<Vec<ChatFile>> {
        self.get(format!("/api/sessions/{id}/files"), vec![])
    }

    /// All of them in one zip.
    pub fn chat_files_zip(&self, id: SessionId) -> Answer<Download> {
        self.download(format!("/api/sessions/{id}/files.zip"), vec![], "files.zip")
    }

    /// What removing the chat's worktree would lose ([`WorktreeStatus::describe`]).
    pub fn worktree_status(&self, id: SessionId) -> Answer<WorktreeStatus> {
        self.get(format!("/api/sessions/{id}/worktree"), vec![])
    }

    // ------------------------------------------------------------------------------- drafts

    /// Save a draft as it is now; the store has it at once. An empty one is deleted.
    pub fn save_draft(&self, mut draft: Draft) -> Answer<Option<SessionId>> {
        draft.updated_at = chrono::Utc::now();
        let command = if draft.is_empty() { AppCommand::DeleteDraft { id: draft.id } } else { AppCommand::SaveDraft { draft: draft.clone() } };
        self.update(|s| s.put_draft(draft));
        self.0.shared.readers.tell(Change::Other);
        self.command(command)
    }

    /// Delete a draft; [`Client::undo_delete_draft`] brings it back.
    pub fn delete_draft(&self, id: DraftId) -> Answer<Option<SessionId>> {
        let mut state = self.0.shared.state.lock();
        let st = &mut *state;
        if let Some(i) = st.store.drafts.iter().position(|d| d.id == id) {
            st.deleted_drafts.retain(|d| d.id != id);
            st.deleted_drafts.push(st.store.drafts.remove(i));
            // Undo is for the last few, not forever.
            let len = st.deleted_drafts.len();
            st.deleted_drafts.drain(..len.saturating_sub(8));
        }
        drop(state);
        self.0.shared.readers.tell(Change::Other);
        self.command(AppCommand::DeleteDraft { id })
    }

    /// Bring back a draft deleted from here.
    pub fn undo_delete_draft(&self, id: DraftId) -> Answer<Option<SessionId>> {
        let mut state = self.0.shared.state.lock();
        let Some(i) = state.deleted_drafts.iter().position(|d| d.id == id) else {
            return Answer::ready(Err(ClientError::Invalid { reason: "That draft can't be brought back any more".into() }));
        };
        let draft = state.deleted_drafts.remove(i);
        state.store.put_draft(draft.clone());
        drop(state);
        self.0.shared.readers.tell(Change::Other);
        self.command(AppCommand::SaveDraft { draft })
    }

    // ----------------------------------------------------------------------------- the rest

    /// The conversations `agent` keeps on its own, newest first; [`AppCommand::ResumePast`] picks
    /// one up. The computer may have to start the agent to ask it.
    pub fn past_chats(&self, agent: AgentKind) -> Answer<Vec<PastChat>> {
        self.get_within("/api/past_chats", vec![("agent", agent.id().into())], LONG)
    }

    /// The desktop's settings, as they are now: they aren't in the store, and changes to them
    /// aren't told. They hold the pairing token, so don't show or keep them.
    pub fn settings(&self) -> Answer<Settings> {
        self.get("/api/settings", vec![])
    }
}

fn text(path: &Path) -> String {
    path.display().to_string()
}

async fn fetch(http: &Http, route: &str, query: &[(&'static str, String)]) -> Result<(Vec<u8>, Option<String>, Option<String>), ClientError> {
    let res = http.send(Method::GET, route, query, Body::None, DOWNLOAD).await?;
    let said = |name| res.headers().get(name).and_then(|v| v.to_str().ok()).map(str::to_string);
    let mime = said(header::CONTENT_TYPE);
    let name = said(header::CONTENT_DISPOSITION).and_then(|v| Some(v.split_once("filename=\"")?.1.split_once('"')?.0.to_string()));
    let bytes = res.bytes().await.map_err(crate::http::describe)?;
    Ok((bytes.to_vec(), mime, name))
}

// ---------------------------------------------------------------------------------------------
// Joining without a link

/// Who runs a hub at `url` (`http://host:port`), if one does and other computers may ask it.
pub fn hello(url: &str) -> Answer<Hello> {
    without_token(url, |http| async move { http.json(Method::GET, "/api/hello", &[], Body::None, SOON).await })
}

/// Ask the hub at `url` to let this device in. Approved, its token and `url` make a [`Pairing`].
pub fn ask_to_join(url: &str, ask: &JoinAsk) -> Answer<JoinAnswer> {
    let ask = serde_json::to_value(ask).unwrap_or_default();
    without_token(url, |http| async move { http.json(Method::POST, "/api/join", &[], Body::Json(ask), LONG).await })
}

/// How a request made with [`ask_to_join`] is going. Ask again while it is waiting.
pub fn join_status(url: &str, ticket: &str) -> Answer<JoinAnswer> {
    let route = route(&["api", "join", ticket]);
    without_token(url, |http| async move { http.json(Method::GET, &route, &[], Body::None, SOON).await })
}

fn without_token<T: Send + 'static, F: Future<Output = Result<T, ClientError>> + Job + 'static>(url: &str, work: impl FnOnce(Http) -> F) -> Answer<T> {
    let http = Pairing::address(url).map_err(|reason| ClientError::InvalidLink { reason }).and_then(|p| Http::new(&Pairing { token: String::new(), ..p }));
    match http {
        Ok(http) => Answer::run(work(http)),
        Err(e) => Answer::ready(Err(e)),
    }
}

// ---------------------------------------------------------------------------------------------
// The live link

/// The task that keeps the link up.
struct Live {
    run: u64,
    pairing: Pairing,
    http: Http,
    shared: Arc<Shared>,
    /// The app wants to know now (see [`Client::reconnect_now`]).
    woken: async_channel::Receiver<()>,
}

impl Live {
    async fn keep(self) {
        let mut retry = FIRST_RETRY;
        // Retries keep the last message up, so the reason stays readable between attempts.
        self.shared.set_conn(self.run, ConnectionState::Connecting, None);
        loop {
            let reason = match self.open().await {
                Ok(link) => {
                    retry = FIRST_RETRY;
                    let reason = self.listen(link).await;
                    self.shared.during(self.run, State::offline);
                    reason
                }
                Err(OpenError::Unauthorized) => {
                    self.shared.during(self.run, |st| st.task = None);
                    self.shared.set_conn(self.run, ConnectionState::Unauthorized, Some(ClientError::Unauthorized.to_string()));
                    return;
                }
                Err(OpenError::Unreachable) => self.unreachable().to_string(),
                Err(OpenError::Other(reason)) => reason,
            };
            self.shared.set_conn(self.run, ConnectionState::Reconnecting, Some(reason));
            let woken = select_biased! {
                _ = self.woken().fuse() => true,
                _ = net::sleep(retry).fuse() => false,
            };
            retry = if woken { FIRST_RETRY } else { (retry * 2).min(LAST_RETRY) };
        }
    }

    async fn woken(&self) {
        if self.woken.recv().await.is_err() {
            // The client is gone and this task about to be: there is nothing to hurry for.
            futures::future::pending::<()>().await;
        }
    }

    async fn open(&self) -> Result<Link, OpenError> {
        let url = self.pairing.ws_url();
        loop {
            let open = Link::open(&url, async || self.why().await).fuse();
            pin_mut!(open);
            return select_biased! {
                link = open => link,
                // The network this attempt was made on may be gone.
                _ = self.woken().fuse() => continue,
                _ = net::sleep(CONNECT_TIMEOUT).fuse() => Err(OpenError::Unreachable),
            };
        }
    }

    /// What is wrong when a WebSocket didn't open and nobody said why: ask for something small.
    async fn why(&self) -> OpenError {
        let nothing = format!("/api/sessions/{}", SessionId::nil());
        match self.http.send(Method::GET, &nothing, &[], Body::None, CONNECT_TIMEOUT).await {
            Err(ClientError::Unauthorized) => OpenError::Unauthorized,
            Err(ClientError::Network { .. }) => OpenError::Unreachable,
            _ => OpenError::Other("Mothr answers, but something on the way blocks the live connection".into()),
        }
    }

    fn unreachable(&self) -> &'static str {
        // What fits the kind of address is advice for a phone.
        if cfg!(target_family = "wasm") { "Can't reach Mothr. Is the desktop app running with Remote on?" } else { self.pairing.unreachable_message() }
    }

    /// Take in what the hub says until the link is gone; why it is.
    async fn listen(&self, mut link: Link) -> String {
        enum Step {
            In(Incoming),
            Out(String),
            Woken,
            Quiet,
        }
        let (tx, mut out) = mpsc::unbounded();
        if self.shared.during(self.run, |st| st.outbox = Some(Outbox { tx, last_id: 0, waiting: HashMap::new() })).is_none() {
            return String::new();
        }
        self.shared.set_conn(self.run, ConnectionState::Connected, None);
        // Asked for a sign of life then, and how long that may take.
        let mut asked: Option<(Instant, Duration)> = None;
        loop {
            if asked.is_some_and(|(at, _)| link.heard() > at) {
                asked = None;
            }
            let until = asked.map_or(link.heard() + QUIET, |(at, limit)| at + limit);
            let step = select_biased! {
                incoming = link.next().fuse() => Step::In(incoming),
                text = out.select_next_some() => Step::Out(text),
                _ = self.woken().fuse() => Step::Woken,
                _ = net::sleep(until.saturating_duration_since(Instant::now())).fuse() => Step::Quiet,
            };
            let ask = match step {
                Step::In(Incoming::Message(text)) => {
                    self.take_in(&text);
                    continue;
                }
                Step::In(Incoming::Closed(reason)) => return reason,
                Step::Out(text) => {
                    if let Err(reason) = link.send(text).await {
                        return reason;
                    }
                    continue;
                }
                Step::Woken => CHECK_LIMIT,
                // A part of a large message came in meanwhile, or a ping.
                Step::Quiet if link.heard() + QUIET > Instant::now() && asked.is_none_or(|(at, _)| link.heard() > at) => continue,
                Step::Quiet if asked.is_some() => return "No response from Mothr".into(),
                Step::Quiet => SILENCE_LIMIT - QUIET,
            };
            asked = Some((Instant::now(), ask));
            if let Err(reason) = link.send(PING.into()).await {
                return reason;
            }
        }
    }

    fn take_in(&self, text: &str) {
        let msg = match serde_json::from_str::<ServerMsg>(text) {
            Ok(msg) => msg,
            Err(e) => {
                tracing::debug!("ignoring server message: {e}");
                return;
            }
        };
        let change = self.shared.during(self.run, |st| {
            if let ServerMsg::Ack { id: Some(id), ok, session_id, error } = &msg
                && let Some(waiting) = st.outbox.as_mut().and_then(|o| o.waiting.remove(id))
            {
                let _ = waiting.send(Reply { ok: *ok, session_id: *session_id, error: error.clone() });
            }
            let change = st.store.apply_msg(msg);
            // The chats on screen need their transcripts again after a snapshot or a cut.
            st.ask_pages();
            change
        });
        if let Some(change) = change.flatten() {
            self.shared.readers.tell(change);
        }
    }
}

#[cfg(all(test, not(target_family = "wasm")))]
mod tests {
    use super::*;
    use futures::SinkExt;
    use mothr_core::HubSnapshot;
    use tokio::net::{TcpListener, TcpStream};
    use tokio_tungstenite::WebSocketStream;
    use tokio_tungstenite::tungstenite::Message;

    async fn accept(listener: &TcpListener) -> WebSocketStream<TcpStream> {
        let (tcp, _) = listener.accept().await.unwrap();
        let mut ws = tokio_tungstenite::accept_async(tcp).await.unwrap();
        let snapshot = serde_json::json!({ "type": "snapshot", "data": HubSnapshot::default(), "on_demand": true });
        ws.send(Message::text(snapshot.to_string())).await.unwrap();
        ws
    }

    async fn until(changes: &async_channel::Receiver<Change>, client: &Client, state: ConnectionState) {
        while client.connection().state != state {
            tokio::time::timeout(Duration::from_secs(15), changes.recv()).await.expect("in time").unwrap();
        }
    }

    /// A phone that slept holds a link the hub gave up long ago, and nothing says so.
    #[tokio::test]
    async fn coming_back_to_a_dead_link_connects_again() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let client = Client::new(&format!("http://{}/?token=t", listener.local_addr().unwrap())).unwrap();
        let changes = client.changes();
        client.connect();
        // This end stays open and never answers.
        let _dead = accept(&listener).await;
        while !client.connection().loaded {
            changes.recv().await.unwrap();
        }
        let started = Instant::now();
        client.reconnect_now();
        until(&changes, &client, ConnectionState::Reconnecting).await;
        assert!(started.elapsed() >= CHECK_LIMIT && started.elapsed() < CHECK_LIMIT * 2, "{:?}", started.elapsed());
        assert_eq!(client.connection().message.as_deref(), Some("No response from Mothr"));

        // One that answers is kept.
        let mut alive = accept(&listener).await;
        until(&changes, &client, ConnectionState::Connected).await;
        // Its snapshot is an answer too.
        tokio::time::sleep(Duration::from_millis(200)).await;
        client.reconnect_now();
        let asked = alive.next().await.unwrap().unwrap();
        assert_eq!(asked.to_text().unwrap(), PING);
        alive.send(Message::text(r#"{"type":"ack","id":0,"ok":false,"error":"expected {\"id\", \"command\"}"}"#)).await.unwrap();
        tokio::time::sleep(CHECK_LIMIT + Duration::from_secs(1)).await;
        assert_eq!(client.connection().state, ConnectionState::Connected);
    }

    /// Between attempts the wait grows; the app coming back doesn't sit it out.
    #[tokio::test]
    async fn coming_back_skips_the_wait_for_the_next_attempt() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        drop(listener);
        let client = Client::new(&format!("http://{address}/?token=t")).unwrap();
        let changes = client.changes();
        client.connect();
        // Failed at 0, 0.5, 1.5 and 3.5 s: the next one is at 7.5.
        tokio::time::sleep(Duration::from_secs(4)).await;
        assert_eq!(client.connection().state, ConnectionState::Reconnecting);
        let listener = TcpListener::bind(address).await.unwrap();
        client.reconnect_now();
        let _ws = tokio::time::timeout(Duration::from_secs(1), accept(&listener)).await.expect("at once");
        until(&changes, &client, ConnectionState::Connected).await;
    }
}
