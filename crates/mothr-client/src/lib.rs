//! Remote client for a running Mothr desktop.
//!
//! The mobile app (Kotlin Multiplatform, `apps/mobile`) uses this crate through UniFFI, so the
//! phone runs the exact same session model and reducer ([`mothr_core::SessionState::apply`]) as
//! the desktop app and the web client. The desktop's remote server (`mothr-remote`) streams a
//! snapshot plus [`mothr_core::HubEvent`]s over a WebSocket; commands go over HTTP.
//!
//! The Kotlin side pulls flat view records ([`ChatGroup`], [`ChatDetail`], …) and waits for
//! changes with [`MothrClient::wait_for_change`], which maps naturally onto a coroutine `Flow`.

uniffi::setup_scaffolding!();

mod update;
pub use update::{AppUpdate, check_app_update, download_app_update};

mod changes;
pub mod local;
pub mod model;
pub mod pages;
mod pairing;
mod pr;
mod socket;
pub mod ssh;
mod views;

pub use changes::*;
pub use pairing::Pairing;
pub use pr::*;
pub use views::*;

use futures::{SinkExt, StreamExt};
use model::{PageRequest, ServerMsg, Store};
use mothr_core::{AgentKind, AppCommand, PermissionMode, SessionCommand, SessionId, SessionKind};
use parking_lot::Mutex;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::{mpsc, watch};
use tokio_tungstenite::tungstenite::{self, Message};

#[derive(Debug, Clone, PartialEq, thiserror::Error, uniffi::Error)]
pub enum ClientError {
    /// The pairing link can't be used.
    #[error("{reason}")]
    InvalidLink { reason: String },
    /// The desktop couldn't be reached.
    #[error("{reason}")]
    Network { reason: String },
    /// The desktop refused the command (e.g. the agent isn't installed).
    #[error("{reason}")]
    Rejected { reason: String },
    /// The pairing token was rejected.
    #[error("This phone isn't paired anymore. Pair again from Mothr → Settings → Remote.")]
    Unauthorized,
    /// A bad argument from the app (unknown id, empty prompt …).
    #[error("{reason}")]
    Invalid { reason: String },
}

fn invalid(message: impl Into<String>) -> ClientError {
    ClientError::Invalid { reason: message.into() }
}

/// The slides of a deck's Markdown (a line holding only `---` starts the next one).
#[uniffi::export]
pub fn split_slides(markdown: String) -> Vec<SlideView> {
    mothr_core::split_deck(&markdown).1.into_iter().map(|s| SlideView { markdown: s.markdown, notes: s.notes }).collect()
}

/// Server reply to `/api/command`.
#[derive(Debug, serde::Deserialize)]
struct CommandReply {
    ok: bool,
    #[serde(default)]
    session_id: Option<SessionId>,
    #[serde(default)]
    error: Option<String>,
}

struct Conn {
    state: ConnectionState,
    message: Option<String>,
}

struct Shared {
    store: Mutex<Store>,
    conn: Mutex<Conn>,
    /// Bumped on every change; the UI waits on it.
    rev: watch::Sender<u64>,
    /// Requests to send on the live connection, while there is one.
    outbox: Mutex<Option<mpsc::UnboundedSender<String>>>,
    /// Drafts deleted from here, for undo.
    deleted_drafts: Mutex<Vec<mothr_core::Draft>>,
}

impl Shared {
    fn bump(&self) {
        self.rev.send_modify(|r| *r += 1);
    }
    fn set_conn(&self, state: ConnectionState, message: Option<String>) {
        {
            let mut c = self.conn.lock();
            c.state = state;
            c.message = message;
        }
        self.bump();
    }
    /// Ask the desktop for the transcript page `next` wants, if any and while connected.
    fn request_page(&self, next: impl FnOnce(&mut Store) -> Option<PageRequest>) {
        let outbox = self.outbox.lock();
        let Some(outbox) = outbox.as_ref() else { return };
        if let Some(page) = next(&mut self.store.lock()) {
            // Its ack carries nothing the page itself doesn't.
            let _ = outbox.send(serde_json::json!({ "id": 0, "op": "transcript", "session_id": page.session_id, "before": page.before }).to_string());
        }
    }
    fn offline(&self) {
        *self.outbox.lock() = None;
        self.store.lock().disconnected();
    }
}

/// A connection to one paired Mothr desktop.
#[derive(uniffi::Object)]
pub struct MothrClient {
    pairing: Pairing,
    rt: tokio::runtime::Runtime,
    http: reqwest::Client,
    shared: Arc<Shared>,
    task: Mutex<Option<tokio::task::JoinHandle<()>>>,
}

impl Drop for MothrClient {
    fn drop(&mut self) {
        if let Some(t) = self.task.lock().take() {
            t.abort();
        }
    }
}

