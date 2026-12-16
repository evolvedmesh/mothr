//! What only this computer's desktop app may ask of the hub, on top of the API a phone gets:
//! its settings, the remote server's state, stopping chats or the hub, the shells' raw bytes.
//! These routes are served on the hub's own endpoint only (see [`mothr_remote::LocalServer`]).

use crate::remote::RemoteHost;
use axum::Router;
use axum::extract::ws::{CloseFrame, Message, WebSocket, WebSocketUpgrade};
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Json, Response};
use axum::routing::{get, post};
use chrono::{DateTime, Utc};
use futures::{SinkExt, StreamExt};
use mothr_core::{HubInfo, PROTOCOL, ProjectRef, Settings, TerminalId};
use mothr_hub::Hub;
use mothr_remote::{AppState, RemoteStatus};
use mothr_terminal::{Replay, ResizeRequest, StreamStatus, Terminal};
use serde::Deserialize;
use serde_json::json;
use std::path::PathBuf;
use std::sync::Arc;
use tokio::sync::{mpsc, watch};

/// Why the hub is leaving.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Quit {
    /// A desktop app asked for it (to stop or restart the hub).
    Asked,
}

/// What the routes work on.
#[derive(Clone)]
pub struct Admin {
    pub hub: Arc<Hub>,
    pub remote: RemoteHost,
    pub started_at: DateTime<Utc>,
    /// The local server's status, whose `connected_clients` counts the desktop apps.
    pub clients: watch::Sender<RemoteStatus>,
    pub quit: mpsc::UnboundedSender<Quit>,
}

impl Admin {
    pub fn info(&self) -> HubInfo {
        HubInfo {
            pid: std::process::id(),
            protocol: PROTOCOL,
            version: env!("CARGO_PKG_VERSION").to_string(),
            started_at: self.started_at,
            live_chats: self.hub.busy_chats(),
            clients: self.clients.borrow().connected_clients,
            remote_running: self.remote.running(),
            data_dir: mothr_core::data_dir(),
            skills_dir: self.hub.skills_dir(),
            project_count: self.hub.projects().len(),
        }
    }
}

pub fn routes(admin: Admin) -> Router<AppState> {
    Router::new()
        .route("/api/hub", get(info))
        .route("/api/hub/stop_chats", post(stop_chats))
        .route("/api/hub/shutdown", post(shutdown))
        .route("/api/hub/remote", get(remote))
        .route("/api/settings", get(get_settings).put(put_settings))
        .route("/api/projects/get", get(project_get))
        .route("/api/projects/add", post(project_add))
        .route("/api/skills/search", get(skills_search))
        .route("/api/skills/browse", get(skills_browse))
        .route("/api/skills/local", get(skills_local))
        .route("/api/hub/tunnels", get(tunnels))
        .route("/api/git", post(crate::repo::git))
        .route("/api/watch", get(crate::repo::watch))
        .route("/api/design/found", post(crate::repo::design_found))
        .route("/api/design/files", post(crate::repo::design_files))
        .route("/api/design/workspace", post(crate::repo::design_workspace))
        .route("/api/fs/file", get(crate::repo::file))
        .route("/api/fs/stat", get(crate::repo::stat))
        .route("/api/fs/upload", post(crate::repo::upload).layer(axum::extract::DefaultBodyLimit::max(crate::repo::MAX_FILE)))
        .route("/api/terminals/{id}/stream", get(terminal_stream))
        .route("/api/terminals/{id}/rekey", post(terminal_rekey))
        .route("/api/screen", get(crate::screen::status))
        .route("/api/screen/session", post(crate::screen::session))
        .route("/api/nearby", get(crate::screen::nearby))
        .route("/api/hub/identity", get(crate::screen::identity))
        .route("/api/hub/joins/{id}", post(crate::screen::answer_join))
        .with_state(admin)
}

pub(crate) fn refuse(code: StatusCode, error: impl ToString) -> Response {
    (code, Json(json!({ "ok": false, "error": error.to_string() }))).into_response()
}

async fn info(State(a): State<Admin>) -> Json<HubInfo> {
    Json(a.info())
}

