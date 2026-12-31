//! The public server for shared files.
//!
//! It is a server of its own, on a loopback port of its own, that knows only the files with a link
//! ([`ShareSource`]): the control API, the web app and the pairing token aren't in it, so nothing
//! that reaches it can reach them. [`carry`] puts that port on the internet while something is
//! shared.
//!
//! What a visitor gets: a page of ours (no scripts, a strict policy) with the title, the downloads
//! and the shared file in a frame. A page an agent made runs in a sandbox with an origin of its
//! own. Without the secret in the address there is nothing but the same "doesn't work" page.

mod carry;
mod page;

pub use carry::usable;

use crate::auth::{self, constant_time_eq};
use crate::tunnel::TunnelAvailability;
use axum::Router;
use axum::body::{Body, Bytes};
use axum::extract::{DefaultBodyLimit, Path, Request, State};
use axum::http::{HeaderMap, HeaderName, HeaderValue, Method, StatusCode, header};
use axum::middleware::{self, Next};
use axum::response::{Html, IntoResponse, Response};
use axum::routing::get;
use mothr_core::{ArtifactKind, ShareSource, ShareVia, SharedFile, SharedPage, SharingStatus};
use parking_lot::Mutex;
use std::collections::HashMap;
use std::net::{Ipv4Addr, SocketAddr};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::net::TcpListener;
use tokio::sync::watch;
use tokio::task::JoinHandle;

const COOKIE: &str = "mothr_share";
/// Wrong passwords that cost nothing but [`auth::FAILURE_DELAY`]; after them each one makes the
/// next wait longer.
const FREE_TRIES: u32 = 5;
const LONGEST_WAIT: Duration = Duration::from_secs(120);

/// Wrong passwords of one share.
#[derive(Default)]
struct Tries {
    failed: u32,
    /// One guess is checked at a time.
    checking: bool,
    next: Option<Instant>,
}

#[derive(Clone)]
struct ShareState {
    source: Arc<dyn ShareSource>,
    tries: Arc<Mutex<HashMap<String, Tries>>>,
}

/// The public server and the tunnel in front of it.
pub struct ShareServer {
    addr: SocketAddr,
    status: watch::Receiver<SharingStatus>,
    shutdown: watch::Sender<bool>,
    server: Option<JoinHandle<()>>,
    carrier: Option<JoinHandle<()>>,
}

impl ShareServer {
    /// Start serving `source`, and put it on the internet with `via`. Must be called from within a
    /// tokio runtime.
    pub async fn start(source: Arc<dyn ShareSource>, via: ShareVia, programs: TunnelAvailability) -> anyhow::Result<Self> {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await?;
        let addr = listener.local_addr()?;
        let (shutdown, _) = watch::channel(false);
        let (status_tx, status) = watch::channel(SharingStatus { phase: mothr_core::SharingPhase::Starting, ..Default::default() });
        let app = router(source);
        let mut stop = shutdown.subscribe();
        let server = tokio::spawn(async move {
            let served = axum::serve(listener, app)
                .with_graceful_shutdown(async move { crate::stopped(&mut stop).await })
                .await;
            if let Err(e) = served {
                tracing::error!("the server for shared files failed: {e}");
            }
        });
        let carrier = tokio::spawn(carry::carry(via, programs, addr.port(), status_tx, shutdown.subscribe()));
        Ok(Self { addr, status, shutdown, server: Some(server), carrier: Some(carrier) })
    }

    pub fn local_addr(&self) -> SocketAddr {
        self.addr
    }

    pub fn subscribe(&self) -> watch::Receiver<SharingStatus> {
        self.status.clone()
    }

    /// Take the links off the internet and stop serving.
    pub async fn stop(mut self) {
        let _ = self.shutdown.send(true);
        if let Some(task) = self.carrier.take() {
            let _ = tokio::time::timeout(Duration::from_secs(5), task).await;
        }
        if let Some(mut task) = self.server.take()
            && tokio::time::timeout(Duration::from_secs(2), &mut task).await.is_err()
        {
            task.abort();
        }
    }
}

impl Drop for ShareServer {
    fn drop(&mut self) {
        let _ = self.shutdown.send(true);
        if let Some(task) = self.server.take() {
            task.abort();
        }
    }
}

