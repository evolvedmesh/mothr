//! What the desktop reads of this computer's repos and files by path, for a hub that isn't on
//! the desktop's own computer: git calls ([`mothr_git::rpc::Call`]), "something changed"
//! watches, and files (a picture a chat shows, an attachment going the other way). A desktop
//! with the hub on its own computer reads them directly instead.

use crate::admin::refuse;
use axum::body::Bytes;
use axum::extract::Query;
use axum::http::header;
use axum::extract::ws::{CloseFrame, Message, WebSocket, WebSocketUpgrade};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Json, Response};
use futures::{SinkExt as _, StreamExt as _};
use mothr_git::rpc::Call;
use serde::Deserialize;
use std::path::PathBuf;

/// `POST /api/git`: run a [`Call`], answer with its result.
pub async fn git(Json(call): Json<Call>) -> Response {
    match tokio::task::spawn_blocking(move || call.run()).await {
        Ok(Ok(value)) => Json(value).into_response(),
        Ok(Err(e)) => refuse(StatusCode::UNPROCESSABLE_ENTITY, format!("{e:#}")),
        Err(e) => refuse(StatusCode::INTERNAL_SERVER_ERROR, e),
    }
}

/// What to watch.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    /// The refs, HEAD and index of a repo (the git graph).
    Repo,
    /// The files of a checkout (the Changes panel).
    Tree,
    /// A project's design folder (the Design page).
    Design,
}

#[derive(Deserialize)]
pub struct WatchQuery {
    kind: Kind,
    path: PathBuf,
}

/// `GET /api/watch?kind=repo|tree&path=…` (WebSocket): a text frame `changed` each time what is
/// watched changed (debounced), until the client closes it.
pub async fn watch(Query(q): Query<WatchQuery>, ws: WebSocketUpgrade) -> Response {
    let WatchQuery { kind, path } = q;
    let started = tokio::task::spawn_blocking(move || -> anyhow::Result<(Option<notify::RecommendedWatcher>, async_channel::Receiver<()>)> {
        Ok(match kind {
            Kind::Repo => {
                let (watcher, rx) = mothr_git::watch(&path)?;
                (Some(watcher), rx)
            }
            Kind::Tree => (None, mothr_git::watch_tree(&path)),
            Kind::Design => {
                let (watcher, rx) = mothr_design::watch(&path)?;
                (Some(watcher), rx)
            }
        })
    })
    .await;
    match started {
        Ok(Ok((watcher, rx))) => ws.on_upgrade(move |socket| tell_changes(socket, watcher, rx)),
        Ok(Err(e)) => refuse(StatusCode::UNPROCESSABLE_ENTITY, format!("{e:#}")),
        Err(e) => refuse(StatusCode::INTERNAL_SERVER_ERROR, e),
    }
}

async fn tell_changes(socket: WebSocket, watcher: Option<notify::RecommendedWatcher>, rx: async_channel::Receiver<()>) {
    // The watcher stops when it is dropped, with the socket.
    let _watcher = watcher;
    let (mut sink, mut incoming) = socket.split();
    loop {
        tokio::select! {
            changed = rx.recv() => {
                if changed.is_err() {
                    let _ = sink.send(Message::Close(Some(CloseFrame { code: 1000, reason: "watch ended".into() }))).await;
                    return;
                }
                if sink.send(Message::Text("changed".into())).await.is_err() {
                    return;
                }
            }
            message = incoming.next() => match message {
                Some(Ok(Message::Close(_))) | Some(Err(_)) | None => return,
                Some(Ok(_)) => {}
            },
        }
    }
}

#[derive(Deserialize)]
pub struct DesignFound {
    candidates: Vec<PathBuf>,
}

/// `POST /api/design/found`: the designs among the candidate projects and in this computer's own
/// design folder, as files.
pub async fn design_found(Json(q): Json<DesignFound>) -> Response {
    let found = tokio::task::spawn_blocking(move || {
        let mut candidates = q.candidates;
        candidates.extend(mothr_design::workspaces_in(&mothr_core::designs_dir()));
        mothr_design::discover_files(candidates)
    })
    .await;
    match found {
        Ok(found) => Json(found).into_response(),
        Err(e) => refuse(StatusCode::INTERNAL_SERVER_ERROR, e),
    }
}

#[derive(Deserialize)]
pub struct DesignProject {
    project: PathBuf,
}

/// `POST /api/design/files`: one project's design files, as they are now.
pub async fn design_files(Json(q): Json<DesignProject>) -> Response {
    match tokio::task::spawn_blocking(move || mothr_design::read_files(&q.project)).await {
        Ok(files) => Json(files).into_response(),
        Err(e) => refuse(StatusCode::INTERNAL_SERVER_ERROR, e),
    }
}

#[derive(Deserialize)]
pub struct DesignWorkspace {
    /// The folder's name (one path component) inside this computer's design folder.
    name: String,
}

