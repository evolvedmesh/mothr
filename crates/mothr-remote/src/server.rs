//! HTTP routes, authentication middleware and the WebSocket client loop.

use crate::RemoteStatus;
use crate::auth::{self, FAILURE_DELAY};
use axum::Router;
use axum::body::Bytes;
use axum::extract::ws::{CloseFrame, Message, WebSocket, WebSocketUpgrade};
use axum::extract::{ConnectInfo, Path, Query, Request, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, Uri, header};
use axum::middleware::{self, Next};
use axum::response::{Html, IntoResponse, Json, Response};
use axum::routing::{get, post};
use futures::{SinkExt, StreamExt};
use serde::{Deserialize, Serialize};
use serde_json::json;
use serde_json::value::RawValue;
use mothr_core::{AppCommand, ChangesQuery, Entry, HubApi, HubEvent, HubSnapshot, SessionId, SessionState, Unloaded};
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::{broadcast, mpsc, watch};

const LOGIN_HTML: &str = include_str!("../assets/login.html");
const PING_EVERY: Duration = Duration::from_secs(20);
/// Mothr's app icon (apps/desktop/macos/icon.svg, cropped to its tile): the favicon and the installed app's icon.
const ICON_SVG: &str = "<svg xmlns='http://www.w3.org/2000/svg' viewBox='18 18 72 72'><rect x='18' y='18' width='72' height='72' rx='16.2' fill='#0B0C0F'/><path d='M38,68 L38,40 L54,58 L70,40 L70,68' fill='none' stroke='#ECECF1' stroke-width='6.5' stroke-linecap='round' stroke-linejoin='round'/><circle cx='54' cy='72' r='3.5' fill='#8B7CF6'/></svg>";
/// The same, for notifications and home screens, which take no SVG.
const ICON_PNG: &[u8] = include_bytes!("../assets/icon.png");
const SERVICE_WORKER: &str = include_str!("../assets/sw.js");
/// The pairing page's.
const CSP: &str = "default-src 'none'; script-src 'unsafe-inline'; style-src 'unsafe-inline'; img-src 'self' data:; frame-src 'self'; connect-src 'self' ws: wss:; manifest-src 'self'; form-action 'self'; base-uri 'none'; frame-ancestors 'none'";

#[derive(Clone)]
pub struct AppState {
    pub hub: Arc<dyn HubApi>,
    pub token: Arc<str>,
    pub status: watch::Sender<RemoteStatus>,
    pub shutdown: watch::Receiver<bool>,
    /// This computer's name, so a phone paired with several can tell them apart.
    pub computer: Option<Arc<str>>,
    /// The desktop app's own connection (see [`crate::LocalServer`]) rather than a phone's: it
    /// also gets what is for this computer's user only (the settings).
    pub admin: bool,
    /// Joining without a link (`/api/hello`, `/api/join`); `None` turns those away.
    pub door: Option<Arc<crate::door::Door>>,
    /// Notifications to browsers (`/api/push`); `None` where there are none to send.
    pub push: Option<Arc<crate::push::Push>>,
}

/// The routes: the API a phone or the web app uses, and `extra` ones (with the same
/// authentication) for whoever embeds the server.
pub fn router(state: AppState, extra: Router<AppState>) -> Router {
    let api = Router::new()
        .route("/api/snapshot", get(snapshot))
        .route("/api/sessions/{id}", get(session))
        .route("/api/sessions/{id}/worktree", get(worktree_status))
        .route("/api/sessions/{id}/changes", get(chat_changes))
        .route("/api/projects", get(projects))
        .route("/api/past_chats", get(past_chats))
        .route("/api/projects/files", get(project_files))
        .route("/api/projects/file", get(project_file))
        .route("/api/projects/find", get(project_find))
        .route("/api/images/{name}", get(image))
        .route("/api/sessions/{id}/artifacts/{entry}", get(artifact))
        .route("/api/sessions/{id}/files", get(chat_files))
        .route("/api/sessions/{id}/files.zip", get(chat_files_zip))
        .route("/api/sessions/{id}/design", get(design_page))
        .route("/api/command", post(command))
        .route("/api/push", get(push_key).post(push_on).delete(push_off))
        .route("/api/push/test", post(push_test))
        .route("/api/ws", get(ws_upgrade))
        .merge(extra)
        .route_layer(middleware::from_fn_with_state(state.clone(), require_auth));
    Router::new()
        .route("/", get(index))
        .route("/web/{tag}/{name}", get(crate::web::file))
        .route("/manifest.webmanifest", get(manifest))
        .route("/icon.svg", get(icon))
        .route("/icon.png", get(icon_png))
        .route("/sw.js", get(service_worker))
        .route("/api/hello", get(hello))
        .route("/api/join", post(join))
        .route("/api/join/{ticket}", get(join_check))
        .merge(api)
        .fallback(|| async { (StatusCode::NOT_FOUND, "not found") })
        .layer(middleware::from_fn(security_headers))
        .with_state(state)
}