#[uniffi::export]
impl MothrClient {
    /// Create a client from the pairing link the desktop shows (`https://…/?token=…`).
    /// Doesn't touch the network; call [`MothrClient::connect`].
    #[uniffi::constructor]
    pub fn new(link: String) -> Result<Arc<Self>, ClientError> {
        let pairing = Pairing::parse(&link).map_err(|reason| ClientError::InvalidLink { reason })?;
        let _ = rustls::crypto::ring::default_provider().install_default();
        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .thread_name("mothr-client")
            .enable_all()
            .build()
            .map_err(|e| ClientError::Network { reason: e.to_string() })?;
        let http = reqwest::Client::builder()
            .timeout(Duration::from_secs(20))
            .connect_timeout(Duration::from_secs(8))
            .build()
            .map_err(|e| ClientError::Network { reason: e.to_string() })?;
        let (rev, _) = watch::channel(0);
        Ok(Arc::new(Self {
            pairing,
            rt,
            http,
            shared: Arc::new(Shared {
                store: Mutex::new(Store::default()),
                conn: Mutex::new(Conn { state: ConnectionState::Idle, message: None }),
                rev,
                outbox: Mutex::new(None),
                deleted_drafts: Mutex::new(vec![]),
            }),
            task: Mutex::new(None),
        }))
    }

    /// The normalized pairing link (save it to reconnect later).
    pub fn link(&self) -> String {
        self.pairing.link()
    }

    /// The desktop's address, without the token.
    pub fn server(&self) -> String {
        self.pairing.base.clone()
    }

    /// Open the live connection. Reconnects automatically until [`MothrClient::disconnect`].
    pub fn connect(&self) {
        let mut task = self.task.lock();
        if task.as_ref().is_some_and(|t| !t.is_finished()) {
            return;
        }
        let url = self.pairing.ws_url();
        let shared = self.shared.clone();
        let unreachable = self.pairing.unreachable_message();
        *task = Some(self.rt.spawn(run_socket(url, unreachable, shared)));
    }

    pub fn disconnect(&self) {
        if let Some(t) = self.task.lock().take() {
            t.abort();
        }
        self.shared.offline();
        self.shared.set_conn(ConnectionState::Idle, None);
    }

    pub fn connection(&self) -> ConnectionInfo {
        let c = self.shared.conn.lock();
        let store = self.shared.store.lock();
        ConnectionInfo {
            state: c.state,
            server: self.pairing.base.clone(),
            computer: store.computer.clone(),
            message: c.message.clone(),
            loaded: store.loaded,
            needs_you: store.needs_you_count(),
        }
    }

    /// Increases on every change (data or connection).
    pub fn revision(&self) -> u64 {
        *self.shared.rev.borrow()
    }

    /// Block until the revision exceeds `after` or `timeout_ms` passes; returns the revision.
    /// Call from a background thread (e.g. `Dispatchers.IO`).
    pub fn wait_for_change(&self, after: u64, timeout_ms: u32) -> u64 {
        let mut rx = self.shared.rev.subscribe();
        self.rt.block_on(async {
            let _ = tokio::time::timeout(Duration::from_millis(timeout_ms as u64), rx.wait_for(|v| *v > after)).await;
        });
        *self.shared.rev.borrow()
    }

    // ---------------------------------------------------------------------------------------
    // Views

    /// Top-level chats in smart groups (Pinned, Needs you, Working, Today, …), filtered by `query`.
    pub fn chat_groups(&self, query: String) -> Vec<ChatGroup> {
        self.shared.store.lock().groups(&query)
    }

    /// A chat as its screen shows it. Looking at a chat is also what fetches its transcript:
    /// until that arrives the detail is [`ChatDetail::loading`]. Call it again on each change
    /// while the chat is on screen, so a reconnect fetches it afresh.
    pub fn chat(&self, id: String) -> Option<ChatDetail> {
        let id = SessionId::parse_str(&id).ok()?;
        self.shared.store.lock().open(id);
        self.shared.request_page(Store::next_request);
        self.shared.store.lock().detail(id)
    }

    /// Fetch the messages before those [`MothrClient::chat`] gives, a page at a time, while
    /// [`ChatDetail::has_earlier`]. Harmless to call again while one is on its way.
    pub fn load_earlier(&self, id: String) {
        if let Ok(id) = SessionId::parse_str(&id) {
            self.shared.request_page(|store| store.earlier_request(id));
        }
    }

    /// Every agent Mothr knows, installed ones first.
    pub fn agents(&self) -> Vec<AgentView> {
        self.shared.store.lock().agents()
    }

    /// The reasoning levels and context sizes a new chat with `agent_id` on `model` (None: the
    /// agent's default) can pick, on `account` ([`AccountView::id`]; None: the workspace's). A
    /// running chat has them on [`ChatDetail`].
    pub fn model_settings(&self, agent_id: String, model: Option<String>, account: Option<String>) -> ModelSettings {
        let Some(agent) = AgentKind::from_id(&agent_id) else { return ModelSettings { efforts: vec![], contexts: vec![] } };
        self.shared.store.lock().model_settings(agent, model.as_deref(), account.as_deref())
    }

    /// Pinned then recent projects.
    pub fn projects(&self) -> Vec<ProjectView> {
        self.shared.store.lock().projects()
    }

    pub fn usage(&self) -> Vec<UsageView> {
        self.shared.store.lock().usage()
    }

    /// Permission requests and questions agents are blocked on, oldest first. The phone shows
    /// one notification per item and withdraws it when the item disappears.
    pub fn attention(&self) -> Vec<Attention> {
        self.shared.store.lock().attention()
    }