/// The routes of the public server: all there are.
pub fn router(source: Arc<dyn ShareSource>) -> Router {
    let state = ShareState { source, tries: Default::default() };
    Router::new()
        .route("/s/{token}", get(open).post(unlock))
        .route("/s/{token}/view", get(view))
        .route("/s/{token}/file/{n}", get(file))
        .route("/robots.txt", get(|| async { "User-agent: *\nDisallow: /\n" }))
        .fallback(|| async { gone() })
        .layer(DefaultBodyLimit::max(4096))
        .layer(middleware::from_fn(headers))
        .with_state(state)
}

/// Headers of every answer; the ones a handler set stay.
async fn headers(req: Request, next: Next) -> Response {
    let mut res = next.run(req).await;
    let h = res.headers_mut();
    for (name, value) in [
        ("content-security-policy", page::POLICY),
        ("x-content-type-options", "nosniff"),
        ("referrer-policy", "no-referrer"),
        ("cache-control", "private, no-store"),
        ("x-robots-tag", "noindex, nofollow, noarchive"),
        ("x-frame-options", "DENY"),
        ("cross-origin-opener-policy", "same-origin"),
        ("cross-origin-resource-policy", "same-origin"),
        ("permissions-policy", "camera=(), microphone=(), geolocation=(), payment=(), usb=()"),
    ] {
        h.entry(HeaderName::from_static(name)).or_insert(HeaderValue::from_static(value));
    }
    res
}

/// An address that never was, one that ended and one that is mistyped look the same.
fn gone() -> Response {
    (StatusCode::NOT_FOUND, Html(page::message("This link doesn't work", "It may have ended, or the address isn't complete. Ask whoever sent it for a new one."))).into_response()
}

fn cookie(headers: &HeaderMap) -> Option<&str> {
    headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(';'))
        .filter_map(|kv| kv.trim().split_once('='))
        .find(|(k, _)| *k == COOKIE)
        .map(|(_, v)| v)
}

/// The share needs no password, or this browser gave it.
fn may_see(page: &SharedPage, headers: &HeaderMap) -> bool {
    match &page.unlock {
        None => true,
        Some(unlock) => cookie(headers).is_some_and(|c| constant_time_eq(c.as_bytes(), unlock.as_bytes())),
    }
}

async fn open(State(st): State<ShareState>, Path(token): Path<String>, headers: HeaderMap) -> Response {
    let Some(page) = st.source.page(&token) else { return gone() };
    if !may_see(&page, &headers) {
        return Html(page::password(&token, None)).into_response();
    }
    Html(page::page(&token, &page)).into_response()
}

/// The password form.
async fn unlock(State(st): State<ShareState>, Path(token): Path<String>, body: Bytes) -> Response {
    let Some(page) = st.source.page(&token) else { return gone() };
    let there = [(header::LOCATION, format!("/s/{token}"))];
    let Some(unlock) = page.unlock.clone() else { return (StatusCode::SEE_OTHER, there).into_response() };
    let given = std::str::from_utf8(&body).ok().and_then(|b| auth::query_param(b, "password")).unwrap_or_default();

    let wait = {
        let mut tries = st.tries.lock();
        let t = tries.entry(page.id.clone()).or_default();
        let wait = t.next.and_then(|n| n.checked_duration_since(Instant::now())).or(t.checking.then_some(Duration::from_secs(1)));
        t.checking |= wait.is_none();
        wait
    };
    if let Some(wait) = wait {
        let secs = wait.as_secs().max(1);
        let text = format!("Too many tries. Try again in {secs} second{}.", if secs == 1 { "" } else { "s" });
        return (StatusCode::TOO_MANY_REQUESTS, [(header::RETRY_AFTER, secs.to_string())], Html(page::password(&token, Some(&text)))).into_response();
    }
    // Runs to its end even if the visitor hangs up: hanging up must not skip the count.
    let (source, tries, id) = (st.source.clone(), st.tries.clone(), page.id.clone());
    let right = tokio::spawn(async move {
        let (s, i) = (source, id.clone());
        let right = tokio::task::spawn_blocking(move || s.check_password(&i, &given)).await.unwrap_or(false);
        if !right {
            tokio::time::sleep(auth::FAILURE_DELAY).await;
        }
        let mut tries = tries.lock();
        if right {
            tries.remove(&id);
        } else {
            let t = tries.entry(id).or_default();
            t.checking = false;
            t.failed += 1;
            t.next = wait_after(t.failed).map(|w| Instant::now() + w);
        }
        right
    })
    .await
    .unwrap_or(false);
    if !right {
        return (StatusCode::UNAUTHORIZED, Html(page::password(&token, Some("That isn't the password.")))).into_response();
    }
    // Only for this share, out of reach of scripts, and only ever over HTTPS.
    let cookie = format!("{COOKIE}={unlock}; Path=/s/{token}; HttpOnly; Secure; SameSite=Lax");
    (StatusCode::SEE_OTHER, there, [(header::SET_COOKIE, cookie)]).into_response()
}