async fn hello(State(st): State<AppState>) -> Response {
    match &st.door {
        Some(door) => Json(door.hello()).into_response(),
        None => (StatusCode::NOT_FOUND, "not found").into_response(),
    }
}

/// Another computer asks to join (see [`crate::door`]).
async fn join(State(st): State<AppState>, ConnectInfo(peer): ConnectInfo<SocketAddr>, Json(ask): Json<mothr_core::JoinAsk>) -> Response {
    let Some(door) = st.door.clone() else { return (StatusCode::NOT_FOUND, "not found").into_response() };
    Json(door.ask(ask, peer.ip(), &st.token).await).into_response()
}

async fn join_check(State(st): State<AppState>, Path(ticket): Path<String>) -> Response {
    let Some(door) = st.door.clone() else { return (StatusCode::NOT_FOUND, "not found").into_response() };
    let answer = door.check(&ticket, &st.token);
    if answer == mothr_core::JoinAnswer::Unknown {
        // Guessing tickets is slow.
        tokio::time::sleep(FAILURE_DELAY).await;
    }
    Json(answer).into_response()
}

async fn security_headers(req: Request, next: Next) -> Response {
    let mut res = next.run(req).await;
    let h = res.headers_mut();
    h.insert(
        "x-content-type-options",
        HeaderValue::from_static("nosniff"),
    );
    h.insert("referrer-policy", HeaderValue::from_static("no-referrer"));
    // An artifact's page sets its own (it is shown in a frame of the web app).
    h.entry("x-frame-options").or_insert(HeaderValue::from_static("DENY"));
    res
}

async fn require_auth(State(st): State<AppState>, req: Request, next: Next) -> Response {
    if auth::authorize(req.headers(), req.uri(), &st.token).is_some() {
        return next.run(req).await;
    }
    let peer = req
        .extensions()
        .get::<ConnectInfo<SocketAddr>>()
        .map(|c| c.0);
    tracing::warn!(
        "remote: unauthorized {} {} from {peer:?}",
        req.method(),
        req.uri().path()
    );
    tokio::time::sleep(FAILURE_DELAY).await;
    (
        StatusCode::UNAUTHORIZED,
        [(header::WWW_AUTHENTICATE, "Bearer")],
        Json(json!({ "ok": false, "error": "unauthorized" })),
    )
        .into_response()
}

fn is_https(headers: &HeaderMap) -> bool {
    let fwd = |name: &str| {
        headers
            .get(name)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
            .to_ascii_lowercase()
    };
    fwd("x-forwarded-proto").starts_with("https") || fwd("forwarded").contains("proto=https")
}

async fn index(State(st): State<AppState>, headers: HeaderMap, uri: Uri) -> Response {
    if let Some(presented) = auth::query_token(&uri) {
        if auth::constant_time_eq(presented.as_bytes(), st.token.as_bytes()) {
            let cookie = auth::session_cookie(&st.token, is_https(&headers));
            return (
                StatusCode::SEE_OTHER,
                [
                    (header::LOCATION, "/".to_string()),
                    (header::SET_COOKIE, cookie),
                    (header::CACHE_CONTROL, "no-store".to_string()),
                ],
            )
                .into_response();
        }
        tokio::time::sleep(FAILURE_DELAY).await;
        return login_page("That pairing token is not valid.");
    }
    if auth::authorize(&headers, &uri, &st.token).is_some() {
        return crate::web::page();
    }
    if !auth::presented_tokens(&headers, &uri).is_empty() {
        tokio::time::sleep(FAILURE_DELAY).await;
        return login_page("Your saved pairing is no longer valid. Pair again.");
    }
    login_page("")
}

fn login_page(message: &str) -> Response {
    // `message` is always one of our own static strings: no escaping needed.
    let body = LOGIN_HTML.replace("{{MESSAGE}}", message);
    (
        StatusCode::UNAUTHORIZED,
        [
            (header::CACHE_CONTROL, "no-store"),
            (header::CONTENT_SECURITY_POLICY, CSP),
        ],
        Html(body),
    )
        .into_response()
}

async fn manifest(State(st): State<AppState>, headers: HeaderMap, uri: Uri) -> Response {
    // Installed web apps on iOS do not share Safari's cookies, so authenticated clients get
    // a start URL that re-pairs on launch.
    let start_url = if auth::authorize(&headers, &uri, &st.token).is_some() {
        format!("/?token={}", st.token)
    } else {
        "/".into()
    };
    let icon = format!(
        "data:image/svg+xml,{}",
        ICON_SVG
            .replace('#', "%23")
            .replace('<', "%3C")
            .replace('>', "%3E")
    );
    let body = json!({
        "name": "Mothr",
        "short_name": "Mothr",
        "description": "Remote control for your coding agents",
        "start_url": start_url,
        "scope": "/",
        "display": "standalone",
        "background_color": "#0f1115",
        "theme_color": "#0f1115",
        "icons": [
            { "src": icon, "sizes": "any", "type": "image/svg+xml", "purpose": "any" },
            { "src": "/icon.svg", "sizes": "any", "type": "image/svg+xml", "purpose": "maskable" },
            { "src": "/icon.png", "sizes": "192x192", "type": "image/png", "purpose": "any" }
        ]
    });
    (
        [
            (header::CONTENT_TYPE, "application/manifest+json"),
            (header::CACHE_CONTROL, "no-store"),
        ],
        body.to_string(),
    )
        .into_response()
}