    /// Notifications from the desktop since the last call.
    pub fn take_toasts(&self) -> Vec<Toast> {
        std::mem::take(&mut self.shared.store.lock().toasts)
    }

    // ---------------------------------------------------------------------------------------
    // Commands (blocking; call from a background thread)

    /// Fuzzy-search the desktop's projects.
    pub fn search_projects(&self, query: String) -> Result<Vec<ProjectView>, ClientError> {
        let url = format!("{}/api/projects", self.pairing.base);
        let hits: Vec<mothr_core::ProjectHit> = self.rt.block_on(async {
            let res = self
                .http
                .get(url)
                .bearer_auth(&self.pairing.token)
                .query(&[("q", query.as_str()), ("limit", "30")])
                .send()
                .await
                .map_err(net)?;
            if res.status() == reqwest::StatusCode::UNAUTHORIZED {
                return Err(ClientError::Unauthorized);
            }
            res.error_for_status().map_err(net)?.json().await.map_err(net)
        })?;
        Ok(hits.iter().map(model::hit_view).collect())
    }

    /// Every indexed project matching `query` (all of them, best first, when it's empty), up to
    /// `limit`. Name matches carry highlight indices.
    pub fn find_projects(&self, query: String, limit: u32) -> Result<Vec<ProjectView>, ClientError> {
        let limit = limit.clamp(1, 2000).to_string();
        let hits: Vec<mothr_core::ProjectHit> = self.get("/api/projects", &[("q", &query), ("limit", &limit)])?;
        Ok(hits.iter().map(model::hit_view).collect())
    }

    /// One folder of a project (`dir` relative to the project, `""` for its root).
    pub fn list_dir(&self, project_path: String, dir: String) -> Result<DirView, ClientError> {
        let listing: mothr_core::DirListing = self.get("/api/projects/files", &[("project", &project_path), ("path", &dir)])?;
        Ok(model::dir_view(listing))
    }

    /// One file of a project (`path` relative to the project).
    pub fn read_file(&self, project_path: String, path: String) -> Result<FileView, ClientError> {
        let file: mothr_core::FileContent = self.get("/api/projects/file", &[("project", &project_path), ("path", &path)])?;
        Ok(model::file_view(file))
    }

    /// The bytes of a picture in a chat, by the name an [`EntryView`] gives it (PNG, JPEG, GIF
    /// or WebP).
    pub fn image(&self, name: String) -> Result<Vec<u8>, ClientError> {
        let mut url = reqwest::Url::parse(&self.pairing.base).map_err(|e| invalid(e.to_string()))?;
        url.path_segments_mut().map_err(|_| invalid("Bad server address"))?.pop_if_empty().extend(["api", "images", &name]);
        self.rt.block_on(async {
            let res = self.http.get(url).bearer_auth(&self.pairing.token).send().await.map_err(net)?;
            match res.status() {
                reqwest::StatusCode::UNAUTHORIZED => Err(ClientError::Unauthorized),
                reqwest::StatusCode::NOT_FOUND => Err(ClientError::Rejected { reason: "That image is no longer on the computer".into() }),
                _ => Ok(res.error_for_status().map_err(net)?.bytes().await.map_err(net)?.to_vec()),
            }
        })
    }

    /// What the agent made in a chat: the file itself (`format` None, `version` None for the
    /// newest), an earlier state of it (`version` from 1), or an export (`format`: one of the
    /// ids an [`EntryView::Artifact`] lists).
    pub fn artifact(&self, session_id: String, entry_id: String, format: Option<String>, version: Option<u32>) -> Result<ArtifactFile, ClientError> {
        let mut url = reqwest::Url::parse(&self.pairing.base).map_err(|e| invalid(e.to_string()))?;
        url.path_segments_mut().map_err(|_| invalid("Bad server address"))?.pop_if_empty().extend(["api", "sessions", &session_id, "artifacts", &entry_id]);
        {
            let mut q = url.query_pairs_mut();
            q.append_pair("download", "true");
            if let Some(f) = &format {
                q.append_pair("format", f);
            }
            if let Some(v) = version {
                q.append_pair("version", &v.to_string());
            }
        }
        self.rt.block_on(async {
            let res = self.http.get(url).bearer_auth(&self.pairing.token).send().await.map_err(net)?;
            match res.status() {
                reqwest::StatusCode::UNAUTHORIZED => return Err(ClientError::Unauthorized),
                reqwest::StatusCode::NOT_FOUND | reqwest::StatusCode::BAD_REQUEST => {
                    let reason = res.json::<serde_json::Value>().await.ok().and_then(|v| v["error"].as_str().map(str::to_string)).unwrap_or_else(|| "That file isn't available".into());
                    return Err(ClientError::Rejected { reason });
                }
                _ => {}
            }
            let res = res.error_for_status().map_err(net)?;
            let mime = res.headers().get(reqwest::header::CONTENT_TYPE).and_then(|v| v.to_str().ok()).unwrap_or("application/octet-stream").to_string();
            let name = res
                .headers()
                .get(reqwest::header::CONTENT_DISPOSITION)
                .and_then(|v| v.to_str().ok())
                .and_then(|v| v.split("filename=\"").nth(1))
                .and_then(|v| v.split('"').next())
                .unwrap_or("artifact")
                .to_string();
            Ok(ArtifactFile { name, mime, bytes: res.bytes().await.map_err(net)?.to_vec() })
        })
    }