/// `POST /api/design/workspace`: make a folder for a design that isn't part of a project.
pub async fn design_workspace(Json(q): Json<DesignWorkspace>) -> Response {
    let Some(name) = workspace_name(&q.name) else { return refuse(StatusCode::BAD_REQUEST, "not a folder name") };
    let dir = mothr_core::designs_dir().join(name);
    match tokio::fs::create_dir_all(&dir).await {
        Ok(()) => Json(serde_json::json!({ "path": dir })).into_response(),
        Err(e) => refuse(StatusCode::INTERNAL_SERVER_ERROR, e),
    }
}

/// A folder name that stays inside the design folder.
pub fn workspace_name(name: &str) -> Option<String> {
    let clean: String = name.chars().filter(|c| c.is_alphanumeric() || matches!(c, '-' | '_')).take(80).collect();
    (!clean.is_empty() && clean == name).then_some(clean)
}

/// The largest file moved either way.
pub const MAX_FILE: usize = 64 << 20;

#[derive(Deserialize)]
pub struct FileQuery {
    path: PathBuf,
}

/// `GET /api/fs/file?path=…`: a file of this computer, as it is now. The desktop shows the
/// pictures of a chat from it.
pub async fn file(Query(q): Query<FileQuery>) -> Response {
    if !q.path.is_absolute() {
        return refuse(StatusCode::BAD_REQUEST, "give the whole path");
    }
    match tokio::fs::metadata(&q.path).await {
        Ok(m) if m.is_file() && m.len() as usize <= MAX_FILE => {}
        Ok(m) if m.is_file() => return refuse(StatusCode::PAYLOAD_TOO_LARGE, "that file is too large"),
        _ => return refuse(StatusCode::NOT_FOUND, "no such file"),
    }
    match tokio::fs::read(&q.path).await {
        Ok(bytes) => ([(header::CONTENT_TYPE, "application/octet-stream")], bytes).into_response(),
        Err(e) => refuse(StatusCode::NOT_FOUND, e),
    }
}

/// `GET /api/fs/stat?path=…`: when a file of this computer last changed (`modified_ms`, none if it
/// can't be read), so the desktop knows when its copy of it is stale.
pub async fn stat(Query(q): Query<FileQuery>) -> Response {
    let modified = tokio::fs::metadata(&q.path)
        .await
        .ok()
        .filter(|m| m.is_file())
        .and_then(|m| m.modified().ok())
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_millis() as u64);
    Json(serde_json::json!({ "modified_ms": modified })).into_response()
}

#[derive(Deserialize)]
pub struct UploadQuery {
    /// What the file is called (only its extension and name are kept).
    name: String,
}

/// `POST /api/fs/upload?name=…` with the file as the body: keep it on this computer, where an
/// agent can read it, and answer with its path. An attachment of a chat on this hub takes this
/// way from a desktop elsewhere.
pub async fn upload(Query(q): Query<UploadQuery>, body: Bytes) -> Response {
    let Some(name) = upload_name(&q.name) else { return refuse(StatusCode::BAD_REQUEST, "not a file name") };
    let dir = mothr_core::images_dir();
    let path = dir.join(&name);
    let written = async {
        tokio::fs::create_dir_all(&dir).await?;
        tokio::fs::write(&path, &body).await
    }
    .await;
    match written {
        Ok(()) => Json(serde_json::json!({ "path": path })).into_response(),
        Err(e) => refuse(StatusCode::INTERNAL_SERVER_ERROR, e),
    }
}

/// A name for an uploaded file that can't climb out of the folder or clash with another: a
/// fresh id, then the name's letters, digits and dots.
pub fn upload_name(name: &str) -> Option<String> {
    let base = name.rsplit(['/', '\\']).next().unwrap_or("").trim();
    let clean: String = base.chars().filter(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_')).take(80).collect();
    let clean = clean.trim_start_matches('.');
    (!clean.is_empty()).then(|| format!("{}-{clean}", uuid::Uuid::new_v4().simple()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uploads_keep_a_safe_name_under_a_fresh_id() {
        let n = upload_name("../../etc/pass wd.png").unwrap();
        assert!(n.ends_with("-passwd.png") && !n.contains('/') && !n.contains(".."), "{n}");
        assert_ne!(upload_name("a.png"), upload_name("a.png"));
        assert!(upload_name("").is_none());
        assert!(upload_name("...").is_none());
        assert!(upload_name("dir/").is_none());
    }

    #[test]
    fn design_folders_stay_inside_the_design_folder() {
        assert_eq!(workspace_name("login-flow-1206-101500").as_deref(), Some("login-flow-1206-101500"));
        assert!(workspace_name("../x").is_none());
        assert!(workspace_name("a/b").is_none());
        assert!(workspace_name("").is_none());
    }
}