async fn icon() -> Response {
    (
        [
            (header::CONTENT_TYPE, "image/svg+xml"),
            (header::CACHE_CONTROL, "max-age=86400"),
        ],
        ICON_SVG,
    )
        .into_response()
}

async fn icon_png() -> Response {
    ([(header::CONTENT_TYPE, "image/png"), (header::CACHE_CONTROL, "max-age=86400")], ICON_PNG).into_response()
}

/// What shows notifications while the web app isn't open. It holds no secret: a browser looks for a
/// newer one on its own, without asking the page.
async fn service_worker() -> Response {
    let headers = [
        (header::CONTENT_TYPE, "text/javascript; charset=utf-8"),
        (header::CACHE_CONTROL, "no-cache"),
        (header::CONTENT_SECURITY_POLICY, "default-src 'none'; connect-src 'self'"),
    ];
    (headers, SERVICE_WORKER).into_response()
}

/// This server has nowhere to keep who to push to.
fn no_pushes() -> Response {
    refuse(StatusCode::NOT_FOUND, "this hub sends no notifications to browsers")
}

fn refuse(status: StatusCode, why: impl std::fmt::Display) -> Response {
    (status, Json(json!({ "ok": false, "error": why.to_string() }))).into_response()
}

fn push_done(done: anyhow::Result<()>) -> Response {
    match done {
        Ok(()) => Json(json!({ "ok": true })).into_response(),
        Err(e) => refuse(StatusCode::BAD_REQUEST, format!("{e:#}")),
    }
}

/// The key a browser subscribes with.
async fn push_key(State(st): State<AppState>) -> Response {
    let Some(push) = &st.push else { return no_pushes() };
    match push.public_key() {
        Ok(key) => Json(json!({ "key": key })).into_response(),
        Err(e) => refuse(StatusCode::INTERNAL_SERVER_ERROR, format!("{e:#}")),
    }
}

#[derive(Deserialize)]
struct PushOn {
    subscription: crate::push::Subscription,
    #[serde(default)]
    prefs: mothr_core::NotifyPrefs,
}

/// Send this browser what `prefs` say, from now on.
async fn push_on(State(st): State<AppState>, Json(on): Json<PushOn>) -> Response {
    let Some(push) = &st.push else { return no_pushes() };
    let done = push.subscribe(on.subscription, on.prefs, &st.token);
    if done.is_ok() && push.wants_inbox(&st.token) {
        let _ = st.hub.dispatch(AppCommand::WatchGithubInbox);
    }
    push_done(done)
}

#[derive(Deserialize)]
struct PushTo {
    endpoint: String,
}

async fn push_off(State(st): State<AppState>, Json(to): Json<PushTo>) -> Response {
    let Some(push) = &st.push else { return no_pushes() };
    push_done(push.unsubscribe(&to.endpoint).map(drop))
}

async fn push_test(State(st): State<AppState>, Json(to): Json<PushTo>) -> Response {
    let Some(push) = &st.push else { return no_pushes() };
    push_done(push.test(&to.endpoint, &st.token).await)
}

async fn snapshot(State(st): State<AppState>) -> Json<HubSnapshot> {
    Json(st.hub.snapshot())
}

async fn session(State(st): State<AppState>, Path(id): Path<SessionId>) -> Response {
    match st.hub.session(id) {
        Some(s) => Json(s).into_response(),
        None => (
            StatusCode::NOT_FOUND,
            Json(json!({ "ok": false, "error": "no such session" })),
        )
            .into_response(),
    }
}

/// What removing a chat's worktree would lose (changes not committed, commits only it has).
async fn worktree_status(State(st): State<AppState>, Path(id): Path<SessionId>) -> Response {
    let hub = st.hub.clone();
    browse(move || hub.worktree_status(id)).await
}

#[derive(Deserialize)]
struct ChangesParams {
    /// One file (relative to the checkout) with its patch; without it, the list of files.
    path: Option<String>,
    /// Only what isn't committed.
    #[serde(default)]
    uncommitted: bool,
    /// The list with every file's patch (one file's patch is `path`).
    #[serde(default)]
    patches: bool,
}