    /// A design made as Mothr design files, as one self-contained web page to show in a web view.
    pub fn design_page(&self, session_id: String) -> Result<ArtifactFile, ClientError> {
        let mut url = reqwest::Url::parse(&self.pairing.base).map_err(|e| invalid(e.to_string()))?;
        url.path_segments_mut().map_err(|_| invalid("Bad server address"))?.pop_if_empty().extend(["api", "sessions", &session_id, "design"]);
        self.rt.block_on(async {
            let res = self.http.get(url).bearer_auth(&self.pairing.token).send().await.map_err(net)?;
            match res.status() {
                reqwest::StatusCode::UNAUTHORIZED => return Err(ClientError::Unauthorized),
                reqwest::StatusCode::NOT_FOUND => {
                    let reason = res.json::<serde_json::Value>().await.ok().and_then(|v| v["error"].as_str().map(str::to_string)).unwrap_or_else(|| "The design isn't available".into());
                    return Err(ClientError::Rejected { reason });
                }
                _ => {}
            }
            let res = res.error_for_status().map_err(net)?;
            Ok(ArtifactFile { name: "design.html".into(), mime: "text/html".into(), bytes: res.bytes().await.map_err(net)?.to_vec() })
        })
    }

    /// Fuzzy-find files of a project by name or path.
    pub fn find_files(&self, project_path: String, query: String) -> Result<Vec<FileHitView>, ClientError> {
        if query.trim().is_empty() {
            return Ok(vec![]);
        }
        let hits: Vec<mothr_core::FileHit> = self.get("/api/projects/find", &[("project", &project_path), ("q", &query), ("limit", "40")])?;
        Ok(hits.into_iter().map(model::file_hit_view).collect())
    }

    /// Unsent new chats, shared with the desktop, most recently edited first.
    pub fn drafts(&self) -> Vec<DraftView> {
        self.shared.store.lock().drafts()
    }

    pub fn draft(&self, id: String) -> Option<DraftView> {
        let id = mothr_core::DraftId::parse_str(&id).ok()?;
        self.shared.store.lock().draft(id)
    }

    #[allow(clippy::too_many_arguments)]
    /// Save a draft as it is now: `id` None starts a new one. `project_path` None means no repo
    /// chosen yet, "" a general chat. What the phone doesn't show (attachments made on the
    /// desktop, extra repos) is kept. Saving an empty draft deletes it. Returns the draft's id.
    pub fn save_draft(
        &self,
        id: Option<String>,
        text: String,
        agent_id: Option<String>,
        project_path: Option<String>,
        model: Option<String>,
        effort: Option<String>,
        context: Option<String>,
        account: Option<String>,
    ) -> Result<String, ClientError> {
        let id = match id {
            Some(id) => mothr_core::DraftId::parse_str(&id).map_err(|_| invalid(format!("Unknown draft “{id}”")))?,
            None => mothr_core::DraftId::new_v4(),
        };
        let mut draft = {
            let store = self.shared.store.lock();
            let mut d = store.drafts.iter().find(|d| d.id == id).cloned().unwrap_or_else(|| mothr_core::Draft::new(id));
            d.text = text;
            d.agent = agent_id.as_deref().and_then(AgentKind::from_id).or(d.agent);
            d.model = model.filter(|m| !m.is_empty());
            d.effort = effort.filter(|e| !e.is_empty());
            d.context = context.filter(|c| !c.is_empty());
            d.account = account.filter(|a| !a.is_empty());
            match project_path.as_deref() {
                Some("") => d.general = true,
                Some(path) => {
                    if d.project.as_ref().is_none_or(|p| p.path != std::path::Path::new(path)) {
                        d.project = Some(store.project_ref(path));
                        d.extra_projects.retain(|p| p.path != std::path::Path::new(path));
                    }
                    d.general = false;
                }
                None => {}
            }
            d
        };
        draft.updated_at = chrono::Utc::now();
        let cmd = if draft.is_empty() { AppCommand::DeleteDraft { id } } else { AppCommand::SaveDraft { draft: draft.clone() } };
        self.shared.store.lock().put_draft(draft);
        self.shared.bump();
        self.command(&cmd)?;
        Ok(id.to_string())
    }

    /// Delete a draft; [`MothrClient::undo_delete_draft`] brings it back.
    pub fn delete_draft(&self, id: String) -> Result<(), ClientError> {
        let id = mothr_core::DraftId::parse_str(&id).map_err(|_| invalid(format!("Unknown draft “{id}”")))?;
        let draft = self.shared.store.lock().drafts.iter().find(|d| d.id == id).cloned();
        if let Some(d) = draft {
            let mut deleted = self.shared.deleted_drafts.lock();
            deleted.retain(|x| x.id != id);
            deleted.push(d);
            // Undo is for the last few, not forever.
            let len = deleted.len();
            deleted.drain(..len.saturating_sub(8));
        }
        self.shared.store.lock().drafts.retain(|d| d.id != id);
        self.shared.bump();
        self.command(&AppCommand::DeleteDraft { id }).map(|_| ())
    }