/// How long the next guess has to wait after `failed` wrong ones.
fn wait_after(failed: u32) -> Option<Duration> {
    let over = failed.checked_sub(FREE_TRIES)?;
    Some(Duration::from_secs(2u64.saturating_pow(over.min(10))).min(LONGEST_WAIT))
}

/// The shared file itself, for the frame of [`open`].
async fn view(State(st): State<ShareState>, Path(token): Path<String>, method: Method, headers: HeaderMap) -> Response {
    let Some(page) = st.source.page(&token).filter(|p| may_see(p, &headers)) else { return gone() };
    let Some(shown) = &page.view else { return gone() };
    let Some(mut res) = send(shown).await else { return gone() };
    let h = res.headers_mut();
    h.insert(header::CONTENT_SECURITY_POLICY, HeaderValue::from_static(page::view_policy(page.kind, &shown.mime)));
    h.insert(header::X_FRAME_OPTIONS, HeaderValue::from_static("SAMEORIGIN"));
    if method == Method::GET {
        // The page alone doesn't count: chat apps fetch that for a preview.
        st.source.opened(&page.id);
    }
    res
}

async fn file(State(st): State<ShareState>, Path((token, n)): Path<(String, usize)>, method: Method, headers: HeaderMap) -> Response {
    let Some(page) = st.source.page(&token).filter(|p| may_see(p, &headers)) else { return gone() };
    let Some(wanted) = page.downloads.get(n) else { return gone() };
    let Some(mut res) = send(wanted).await else { return gone() };
    res.headers_mut().insert(header::CONTENT_DISPOSITION, attachment(&wanted.name));
    if method == Method::GET && page.view.is_none() {
        st.source.opened(&page.id);
    }
    res
}

/// A file, read as it is sent: a slow visitor doesn't hold all of it in memory.
async fn send(f: &SharedFile) -> Option<Response> {
    let open = tokio::fs::File::open(&f.path).await.ok()?;
    let len = open.metadata().await.ok()?.len();
    let body = futures::stream::unfold(open, |mut open| async move {
        use tokio::io::AsyncReadExt as _;
        let mut buf = vec![0; 64 * 1024];
        match open.read(&mut buf).await {
            Ok(0) => None,
            Ok(n) => {
                buf.truncate(n);
                Some((Ok(Bytes::from(buf)), open))
            }
            Err(e) => Some((Err(e), open)),
        }
    });
    let mime = HeaderValue::from_str(&f.mime).unwrap_or(HeaderValue::from_static("application/octet-stream"));
    let mut res = Body::from_stream(body).into_response();
    res.headers_mut().insert(header::CONTENT_TYPE, mime);
    res.headers_mut().insert(header::CONTENT_LENGTH, len.into());
    Some(res)
}

fn attachment(name: &str) -> HeaderValue {
    let plain: String = name.chars().map(|c| if c.is_ascii_alphanumeric() || " -_.()".contains(c) { c } else { '_' }).collect();
    let exact: String = name.bytes().map(|b| if b.is_ascii_alphanumeric() || b"-_.".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") }).collect();
    HeaderValue::from_str(&format!("attachment; filename=\"{plain}\"; filename*=UTF-8''{exact}")).unwrap_or(HeaderValue::from_static("attachment"))
}

/// Whether a browser shows `kind` as a picture rather than in a frame.
fn is_picture(kind: ArtifactKind, mime: &str) -> bool {
    kind == ArtifactKind::Image && mime.starts_with("image/")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn guessing_gets_slower() {
        assert_eq!(wait_after(1), None);
        assert_eq!(wait_after(5), Some(Duration::from_secs(1)));
        assert_eq!(wait_after(8), Some(Duration::from_secs(8)));
        assert_eq!(wait_after(4000), Some(LONGEST_WAIT));
    }

    #[test]
    fn download_names_are_safe_and_exact() {
        assert_eq!(attachment("Q3 plan.pdf").to_str().unwrap(), "attachment; filename=\"Q3 plan.pdf\"; filename*=UTF-8''Q3%20plan.pdf");
        let odd = attachment("a\"\r\nX: é.md");
        assert_eq!(odd.to_str().unwrap(), "attachment; filename=\"a___X_ _.md\"; filename*=UTF-8''a%22%0D%0AX%3A%20%C3%A9.md");
    }
}