/// The files changed in a chat's checkout, read from git: the list with counts, or one file with
/// its patch. Fetched on demand: patches are too big for a snapshot.
async fn chat_changes(State(st): State<AppState>, Path(id): Path<SessionId>, Query(q): Query<ChangesParams>) -> Response {
    let hub = st.hub.clone();
    browse(move || hub.chat_changes(id, ChangesQuery { patches: q.patches || q.path.is_some(), only: q.path.as_deref(), uncommitted: q.uncommitted })).await
}

#[derive(Deserialize)]
struct PastChatsQuery {
    agent: mothr_core::AgentKind,
}

/// The conversations an agent keeps on its own.
async fn past_chats(State(st): State<AppState>, Query(q): Query<PastChatsQuery>) -> Response {
    let hub = st.hub.clone();
    browse(move || hub.past_chats(q.agent)).await
}

/// Serve a stored image (agent output or pasted screenshot) by file name. Only raster files
/// directly inside Mothr's images folder are reachable; the name can't carry a path.
async fn image(Path(name): Path<String>) -> Response {
    let mime = match name.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase()).as_deref() {
        Some("png") => "image/png",
        Some("jpg" | "jpeg") => "image/jpeg",
        Some("gif") => "image/gif",
        Some("webp") => "image/webp",
        _ => return StatusCode::NOT_FOUND.into_response(),
    };
    if name.starts_with('.') || name.contains(['/', '\\', '\0']) {
        return StatusCode::NOT_FOUND.into_response();
    }
    match tokio::fs::read(mothr_core::images_dir().join(&name)).await {
        Ok(bytes) => (
            [
                (header::CONTENT_TYPE, mime),
                (header::CACHE_CONTROL, "private, max-age=86400"),
                (header::CONTENT_SECURITY_POLICY, "default-src 'none'; sandbox"),
            ],
            bytes,
        )
            .into_response(),
        Err(_) => StatusCode::NOT_FOUND.into_response(),
    }
}

#[derive(Deserialize)]
struct ArtifactQuery {
    /// An earlier state, counting from 1; the file as it is now when missing.
    version: Option<usize>,
    /// What to make of it (`pdf`, `docx`, `pptx`, `html`, `source`); the file itself when missing.
    format: Option<String>,
    /// Send it as a download.
    #[serde(default)]
    download: bool,
}

/// What the agent made in a chat, by the entry that records it: the file, or an export of it.
/// Only files registered as artifacts of that chat are reachable; the request names no path.
async fn artifact(State(st): State<AppState>, Path((id, entry)): Path<(SessionId, String)>, Query(q): Query<ArtifactQuery>) -> Response {
    let not_found = |why: &str| (StatusCode::NOT_FOUND, Json(json!({ "ok": false, "error": why }))).into_response();
    let Some(session) = st.hub.session(id) else { return not_found("no such session") };
    let Some(found) = session.file(&entry).filter(|f| !f.is_link()) else { return not_found("no such artifact") };
    // A file the agent only wrote was never checked: it may lead to something that isn't for showing.
    if found.origin == mothr_core::FileOrigin::Written && !std::fs::canonicalize(&found.path).is_ok_and(|p| mothr_core::showable(&p)) {
        return not_found("the file is gone from the computer");
    }
    let mothr_core::ChatFile { title, kind, path: live, versions, .. } = found;
    let file = match q.version {
        Some(v) if v >= 1 && v <= versions.len() => versions[v - 1].file.clone(),
        Some(_) => return not_found("no such version"),
        None => live.clone(),
    };
    let format = match q.format.as_deref() {
        None => mothr_core::ArtifactFormat::Source,
        Some(f) => match mothr_core::ArtifactFormat::from_id(f).filter(|f| kind.formats().contains(f)) {
            Some(f) => f,
            None => return (StatusCode::BAD_REQUEST, Json(json!({ "ok": false, "error": "that format isn't offered for this file" }))).into_response(),
        },
    };
    let base = live.parent().map(|p| p.to_path_buf()).unwrap_or_default();
    let name = mothr_artifacts::file_name(&title, format, &live);
    let mime = format.mime(&file);
    let made = tokio::task::spawn_blocking(move || mothr_artifacts::export(kind, &file, &base, &title, format)).await;
    match made {
        Ok(Ok(bytes)) => {
            let mut res = ([(header::CONTENT_TYPE, mime)], bytes).into_response();
            let h = res.headers_mut();
            // Pages and pictures of an agent run in a sandbox of their own: no scripts reach the
            // web app, and an HTML artifact may only be framed by it.
            h.insert(header::CONTENT_SECURITY_POLICY, HeaderValue::from_static("sandbox allow-scripts allow-popups allow-forms"));
            h.insert("x-frame-options", HeaderValue::from_static("SAMEORIGIN"));
            h.insert(header::CACHE_CONTROL, HeaderValue::from_static("private, no-store"));
            if q.download {
                let safe: String = name.chars().filter(|c| !matches!(c, '"' | '\\' | '\r' | '\n')).collect();
                if let Ok(v) = HeaderValue::from_str(&format!("attachment; filename=\"{safe}\"")) {
                    h.insert(header::CONTENT_DISPOSITION, v);
                }
            }
            res
        }
        Ok(Err(e)) if mothr_artifacts::is_missing(&e) => not_found("the file is gone from the computer"),
        Ok(Err(e)) => (StatusCode::BAD_REQUEST, Json(json!({ "ok": false, "error": format!("{e:#}") }))).into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({ "ok": false, "error": e.to_string() }))).into_response(),
    }
}