    /// Bring back a draft deleted from here.
    pub fn undo_delete_draft(&self, id: String) -> Result<(), ClientError> {
        let id = mothr_core::DraftId::parse_str(&id).map_err(|_| invalid(format!("Unknown draft “{id}”")))?;
        let draft = {
            let mut deleted = self.shared.deleted_drafts.lock();
            let i = deleted.iter().position(|d| d.id == id).ok_or_else(|| invalid("That draft can't be brought back any more"))?;
            deleted.remove(i)
        };
        self.shared.store.lock().put_draft(draft.clone());
        self.shared.bump();
        self.command(&AppCommand::SaveDraft { draft }).map(|_| ())
    }

    #[allow(clippy::too_many_arguments)]
    /// Start a chat. An empty `project_path` starts a general chat. With `draft_id`, that draft
    /// is done once the chat starts and goes away. With `worktree`, the chat runs in a git
    /// worktree of its own (the project must be a git repo). Returns the new chat id.
    pub fn new_chat(
        &self,
        agent_id: String,
        project_path: String,
        mode_id: String,
        model: Option<String>,
        effort: Option<String>,
        context: Option<String>,
        prompt: Option<String>,
        design: bool,
        draft_id: Option<String>,
        worktree: bool,
        account: Option<String>,
    ) -> Result<String, ClientError> {
        let agent = AgentKind::from_id(&agent_id).ok_or_else(|| invalid(format!("Unknown agent “{agent_id}”")))?;
        let mode = PermissionMode::from_id(&mode_id).ok_or_else(|| invalid(format!("Unknown mode “{mode_id}”")))?;
        let reply = self.command(&AppCommand::NewSession {
            agent,
            kind: if design { SessionKind::Design } else { SessionKind::Chat },
            project: project_path.into(),
            mode: mode.for_agent(agent),
            model: model.filter(|m| !m.is_empty()),
            effort: effort.filter(|e| !e.is_empty()),
            context: context.filter(|c| !c.is_empty()),
            prompt: prompt.filter(|p| !p.trim().is_empty()),
            workspace: None,
            extra_projects: vec![],
            worktree: worktree.then(mothr_core::WorktreeRequest::default),
            account: account.filter(|a| !a.is_empty()),
        })?;
        let chat = reply.map(|id| id.to_string()).ok_or_else(|| ClientError::Rejected { reason: "Mothr didn't return the new chat".into() })?;
        if let Some(id) = draft_id.and_then(|d| mothr_core::DraftId::parse_str(&d).ok()) {
            self.shared.store.lock().drafts.retain(|d| d.id != id);
            self.shared.bump();
            // The chat has started; a draft left behind is only clutter.
            let _ = self.command(&AppCommand::DeleteDraft { id });
        }
        Ok(chat)
    }

    /// Send a message. `Normal` queues it if the agent is busy.
    pub fn send(&self, chat_id: String, text: String, delivery: Delivery) -> Result<(), ClientError> {
        if text.trim().is_empty() {
            return Err(invalid("Type a message first"));
        }
        let delivery = match delivery {
            Delivery::Normal => mothr_core::Delivery::Normal,
            Delivery::Steer => mothr_core::Delivery::Steer,
            Delivery::Interrupt => mothr_core::Delivery::Interrupt,
        };
        self.session(&chat_id, SessionCommand::Prompt { text, attachments: vec![], delivery })
    }

    pub fn respond_permission(&self, chat_id: String, entry_id: String, option_id: String) -> Result<(), ClientError> {
        self.session(&chat_id, SessionCommand::RespondPermission { entry_id, option_id })
    }

    /// One answer list per question (option labels or free text).
    pub fn answer_question(&self, chat_id: String, entry_id: String, answers: Vec<Vec<String>>) -> Result<(), ClientError> {
        self.session(&chat_id, SessionCommand::AnswerQuestion { entry_id, answers })
    }

    /// Stop the agent's current turn.
    pub fn interrupt(&self, chat_id: String) -> Result<(), ClientError> {
        self.session(&chat_id, SessionCommand::Cancel)
    }

    pub fn set_mode(&self, chat_id: String, mode_id: String) -> Result<(), ClientError> {
        let mode = PermissionMode::from_id(&mode_id).ok_or_else(|| invalid(format!("Unknown mode “{mode_id}”")))?;
        self.session(&chat_id, SessionCommand::SetMode { mode })
    }

    pub fn set_model(&self, chat_id: String, model_id: String) -> Result<(), ClientError> {
        self.session(&chat_id, SessionCommand::SetModel { model: model_id })
    }

    /// Change the reasoning effort ([`ChoiceOption::id`]).
    pub fn set_effort(&self, chat_id: String, effort: String) -> Result<(), ClientError> {
        self.session(&chat_id, SessionCommand::SetEffort { effort })
    }

    /// Change the context window ([`ChoiceOption::id`]). The desktop restarts the agent for it,
    /// so this is refused while a turn is running.
    pub fn set_context(&self, chat_id: String, context: String) -> Result<(), ClientError> {
        self.session(&chat_id, SessionCommand::SetContext { context })
    }