async fn stop_chats(State(a): State<Admin>) -> Response {
    let hub = a.hub.clone();
    match tokio::task::spawn_blocking(move || hub.stop_chats()).await {
        Ok(()) => Json(json!({ "ok": true })).into_response(),
        Err(e) => refuse(StatusCode::INTERNAL_SERVER_ERROR, e),
    }
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct ShutdownRequest {
    /// Only when no other desktop app is connected (a quitting app shouldn't take the hub from
    /// one that stays).
    only_client: bool,
}

/// Stop every chat and exit. The reply is sent first.
async fn shutdown(State(a): State<Admin>, body: Option<Json<ShutdownRequest>>) -> Response {
    let request = body.map(|b| b.0).unwrap_or_default();
    // The asking app is one of the connected clients.
    if request.only_client && a.clients.borrow().connected_clients > 1 {
        return Json(json!({ "ok": true, "stopping": false })).into_response();
    }
    let _ = a.quit.send(Quit::Asked);
    Json(json!({ "ok": true, "stopping": true })).into_response()
}

async fn remote(State(a): State<Admin>) -> Json<mothr_core::RemoteState> {
    Json(a.remote.state())
}

/// The tunnel programs this computer has (which Remote can use).
async fn tunnels() -> Json<mothr_remote::TunnelAvailability> {
    Json(mothr_remote::detect_tunnels())
}

async fn get_settings(State(a): State<Admin>) -> Json<Settings> {
    Json(a.hub.settings())
}

async fn put_settings(State(a): State<Admin>, Json(mut new): Json<Settings>) -> Response {
    if new.remote.token.trim().is_empty() {
        new.remote.token = mothr_remote::generate_token();
    }
    let before = a.hub.settings();
    a.hub.update_settings(new.clone());
    a.remote.apply(&before.remote, &new.remote);
    a.remote.apply_screen(&before.screen, &new.screen);
    Json(json!({ "ok": true })).into_response()
}

#[derive(Deserialize)]
struct PathQuery {
    path: PathBuf,
}

async fn project_get(State(a): State<Admin>, Query(q): Query<PathQuery>) -> Json<Option<ProjectRef>> {
    Json(a.hub.projects().get(&q.path))
}

/// Add a folder to the projects by hand (the picker's "Open folder").
async fn project_add(State(a): State<Admin>, Json(q): Json<PathBufBody>) -> Response {
    let hub = a.hub.clone();
    match tokio::task::spawn_blocking(move || hub.projects().add_manual(q.path)).await {
        Ok(project) => Json(project).into_response(),
        Err(e) => refuse(StatusCode::INTERNAL_SERVER_ERROR, e),
    }
}

#[derive(Deserialize)]
struct PathBufBody {
    path: PathBuf,
}

#[derive(Deserialize)]
struct TextQuery {
    #[serde(default)]
    q: String,
    #[serde(default)]
    repo: String,
}

async fn skills_search(State(a): State<Admin>, Query(q): Query<TextQuery>) -> Response {
    match a.hub.search_skills(q.q).await {
        Ok(Ok(found)) => Json(found).into_response(),
        Ok(Err(e)) => refuse(StatusCode::BAD_GATEWAY, format!("{e:#}")),
        Err(e) => refuse(StatusCode::INTERNAL_SERVER_ERROR, e),
    }
}

async fn skills_browse(State(a): State<Admin>, Query(q): Query<TextQuery>) -> Response {
    match a.hub.browse_skills(q.repo).await {
        Ok(Ok(found)) => Json(found).into_response(),
        Ok(Err(e)) => refuse(StatusCode::BAD_GATEWAY, format!("{e:#}")),
        Err(e) => refuse(StatusCode::INTERNAL_SERVER_ERROR, e),
    }
}

async fn skills_local(State(a): State<Admin>) -> Response {
    match a.hub.local_agent_skills().await {
        Ok(found) => Json(found).into_response(),
        Err(e) => refuse(StatusCode::INTERNAL_SERVER_ERROR, e),
    }
}

#[derive(Deserialize)]
struct Rekey {
    to: TerminalId,
}

/// File a new-chat draft's terminal under the chat it became.
async fn terminal_rekey(State(a): State<Admin>, Path(id): Path<TerminalId>, Json(to): Json<Rekey>) -> Response {
    a.hub.rekey_terminal(id, to.to);
    Json(json!({ "ok": true })).into_response()
}

/// A shell's raw output, then its input and size. Binary frames out are
/// [`mothr_terminal::Chunk`]s (the replay first); binary frames in are keystrokes; text frames
/// carry a [`StreamStatus`] out and a [`ResizeRequest`] in.
async fn terminal_stream(State(a): State<Admin>, Path(id): Path<TerminalId>, ws: WebSocketUpgrade) -> Response {
    match a.hub.terminals().get(id) {
        Some(terminal) => ws.on_upgrade(move |socket| stream_terminal(terminal, socket)),
        None => refuse(StatusCode::NOT_FOUND, "no such terminal"),
    }
}

async fn stream_terminal(terminal: Arc<Terminal>, socket: WebSocket) {
    let (mut sink, mut incoming) = socket.split();
    // Under the stream's lock, so nothing is lost or repeated between the replay and what follows.
    let Replay { chunks, mut live } = terminal.attach();
    let mut status_changes = terminal.subscribe();
    let mut told = None;
    for chunk in chunks {
        if sink.send(Message::Binary(chunk.encode().into())).await.is_err() {
            return;
        }
    }
    loop {
        let status = StreamStatus { exited: terminal.exited() };
        if told.as_ref() != Some(&status) {
            let text = serde_json::to_string(&status).unwrap_or_default();
            if sink.send(Message::Text(text.into())).await.is_err() {
                return;
            }
            told = Some(status);
        }
        tokio::select! {
            chunk = live.recv() => match chunk {
                Ok(chunk) => {
                    if sink.send(Message::Binary(chunk.encode().into())).await.is_err() {
                        return;
                    }
                }
                Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {
                    // The viewer starts over (it attaches again and gets the replay).
                    let _ = sink.send(Message::Close(Some(CloseFrame { code: 1013, reason: "fell behind".into() }))).await;
                    return;
                }
                Err(tokio::sync::broadcast::error::RecvError::Closed) => return,
            },
            _ = status_changes.changed() => {}
            message = incoming.next() => match message {
                Some(Ok(Message::Binary(bytes))) => terminal.write(bytes.to_vec()),
                Some(Ok(Message::Text(text))) => {
                    if let Ok(r) = serde_json::from_str::<ResizeRequest>(text.as_str()) {
                        terminal.resize(r.cols, r.rows, r.cell);
                    }
                }
                Some(Ok(Message::Close(_))) | Some(Err(_)) | None => return,
                Some(Ok(_)) => {}
            },
        }
    }
}