/// Every file a chat and its subagents made for the user (a phone or browser holds only part of the
/// transcript, so it can't work this out itself).
async fn chat_files(State(st): State<AppState>, Path(id): Path<SessionId>) -> Response {
    match tokio::task::spawn_blocking(move || st.hub.chat_files(id)).await {
        Ok(Ok(files)) => Json(files).into_response(),
        Ok(Err(e)) => (StatusCode::NOT_FOUND, Json(json!({ "ok": false, "error": e.to_string() }))).into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({ "ok": false, "error": e.to_string() }))).into_response(),
    }
}

/// The most a chat's files may come to together to be sent as one zip.
const MAX_ZIP_BYTES: u64 = 200 * 1024 * 1024;

/// All of a chat's files in one zip.
async fn chat_files_zip(State(st): State<AppState>, Path(id): Path<SessionId>) -> Response {
    let made = tokio::task::spawn_blocking(move || {
        let files: Vec<_> = st.hub.chat_files(id)?.into_iter().filter(|f| !f.is_link() && !f.missing).collect();
        anyhow::ensure!(files.iter().filter_map(|f| f.size).sum::<u64>() <= MAX_ZIP_BYTES, "The files are too large together. Download them one by one.");
        mothr_artifacts::zip(&files.into_iter().map(|f| (f.name(), f.path)).collect::<Vec<_>>())
    })
    .await;
    match made {
        Ok(Ok(bytes)) => ([(header::CONTENT_TYPE, "application/zip"), (header::CACHE_CONTROL, "private, no-store"), (header::CONTENT_DISPOSITION, "attachment; filename=\"files.zip\"")], bytes).into_response(),
        Ok(Err(e)) => (StatusCode::BAD_REQUEST, Json(json!({ "ok": false, "error": format!("{e:#}") }))).into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({ "ok": false, "error": e.to_string() }))).into_response(),
    }
}

/// A design made as Mothr design files, as one self-contained page (the same HTML export the
/// desktop makes, without its fonts and icons): for the web app and the phone, which can't
/// reach the desktop's live Storybook. A design made in Claude Design has claude.ai pages instead.
async fn design_page(State(st): State<AppState>, Path(id): Path<SessionId>) -> Response {
    let not_found = |why: &str| (StatusCode::NOT_FOUND, Json(json!({ "ok": false, "error": why }))).into_response();
    let Some(session) = st.hub.session(id) else { return not_found("no such session") };
    if session.meta.kind != mothr_core::SessionKind::Design || session.meta.design_engine == Some(mothr_core::DesignEngine::ClaudeDesign) {
        return not_found("this chat has no design files");
    }
    let (project, name) = (session.meta.project.clone(), session.meta.project_name());
    let page = tokio::task::spawn_blocking(move || {
        let doc = mothr_design::load(&project);
        (!doc.is_empty()).then(|| mothr_design::export::export_html(&doc, &name, &mothr_design::export::ExportAssets::default()))
    })
    .await;
    match page {
        Ok(Some(html)) => {
            let mut res = ([(header::CONTENT_TYPE, "text/html; charset=utf-8")], html).into_response();
            let h = res.headers_mut();
            h.insert(header::CONTENT_SECURITY_POLICY, HeaderValue::from_static("sandbox allow-scripts allow-popups"));
            h.insert("x-frame-options", HeaderValue::from_static("SAMEORIGIN"));
            h.insert(header::CACHE_CONTROL, HeaderValue::from_static("private, no-store"));
            res
        }
        Ok(None) => not_found("the design has no content yet"),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({ "ok": false, "error": e.to_string() }))).into_response(),
    }
}

#[derive(Deserialize)]
struct ProjectsQuery {
    #[serde(default)]
    q: String,
    limit: Option<usize>,
}

async fn projects(State(st): State<AppState>, Query(q): Query<ProjectsQuery>) -> Response {
    let limit = q.limit.unwrap_or(20).clamp(1, 2000);
    let hub = st.hub.clone();
    match tokio::task::spawn_blocking(move || hub.search_projects(&q.q, limit)).await {
        Ok(hits) => Json(hits).into_response(),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "ok": false, "error": e.to_string() })),
        )
            .into_response(),
    }
}

#[derive(Deserialize)]
struct BrowseQuery {
    /// The project's absolute path.
    project: std::path::PathBuf,
    /// Relative to the project root, `/`-separated.
    #[serde(default)]
    path: String,
    #[serde(default)]
    q: String,
    limit: Option<usize>,
}