    /// Move the chat to another account of its agent ([`AccountView::id`]). The desktop restarts
    /// the agent for it, so this is refused while a turn is running.
    pub fn set_account(&self, chat_id: String, account_id: String) -> Result<(), ClientError> {
        let id = parse_id(&chat_id)?;
        self.command(&AppCommand::SetAccount { id, account: Some(account_id) }).map(|_| ())
    }

    /// Remove a queued message.
    pub fn dequeue(&self, chat_id: String, queue_id: String) -> Result<(), ClientError> {
        let id = parse_id(&chat_id)?;
        self.command(&AppCommand::Dequeue { id, queue_id }).map(|_| ())
    }

    /// Restart an ended chat, resuming the agent's conversation.
    pub fn resume(&self, chat_id: String) -> Result<(), ClientError> {
        let id = parse_id(&chat_id)?;
        self.command(&AppCommand::Resume { id }).map(|_| ())
    }

    pub fn mark_read(&self, chat_id: String) -> Result<(), ClientError> {
        let id = parse_id(&chat_id)?;
        self.command(&AppCommand::MarkRead { id }).map(|_| ())
    }

    pub fn pin_chat(&self, chat_id: String, pinned: bool) -> Result<(), ClientError> {
        let id = parse_id(&chat_id)?;
        self.command(&AppCommand::PinSession { id, pinned }).map(|_| ())
    }

    pub fn refresh_usage(&self) -> Result<(), ClientError> {
        self.command(&AppCommand::RefreshUsage).map(|_| ())
    }

    // ---------------------------------------------------------------------------------------
    // Terminal beside a chat (the user's shell on the computer, in the chat's primary repo)

    /// The chat's terminal screen, once it's open.
    pub fn terminal(&self, chat_id: String) -> Option<TerminalView> {
        let id = SessionId::parse_str(&chat_id).ok()?;
        self.shared.store.lock().terminal(id)
    }

    /// Start the chat's terminal (an open one is left as it is; an exited one starts again).
    pub fn open_terminal(&self, chat_id: String) -> Result<(), ClientError> {
        let id = parse_id(&chat_id)?;
        self.command(&AppCommand::TerminalOpen { id, cwd: None }).map(|_| ())
    }

    /// Type into the terminal: text, or the escape sequences keys send ("\u{1b}[A" for ↑).
    pub fn terminal_input(&self, chat_id: String, data: String) -> Result<(), ClientError> {
        let id = parse_id(&chat_id)?;
        self.command(&AppCommand::TerminalInput { id, data }).map(|_| ())
    }

    /// Fit the shell to the phone's screen (it follows whoever typed or resized last).
    pub fn resize_terminal(&self, chat_id: String, cols: u16, rows: u16) -> Result<(), ClientError> {
        let id = parse_id(&chat_id)?;
        self.command(&AppCommand::TerminalResize { id, cols, rows }).map(|_| ())
    }

    pub fn restart_terminal(&self, chat_id: String) -> Result<(), ClientError> {
        let id = parse_id(&chat_id)?;
        self.command(&AppCommand::TerminalRestart { id }).map(|_| ())
    }

    /// End the shell.
    pub fn close_terminal(&self, chat_id: String) -> Result<(), ClientError> {
        let id = parse_id(&chat_id)?;
        self.command(&AppCommand::TerminalClose { id }).map(|_| ())
    }

    // ---------------------------------------------------------------------------------------
    // Pull request of a chat (commit, push, open, watch, send feedback, merge)

    /// What the desktop knows of the chat's pull request and checkout.
    pub fn pr_panel(&self, chat_id: String) -> Option<PrPanelView> {
        let id = SessionId::parse_str(&chat_id).ok()?;
        self.shared.store.lock().pr_panel(id)
    }

    /// The last commit message or pull request text the desktop drafted for the chat.
    pub fn pr_draft(&self, chat_id: String) -> Option<PrDraftView> {
        let id = SessionId::parse_str(&chat_id).ok()?;
        self.shared.store.lock().pr_draft(id)
    }

    /// Read the chat's checkout and pull request now, and keep them watched while it is on screen.
    pub fn refresh_pr(&self, chat_id: String) -> Result<(), ClientError> {
        let id = parse_id(&chat_id)?;
        self.command(&AppCommand::PrRefresh { id }).map(|_| ())
    }

    /// Ask the desktop to draft a commit message or pull request text; it arrives as
    /// [`MothrClient::pr_draft`]. `generate` has a small model write it from the changes;
    /// without it the desktop fills in what it can at once (the repo's template).
    pub fn draft_pr_text(&self, chat_id: String, kind: PrDraftKindView, generate: bool) -> Result<(), ClientError> {
        let id = parse_id(&chat_id)?;
        let what = match kind {
            PrDraftKindView::Commit => mothr_core::PrDraftKind::Commit,
            PrDraftKindView::PullRequest => mothr_core::PrDraftKind::PullRequest,
        };
        self.command(&AppCommand::PrDraft { id, what, generate }).map(|_| ())
    }

    /// Commit changes in the chat's checkout: the files in `paths` (a rename lists both of its
    /// paths), or everything when `paths` is None.
    pub fn commit_changes(&self, chat_id: String, message: String, paths: Option<Vec<String>>) -> Result<(), ClientError> {
        let id = parse_id(&chat_id)?;
        self.command(&AppCommand::GitCommit { id, message, paths }).map(|_| ())
    }

    /// The files that changed in the chat's checkout, read from git on the desktop (what a
    /// script or formatter did too, not only the agent's edit tool): the checkout's own
    /// worktree against where its branch started, else the checkout against its last commit.
    pub fn chat_changes(&self, chat_id: String) -> Result<ChangesView, ClientError> {
        let id = parse_id(&chat_id)?;
        let changes: mothr_core::GitChanges = self.get(&format!("/api/sessions/{id}/changes"), &[])?;
        Ok(changes_view(changes))
    }

    /// Only the files a commit would take: what isn't committed yet, even in a worktree.
    pub fn chat_uncommitted(&self, chat_id: String) -> Result<ChangesView, ClientError> {
        let id = parse_id(&chat_id)?;
        let changes: mothr_core::GitChanges = self.get(&format!("/api/sessions/{id}/changes"), &[("uncommitted", "true")])?;
        Ok(changes_view(changes))
    }

    /// One changed file of the chat's checkout with its patch (`path` as [`ChangedFileView::path`]).
    pub fn chat_change_patch(&self, chat_id: String, path: String) -> Result<PatchView, ClientError> {
        let id = parse_id(&chat_id)?;
        let changes: mothr_core::GitChanges = self.get(&format!("/api/sessions/{id}/changes"), &[("path", &path)])?;
        changes.files.into_iter().next().map(patch_view).ok_or_else(|| ClientError::Rejected { reason: "That file has no changes any more".into() })
    }

    /// What removing the chat's worktree would lose, in a sentence ("1 uncommitted file and 2
    /// commits not merged or pushed"); empty when nothing would be lost.
    pub fn worktree_risk(&self, chat_id: String) -> Result<String, ClientError> {
        let id = parse_id(&chat_id)?;
        let status: mothr_core::WorktreeStatus = self.get(&format!("/api/sessions/{id}/worktree"), &[])?;
        Ok(status.describe().unwrap_or_default())
    }

    /// Remove the chat's worktree folder, and its branch with `delete_branch`. `force` goes on
    /// despite what [`Self::worktree_risk`] says would be lost.
    pub fn remove_worktree(&self, chat_id: String, delete_branch: bool, force: bool) -> Result<(), ClientError> {
        let id = parse_id(&chat_id)?;
        self.command(&AppCommand::RemoveWorktree { id, delete_branch, force }).map(|_| ())
    }

    /// Start a branch from the checkout and switch to it.
    pub fn start_branch(&self, chat_id: String, name: String) -> Result<(), ClientError> {
        let id = parse_id(&chat_id)?;
        self.command(&AppCommand::GitStartBranch { id, name }).map(|_| ())
    }

    /// Publish the chat's branch to `origin`.
    pub fn push_branch(&self, chat_id: String) -> Result<(), ClientError> {
        let id = parse_id(&chat_id)?;
        self.command(&AppCommand::GitPush { id }).map(|_| ())
    }

    /// Open a pull request for the chat's pushed branch. `base` None = where it started.
    pub fn create_pr(&self, chat_id: String, title: String, body: String, base: Option<String>, draft: bool) -> Result<(), ClientError> {
        let id = parse_id(&chat_id)?;
        self.command(&AppCommand::PrCreate { id, title, body, base, draft }).map(|_| ())
    }

    /// Merge the chat's pull request; `method` is a [`MergeMethodView::id`].
    pub fn merge_pr(&self, chat_id: String, method: String) -> Result<(), ClientError> {
        let id = parse_id(&chat_id)?;
        let method = pr::parse_method(&method).ok_or_else(|| ClientError::Rejected { reason: format!("unknown way to merge: {method}") })?;
        self.command(&AppCommand::PrMerge { id, method }).map(|_| ())
    }

    /// Send the agent the chat's failing checks and the end of their logs, as a message.
    pub fn fix_failing_checks(&self, chat_id: String) -> Result<(), ClientError> {
        let id = parse_id(&chat_id)?;
        self.command(&AppCommand::PrFixChecks { id }).map(|_| ())
    }

    /// Send the agent these review threads ([`ReviewThreadView::id`]), as a message.
    pub fn send_review_comments(&self, chat_id: String, thread_ids: Vec<String>) -> Result<(), ClientError> {
        let id = parse_id(&chat_id)?;
        self.command(&AppCommand::PrSendComments { id, threads: thread_ids }).map(|_| ())
    }
}

impl MothrClient {
    /// GET a JSON API route. A refusal (`{"ok": false, "error": …}`) becomes `Rejected`.
    fn get<T: serde::de::DeserializeOwned>(&self, route: &str, query: &[(&str, &str)]) -> Result<T, ClientError> {
        let url = format!("{}{route}", self.pairing.base);
        self.rt.block_on(async {
            let res = self.http.get(url).bearer_auth(&self.pairing.token).query(query).send().await.map_err(net)?;
            let status = res.status();
            if status == reqwest::StatusCode::UNAUTHORIZED {
                return Err(ClientError::Unauthorized);
            }
            if status.is_client_error() {
                let reason = res
                    .json::<serde_json::Value>()
                    .await
                    .ok()
                    .and_then(|v| v.get("error")?.as_str().map(str::to_string))
                    .unwrap_or_else(|| format!("Mothr refused that ({status})"));
                return Err(ClientError::Rejected { reason });
            }
            res.error_for_status().map_err(net)?.json().await.map_err(net)
        })
    }