/// Run a blocking project-browsing call and turn its result into a response.
async fn browse<T: Serialize + Send + 'static>(
    f: impl FnOnce() -> anyhow::Result<T> + Send + 'static,
) -> Response {
    match tokio::task::spawn_blocking(f).await {
        Ok(Ok(v)) => Json(v).into_response(),
        Ok(Err(e)) => (StatusCode::BAD_REQUEST, Json(json!({ "ok": false, "error": format!("{e:#}") }))).into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({ "ok": false, "error": e.to_string() }))).into_response(),
    }
}

/// One folder of a project.
async fn project_files(State(st): State<AppState>, Query(q): Query<BrowseQuery>) -> Response {
    let hub = st.hub.clone();
    browse(move || hub.list_dir(&q.project, &q.path)).await
}

/// One file of a project.
async fn project_file(State(st): State<AppState>, Query(q): Query<BrowseQuery>) -> Response {
    let hub = st.hub.clone();
    browse(move || hub.read_file(&q.project, &q.path)).await
}

/// Fuzzy-find files of a project.
async fn project_find(State(st): State<AppState>, Query(q): Query<BrowseQuery>) -> Response {
    let hub = st.hub.clone();
    let limit = q.limit.unwrap_or(50).clamp(1, 200);
    browse(move || hub.find_files(&q.project, &q.q, limit)).await
}

#[derive(Debug, Serialize, Default)]
pub struct CommandReply {
    pub ok: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub session_id: Option<SessionId>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

async fn dispatch(hub: &Arc<dyn HubApi>, cmd: AppCommand) -> CommandReply {
    let hub = hub.clone();
    // The hub API is synchronous; keep it off the async workers.
    match tokio::task::spawn_blocking(move || hub.dispatch(cmd)).await {
        Ok(Ok(session_id)) => CommandReply {
            ok: true,
            session_id,
            error: None,
        },
        Ok(Err(e)) => CommandReply {
            ok: false,
            session_id: None,
            error: Some(format!("{e:#}")),
        },
        Err(e) => CommandReply {
            ok: false,
            session_id: None,
            error: Some(format!("dispatch panicked: {e}")),
        },
    }
}

async fn command(State(st): State<AppState>, body: Bytes) -> Response {
    let cmd: AppCommand = match serde_json::from_slice(&body) {
        Ok(c) => c,
        Err(e) => {
            let reply = CommandReply {
                ok: false,
                session_id: None,
                error: Some(format!("invalid command: {e}")),
            };
            return (StatusCode::BAD_REQUEST, Json(reply)).into_response();
        }
    };
    let reply = dispatch(&st.hub, cmd).await;
    let code = if reply.ok {
        StatusCode::OK
    } else {
        StatusCode::UNPROCESSABLE_ENTITY
    };
    (code, Json(reply)).into_response()
}

// ---------------------------------------------------------------------------------------------
// WebSocket

#[derive(Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum ServerMsg<'a> {
    Snapshot {
        data: &'a HubSnapshot,
        #[serde(skip_serializing_if = "Option::is_none")]
        computer: Option<&'a str>,
        /// The chats are outlines; the client asks for the transcripts it shows.
        #[serde(skip_serializing_if = "std::ops::Not::not")]
        on_demand: bool,
    },
    Event { data: &'a HubEvent },
    /// A page of a chat's transcript. The newest one carries `state` (the chat, its entries
    /// left out); one without it goes before the entries the client already has.
    Transcript {
        session_id: SessionId,
        #[serde(skip_serializing_if = "Option::is_none")]
        state: Option<&'a SessionState>,
        entries: &'a [Box<RawValue>],
        /// What's above this page; absent when it reaches the top.
        #[serde(skip_serializing_if = "Option::is_none")]
        unloaded: Option<&'a Unloaded>,
    },
}

/// A page of transcript holds at most this much and this many entries, unless one entry alone
/// is larger.
const PAGE_BYTES: usize = 256 << 10;
const PAGE_ENTRIES: usize = 80;

/// `on_demand`: send chats as [`SessionState::outline`]s.
fn snapshot_msg(st: &AppState, mut data: HubSnapshot, on_demand: bool) -> Message {
    if on_demand {
        for s in &mut data.sessions {
            *s = s.outline();
        }
    }
    encode(&ServerMsg::Snapshot {
        data: &data,
        computer: st.computer.as_deref(),
        on_demand,
    })
}

fn event_msg(mut event: HubEvent, on_demand: bool) -> Message {
    // A chat can arrive with a long history (a past chat picked up again).
    if on_demand && let HubEvent::SessionCreated { state } = &mut event {
        **state = state.outline();
    }
    encode(&ServerMsg::Event { data: &event })
}

/// The page of a chat's transcript that ends before the entry `before`. Without it (or when
/// history has changed and it is gone), the newest page, with the chat itself.
fn transcript_msg(mut state: SessionState, before: Option<&str>) -> Message {
    let older = before.and_then(|id| state.entries.iter().position(|e| e.id() == id));
    let end = older.unwrap_or(state.entries.len());
    // The newest page reaches back to every unanswered request: the status depends on them.
    let reach = match older {
        Some(_) => end,
        None => state.entries.iter().position(Entry::is_pending_input).unwrap_or(end),
    };
    let (mut start, mut size, mut page) = (end, 0, vec![]);
    for entry in state.entries[..end].iter().rev() {
        let Ok(json) = serde_json::value::to_raw_value(entry) else { break };
        let full = page.len() >= PAGE_ENTRIES || size + json.get().len() > PAGE_BYTES;
        if full && !page.is_empty() && start <= reach {
            break;
        }
        size += json.get().len();
        page.push(json);
        start -= 1;
    }
    page.reverse();
    let unloaded = state.unloaded_before(start);
    state.entries.clear();
    encode(&ServerMsg::Transcript {
        session_id: state.meta.id,
        state: older.is_none().then_some(&state),
        entries: &page,
        unloaded: unloaded.as_ref(),
    })
}

#[derive(Deserialize)]
struct WsQuery {
    /// `on_demand`: outlines first, transcripts when asked for. Absent (older apps): every
    /// transcript in the snapshot.
    transcripts: Option<String>,
    /// `desktop`: a Mothr desktop app, which also gets the settings.
    client: Option<String>,
}

async fn ws_upgrade(State(st): State<AppState>, Query(q): Query<WsQuery>, ws: WebSocketUpgrade) -> Response {
    let on_demand = q.transcripts.as_deref() == Some("on_demand");
    let desktop = q.client.as_deref() == Some("desktop");
    ws.max_message_size(4 << 20)
        .on_upgrade(move |socket| client_loop(st, socket, on_demand, desktop))
}

/// Keeps `connected_clients` in the status accurate for the lifetime of a socket.
struct ClientGuard(watch::Sender<RemoteStatus>);

impl ClientGuard {
    fn new(status: &watch::Sender<RemoteStatus>) -> Self {
        status.send_modify(|s| s.connected_clients += 1);
        Self(status.clone())
    }
}

impl Drop for ClientGuard {
    fn drop(&mut self) {
        self.0
            .send_modify(|s| s.connected_clients = s.connected_clients.saturating_sub(1));
    }
}

fn encode(msg: &ServerMsg<'_>) -> Message {
    Message::Text(serde_json::to_string(msg).unwrap_or_default().into())
}

async fn client_loop(st: AppState, socket: WebSocket, on_demand: bool, desktop: bool) {
    let _guard = ClientGuard::new(&st.status);
    let (mut sink, mut stream) = socket.split();
    // Snapshot and subscribe atomically so no event is lost or applied twice.
    let (initial, mut events) = st.hub.snapshot_and_subscribe();
    if sink
        .send(snapshot_msg(&st, initial, on_demand))
        .await
        .is_err()
    {
        return;
    }
    let (reply_tx, mut reply_rx) = mpsc::unbounded_channel::<Message>();
    let mut ping = tokio::time::interval_at(tokio::time::Instant::now() + PING_EVERY, PING_EVERY);
    let mut shutdown = st.shutdown.clone();

    'connected: loop {
        let outgoing = tokio::select! {
            ev = events.recv() => match ev {
                // The settings are for the desktop's own connection: they hold the remote token.
                Ok(HubEvent::Settings { .. }) if !(st.admin || desktop) => continue,
                Ok(ev) => vec![event_msg(ev, on_demand)],
                Err(broadcast::error::RecvError::Lagged(n)) => {
                    tracing::debug!("remote client lagged by {n} events; resending snapshot");
                    vec![resync(&st, &mut events, on_demand)]
                }
                Err(broadcast::error::RecvError::Closed) => break,
            },
            Some(reply) = reply_rx.recv() => vec![reply],
            msg = stream.next() => {
                let ask = match msg {
                    Some(Ok(Message::Text(text))) => handle_client_message(&st, text.as_str(), &reply_tx),
                    Some(Ok(Message::Binary(bytes))) => handle_client_message(&st, &String::from_utf8_lossy(&bytes), &reply_tx),
                    Some(Ok(Message::Close(_))) | Some(Err(_)) | None => break,
                    Some(Ok(_)) => continue, // ping/pong are handled by the library
                };
                let Some(ask) = ask else { continue };
                answer(&st, ask, &mut events, on_demand)
            },
            _ = ping.tick() => vec![Message::Ping(Bytes::new())],
            _ = crate::stopped(&mut shutdown) => {
                let _ = sink
                    .send(Message::Close(Some(CloseFrame { code: 1001, reason: "server stopping".into() })))
                    .await;
                break;
            }
        };
        for message in outgoing {
            if sink.send(message).await.is_err() {
                break 'connected;
            }
        }
    }
}