    fn session(&self, chat_id: &str, command: SessionCommand) -> Result<(), ClientError> {
        let id = parse_id(chat_id)?;
        self.command(&AppCommand::Session { id, command }).map(|_| ())
    }

    fn command(&self, cmd: &AppCommand) -> Result<Option<SessionId>, ClientError> {
        let url = format!("{}/api/command", self.pairing.base);
        self.rt.block_on(async {
            let res = self.http.post(url).bearer_auth(&self.pairing.token).json(cmd).send().await.map_err(net)?;
            if res.status() == reqwest::StatusCode::UNAUTHORIZED {
                return Err(ClientError::Unauthorized);
            }
            let reply: CommandReply = res.json().await.map_err(net)?;
            if reply.ok {
                Ok(reply.session_id)
            } else {
                Err(ClientError::Rejected { reason: reply.error.unwrap_or_else(|| "Mothr refused that".into()) })
            }
        })
    }
}

fn parse_id(id: &str) -> Result<SessionId, ClientError> {
    SessionId::parse_str(id).map_err(|_| invalid(format!("Unknown chat “{id}”")))
}

fn net(e: reqwest::Error) -> ClientError {
    let message = if e.is_timeout() {
        "Mothr didn't answer in time".to_string()
    } else if e.is_connect() {
        "Can't reach Mothr. Is the desktop app running with Remote on?".to_string()
    } else {
        e.to_string()
    };
    ClientError::Network { reason: message }
}

/// The server pings every 20 s; hearing nothing for longer than this means the link is dead
/// (common when a phone switches networks).
const SILENCE_LIMIT: Duration = Duration::from_secs(50);
/// An address with no route (Tailscale off on the phone) can otherwise hang for minutes.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);

async fn run_socket(url: String, unreachable: &'static str, shared: Arc<Shared>) {
    let mut backoff = Duration::from_millis(500);
    // Retries keep the last message up, so the reason stays readable between attempts.
    shared.set_conn(ConnectionState::Connecting, None);
    loop {
        match tokio::time::timeout(CONNECT_TIMEOUT, socket::open(&url)).await {
            Ok(Ok((ws, heard))) => {
                shared.set_conn(ConnectionState::Connected, None);
                backoff = Duration::from_millis(500);
                let (mut sink, mut stream) = ws.split();
                let (outbox, mut requests) = mpsc::unbounded_channel::<String>();
                *shared.outbox.lock() = Some(outbox);
                let reason = loop {
                    let incoming = tokio::select! {
                        incoming = socket::next_unless_silent(&mut stream, &heard, SILENCE_LIMIT) => incoming,
                        Some(request) = requests.recv() => match sink.send(Message::text(request)).await {
                            Ok(()) => continue,
                            Err(e) => break e.to_string(),
                        },
                    };
                    match incoming {
                        None => break "No response from Mothr".to_string(),
                        Some(None) => break "Connection closed".to_string(),
                        Some(Some(Err(e))) => break e.to_string(),
                        Some(Some(Ok(Message::Close(frame)))) => {
                            break frame.map(|f| f.reason.to_string()).filter(|r| !r.is_empty()).unwrap_or_else(|| "Mothr closed the connection".into());
                        }
                        Some(Some(Ok(Message::Text(text)))) => handle_text(&shared, text.as_str()),
                        Some(Some(Ok(Message::Binary(b)))) => handle_text(&shared, &String::from_utf8_lossy(&b)),
                        Some(Some(Ok(_))) => {}
                    }
                };
                shared.offline();
                shared.set_conn(ConnectionState::Reconnecting, Some(reason));
            }
            Ok(Err(tungstenite::Error::Http(res))) if res.status().as_u16() == 401 => {
                shared.set_conn(ConnectionState::Unauthorized, Some(ClientError::Unauthorized.to_string()));
                return;
            }
            Ok(Err(e)) => {
                let msg = match &e {
                    tungstenite::Error::Io(_) => unreachable.to_string(),
                    tungstenite::Error::Http(res) if res.status().is_server_error() => unreachable.to_string(),
                    other => other.to_string(),
                };
                shared.set_conn(ConnectionState::Reconnecting, Some(msg));
            }
            Err(_) => shared.set_conn(ConnectionState::Reconnecting, Some(unreachable.to_string())),
        }
        tokio::time::sleep(backoff).await;
        backoff = (backoff * 2).min(Duration::from_secs(10));
    }
}

fn handle_text(shared: &Shared, text: &str) {
    match serde_json::from_str::<ServerMsg>(text) {
        Ok(msg) => {
            shared.store.lock().apply_msg(msg);
            shared.bump();
        }
        Err(e) => tracing::debug!("ignoring server message: {e}"),
    }
}