/// A fresh snapshot, with `events` moved to the point it was taken.
fn resync(st: &AppState, events: &mut broadcast::Receiver<HubEvent>, on_demand: bool) -> Message {
    let (snapshot, rx) = st.hub.snapshot_and_subscribe();
    *events = rx;
    snapshot_msg(st, snapshot, on_demand)
}

/// A request answered in step with the event stream, so it can't be handled off to the side.
enum Ask {
    Snapshot { id: serde_json::Value },
    Transcript { id: serde_json::Value, session: SessionId, before: Option<String> },
}

fn answer(st: &AppState, ask: Ask, events: &mut broadcast::Receiver<HubEvent>, on_demand: bool) -> Vec<Message> {
    match ask {
        Ask::Snapshot { id } => vec![resync(st, events, on_demand), ack(id, CommandReply { ok: true, ..Default::default() })],
        Ask::Transcript { id, session, before } => {
            let (queued, state) = st.hub.session_in_step(session, events);
            // Fallen behind: start over, and the client asks again.
            let Some(queued) = queued else {
                return vec![resync(st, events, on_demand), ack(id, CommandReply { ok: true, ..Default::default() })];
            };
            let mut out: Vec<Message> = queued.into_iter().map(|e| event_msg(e, on_demand)).collect();
            match state {
                Some(state) => {
                    out.push(transcript_msg(state, before.as_deref()));
                    out.push(ack(id, CommandReply { ok: true, ..Default::default() }));
                }
                None => out.push(fail(id, "no such session".into())),
            }
            out
        }
    }
}

fn ack(id: serde_json::Value, r: CommandReply) -> Message {
    let mut v = json!({ "type": "ack", "id": id, "ok": r.ok });
    if let Some(sid) = r.session_id {
        v["session_id"] = json!(sid);
    }
    if let Some(e) = r.error {
        v["error"] = json!(e);
    }
    Message::Text(v.to_string().into())
}

fn fail(id: serde_json::Value, e: String) -> Message {
    ack(
        id,
        CommandReply {
            ok: false,
            session_id: None,
            error: Some(e),
        },
    )
}

/// Client messages: `{"id": n, "command": AppCommand}`, `{"id": n, "op": "snapshot"}`,
/// `{"id": n, "op": "transcript", "session_id": id, "before": entry id (optional)}` or a bare
/// AppCommand. Every message gets an `ack` (snapshot and transcript requests get what they asked
/// for first).
fn handle_client_message(st: &AppState, text: &str, reply: &mpsc::UnboundedSender<Message>) -> Option<Ask> {
    let value: serde_json::Value = match serde_json::from_str(text) {
        Ok(v) => v,
        Err(e) => {
            let _ = reply.send(fail(serde_json::Value::Null, format!("invalid JSON: {e}")));
            return None;
        }
    };
    let (id, command) = if value.get("type").is_some() {
        (serde_json::Value::Null, value)
    } else {
        let id = value.get("id").cloned().unwrap_or(serde_json::Value::Null);
        match value.get("op").and_then(|o| o.as_str()) {
            Some("snapshot") => return Some(Ask::Snapshot { id }),
            Some("transcript") => {
                return match value.get("session_id").and_then(|s| SessionId::deserialize(s).ok()) {
                    Some(session) => {
                        let before = value.get("before").and_then(|b| b.as_str()).map(str::to_string);
                        Some(Ask::Transcript { id, session, before })
                    }
                    None => {
                        let _ = reply.send(fail(id, "expected a \"session_id\"".into()));
                        None
                    }
                };
            }
            _ => {}
        }
        match value.get("command") {
            Some(c) => (id, c.clone()),
            None => {
                let _ = reply.send(fail(id, "expected {\"id\", \"command\"}".into()));
                return None;
            }
        }
    };
    let cmd: AppCommand = match serde_json::from_value(command) {
        Ok(c) => c,
        Err(e) => {
            let _ = reply.send(fail(id, format!("invalid command: {e}")));
            return None;
        }
    };
    // Keystrokes must reach the shell in the order they were typed, so terminal input and
    // resizes run right here, in arrival order (they only queue bytes for the pty).
    if matches!(cmd, AppCommand::TerminalInput { .. } | AppCommand::TerminalResize { .. }) {
        let r = match st.hub.dispatch(cmd) {
            Ok(session_id) => CommandReply { ok: true, session_id, error: None },
            Err(e) => CommandReply { ok: false, session_id: None, error: Some(format!("{e:#}")) },
        };
        let _ = reply.send(ack(id, r));
        return None;
    }
    let hub = st.hub.clone();
    let reply = reply.clone();
    tokio::spawn(async move {
        let r = dispatch(&hub, cmd).await;
        let _ = reply.send(ack(id, r));
    });
    None
}
