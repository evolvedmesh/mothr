//! Mothr remote control.
//!
//! Serves an authenticated HTTP + WebSocket API on top of [`mothr_core::HubApi`] together
//! with an embedded single-page web app, so the whole app can be driven from a phone,
//! tablet or another computer. Reachability options: the local network (bind address),
//! Tailscale (a direct listener on the tailnet address) or Microsoft Dev Tunnels.
//!
//! Authentication: every API/WebSocket request must carry the pairing token, either as
//! `Authorization: Bearer <token>`, a `?token=<token>` query parameter or the `mothr_token`
//! cookie. Opening `/?token=<token>` in a browser sets that cookie (HttpOnly, SameSite=Strict)
//! and redirects to `/`, which is what the pairing QR code encodes.
//!
//! [`share`] is a second server, for public links to files: it shares no route, token or state
//! with this one.
//!
//! Browsers that turned notifications on get them by Web Push ([`push`]), page open or not.

mod auth;
pub mod door;
pub mod nearby;
mod push;
mod server;
pub mod share;
mod web;
mod tailnet;
mod tunnel;

use mothr_core::{HubApi, RemoteSettings, TunnelKind};
use std::path::PathBuf;
use std::net::{IpAddr, Ipv4Addr, SocketAddr, UdpSocket};
use std::sync::Arc;
use std::time::Duration;
use tokio::net::TcpListener;
use tokio::sync::watch;
use tokio::task::JoinHandle;

pub use door::Door;
pub use nearby::Discovery;
pub use share::ShareServer;
pub use tunnel::{TunnelAvailability, detect_tunnels};

pub use mothr_core::RemoteStatus;

/// A running remote-control server. Dropping it without [`RemoteServer::stop`] aborts the
/// server and lets tunnel teardown finish in the background (if the runtime is still alive);
/// prefer `stop`, which waits for the teardown.
pub struct RemoteServer {
    status: watch::Sender<RemoteStatus>,
    shutdown: watch::Sender<bool>,
    server_task: Option<JoinHandle<()>>,
    tunnel_task: Option<JoinHandle<()>>,
    token: String,
    addr: SocketAddr,
}

impl RemoteServer {
    /// Bind and start serving. Must be called from within a tokio runtime context.
    ///
    /// Binds `settings.bind:settings.port`; when that port is taken the next 10 ports are tried
    /// (read the real one from the status). `port == 0` binds an ephemeral port. An empty
    /// `settings.token` is rejected.
    pub async fn start(
        hub: Arc<dyn HubApi>,
        settings: RemoteSettings,
    ) -> anyhow::Result<RemoteServer> {
        Self::start_on(hub, settings, 10, None, None, |_| axum::Router::new()).await
    }

    /// [`Self::start`], and browsers can turn on notifications. `push_file` keeps who did.
    pub async fn start_with_push(hub: Arc<dyn HubApi>, settings: RemoteSettings, push_file: PathBuf) -> anyhow::Result<RemoteServer> {
        Self::start_on(hub, settings, 10, None, Some(push::Push::open(push_file)), |_| axum::Router::new()).await
    }

    /// [`Self::start`] with `extra` routes (with the same authentication), made from the
    /// server's status. A desktop that connects with `?client=desktop` gets what is for its
    /// user only (the settings), and may use them.
    ///
    /// Unlike [`Self::start`] it binds exactly `settings.port`, as a server must: a link, a
    /// firewall rule or an SSH forward names that port. A port that is busy is retried for a few
    /// seconds (the previous owner may be shutting down), then it is an error.
    pub async fn start_with(
        hub: Arc<dyn HubApi>,
        settings: RemoteSettings,
        extra: impl FnOnce(&watch::Sender<RemoteStatus>) -> axum::Router<server::AppState>,
    ) -> anyhow::Result<RemoteServer> {
        Self::start_on(hub, settings, 0, None, None, extra).await
    }

    /// [`Self::start_with`], and other computers may find this one and join it through `door`
    /// (it follows `settings.trust_tailnet`). With a `push_file` browsers can turn on
    /// notifications, as in [`Self::start_with_push`].
    pub async fn start_with_door(
        hub: Arc<dyn HubApi>,
        settings: RemoteSettings,
        door: Arc<Door>,
        push_file: Option<PathBuf>,
        extra: impl FnOnce(&watch::Sender<RemoteStatus>) -> axum::Router<server::AppState>,
    ) -> anyhow::Result<RemoteServer> {
        door.set_trust_tailnet(settings.trust_tailnet);
        Self::start_on(hub, settings, 0, Some(door), push_file.map(push::Push::open), extra).await
    }

    /// `spread` is how many ports after `settings.port` may be used when it is taken.
    async fn start_on(
        hub: Arc<dyn HubApi>,
        settings: RemoteSettings,
        spread: u16,
        door: Option<Arc<Door>>,
        push: Option<Arc<push::Push>>,
        extra: impl FnOnce(&watch::Sender<RemoteStatus>) -> axum::Router<server::AppState>,
    ) -> anyhow::Result<RemoteServer> {
        let token = settings.token.trim().to_string();
        anyhow::ensure!(
            token.len() >= 16,
            "remote token is missing or too short; generate one with generate_token()"
        );
        // With Tailscale the only outside door is the tailnet listener, whatever `bind` says.
        let bind = match settings.tunnel {
            TunnelKind::Tailscale => "127.0.0.1",
            _ => settings.bind.as_str(),
        };
        let listener = bind_listener(bind, settings.port, spread).await?;
        let addr = listener.local_addr()?;

        let initial = RemoteStatus {
            running: true,
            local_url: Some(local_url_for(addr)),
            public_url: None,
            tunnel: settings.tunnel,
            error: None,
            warning: initial_warning(settings.tunnel, addr),
            connected_clients: 0,
        };
        let (status, _) = watch::channel(initial);
        let (shutdown, _) = watch::channel(false);

        let state = server::AppState {
            hub,
            token: Arc::from(token.as_str()),
            status: status.clone(),
            shutdown: shutdown.subscribe(),
            computer: computer_name().map(Arc::from),
            admin: false,
            door,
            push: push.clone(),
        };
        if let Some(push) = push {
            tokio::spawn(push::run(push, state.hub.clone(), state.token.clone(), shutdown.subscribe()));
        }
        let app = server::router(state, extra(&status));
        let server_app = app.clone();
        let mut stop_rx = shutdown.subscribe();
        let status_for_server = status.clone();
        let server_task = tokio::spawn(async move {
            let result = axum::serve(
                listener,
                server_app.into_make_service_with_connect_info::<SocketAddr>(),
            )
            .with_graceful_shutdown(async move {
                let _ = stop_rx.wait_for(|v| *v).await;
            })
            .await;
            if let Err(e) = result {
                tracing::error!("remote server failed: {e}");
                status_for_server.send_modify(|s| s.error = Some(format!("server error: {e}")));
            }
            status_for_server.send_modify(|s| s.running = false);
        });
        tracing::info!("remote control listening on {addr}");

        let tunnel_task = match settings.tunnel {
            TunnelKind::None => None,
            TunnelKind::Tailscale => {
                let cfg = tailnet::TailnetConfig {
                    program: None,
                    port: addr.port(),
                    app,
                };
                Some(tokio::spawn(tailnet::run(
                    cfg,
                    status.clone(),
                    shutdown.subscribe(),
                )))
            }
            TunnelKind::DevTunnel => {
                let cfg = tunnel::TunnelConfig::detect(addr);
                Some(tokio::spawn(tunnel::run(
                    cfg,
                    status.clone(),
                    shutdown.subscribe(),
                )))
            }
        };

        Ok(RemoteServer {
            status,
            shutdown,
            server_task: Some(server_task),
            tunnel_task,
            token,
            addr,
        })
    }

    pub fn status(&self) -> RemoteStatus {
        self.status.borrow().clone()
    }

    pub fn subscribe_status(&self) -> watch::Receiver<RemoteStatus> {
        self.status.subscribe()
    }

    /// The socket address actually bound.
    pub fn local_addr(&self) -> SocketAddr {
        self.addr
    }

    /// URL for pairing, including `?token=…`. `None` while the selected tunnel isn't up.
    pub fn pairing_url(&self) -> Option<String> {
        let status = self.status.borrow();
        Some(with_token(pairing_base(&status)?, &self.token))
    }

    /// Stop serving, close every client and tear down any tunnel we set up.
    pub async fn stop(mut self) {
        let _ = self.shutdown.send(true);
        if let Some(task) = self.tunnel_task.take() {
            // Teardown closes the tailnet listener / kills devtunnel; give it time but don't hang.
            if tokio::time::timeout(Duration::from_secs(20), task)
                .await
                .is_err()
            {
                tracing::warn!("remote tunnel teardown timed out");
            }
        }
        if let Some(mut task) = self.server_task.take()
            && tokio::time::timeout(Duration::from_secs(5), &mut task)
                .await
                .is_err()
        {
            task.abort();
        }
        self.status.send_modify(|s| {
            s.running = false;
            s.public_url = None;
            s.connected_clients = 0;
        });
    }
}

impl Drop for RemoteServer {
    fn drop(&mut self) {
        let _ = self.shutdown.send(true);
        if let Some(task) = self.server_task.take() {
            task.abort();
        }
    }
}

/// The hub's own endpoint for the desktop app on this computer: the same API as the remote
/// server's (so the desktop is one more client of it), on a loopback port nobody else is told
/// about, behind a token only this user can read (`hub.json`), with `extra` routes for what only
/// the desktop does (settings, terminals, stopping the hub). It runs whatever the remote settings
/// say; the phone's server is a [`RemoteServer`].
pub struct LocalServer {
    addr: SocketAddr,
    status: watch::Sender<RemoteStatus>,
    shutdown: watch::Sender<bool>,
    task: Option<JoinHandle<()>>,
}

impl LocalServer {
    /// Bind an ephemeral loopback port and start serving. Must be called from within a tokio
    /// runtime context.
    /// `extra` makes the desktop-only routes; it is handed the status, whose
    /// `connected_clients` counts the apps connected.
    pub async fn start(
        hub: Arc<dyn HubApi>,
        token: String,
        extra: impl FnOnce(&watch::Sender<RemoteStatus>) -> axum::Router<server::AppState>,
    ) -> anyhow::Result<LocalServer> {
        anyhow::ensure!(token.len() >= 16, "the local token is too short");
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await?;
        let addr = listener.local_addr()?;
        let (status, _) = watch::channel(RemoteStatus { running: true, local_url: Some(local_url_for(addr)), ..Default::default() });
        let (shutdown, _) = watch::channel(false);
        let state = server::AppState {
            hub,
            token: Arc::from(token.as_str()),
            status: status.clone(),
            shutdown: shutdown.subscribe(),
            computer: None,
            admin: true,
            door: None,
            push: None,
        };
        let app = server::router(state, extra(&status));
        let mut stop_rx = shutdown.subscribe();
        let task = tokio::spawn(async move {
            let served = axum::serve(listener, app.into_make_service_with_connect_info::<SocketAddr>())
                .with_graceful_shutdown(async move {
                    let _ = stop_rx.wait_for(|v| *v).await;
                })
                .await;
            if let Err(e) = served {
                tracing::error!("local server failed: {e}");
            }
        });
        Ok(LocalServer { addr, status, shutdown, task: Some(task) })
    }

    pub fn port(&self) -> u16 {
        self.addr.port()
    }

    /// How many desktop apps are connected (live sockets).
    pub fn clients(&self) -> usize {
        self.status.borrow().connected_clients
    }

    /// Stop serving and close every client.
    pub async fn stop(mut self) {
        let _ = self.shutdown.send(true);
        if let Some(mut task) = self.task.take()
            && tokio::time::timeout(Duration::from_secs(3), &mut task).await.is_err()
        {
            task.abort();
        }
    }
}

impl Drop for LocalServer {
    fn drop(&mut self) {
        let _ = self.shutdown.send(true);
        if let Some(task) = self.task.take() {
            task.abort();
        }
    }
}

pub use server::AppState;

/// Resolves once `rx` reads `true` (or its sender is gone).
pub(crate) async fn stopped(rx: &mut watch::Receiver<bool>) {
    let _ = rx.wait_for(|stop| *stop).await;
}

/// 32 random bytes, URL-safe base64 without padding (43 chars).
pub fn generate_token() -> String {
    use base64::Engine as _;
    let bytes: [u8; 32] = rand::random();
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes)
}

/// QR code modules (row-major, `true` = dark) without the quiet zone; the UI adds the margin.
/// Returns an empty matrix if `data` does not fit in a QR code.
pub fn qr_matrix(data: &str) -> Vec<Vec<bool>> {
    let Ok(code) = qrcode::QrCode::with_error_correction_level(data.as_bytes(), qrcode::EcLevel::M)
    else {
        return Vec::new();
    };
    let width = code.width();
    code.to_colors()
        .chunks(width)
        .map(|row| row.iter().map(|c| *c == qrcode::Color::Dark).collect())
        .collect()
}

/// With Tailscale or a tunnel selected only that URL will do: the server then listens on
/// loopback, so the local URL would point the phone at itself.
fn pairing_base(status: &RemoteStatus) -> Option<&str> {
    match status.tunnel {
        TunnelKind::None => status.local_url.as_deref(),
        _ => status.public_url.as_deref(),
    }
}

/// This machine's name, without the `.local` macOS adds.
pub fn computer_name() -> Option<String> {
    clean_host_name(&gethostname::gethostname().to_string_lossy())
}

fn clean_host_name(name: &str) -> Option<String> {
    let name = name.trim().trim_end_matches(".local");
    (!name.is_empty() && !name.eq_ignore_ascii_case("localhost")).then(|| name.to_string())
}

/// What to show before anything has happened.
fn initial_warning(tunnel: TunnelKind, addr: SocketAddr) -> Option<String> {
    let ip = addr.ip();
    let only_this_computer = ip.is_loopback() || (ip.is_unspecified() && primary_local_ip().is_none());
    match tunnel {
        TunnelKind::Tailscale => Some("Checking Tailscale…".into()),
        TunnelKind::None if only_this_computer => Some(
            "This address only works on this computer. Join a network, or choose Tailscale.".into(),
        ),
        _ => None,
    }
}

fn with_token(base: &str, token: &str) -> String {
    let sep = if base.contains('?') { '&' } else { '?' };
    format!("{base}{sep}token={}", percent_encode(token))
}

fn percent_encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// How long an exact port that is busy is retried: its previous owner may be shutting down.
const BUSY_PORT_RETRY: std::time::Duration = std::time::Duration::from_secs(3);

async fn bind_listener(bind: &str, port: u16, spread: u16) -> anyhow::Result<TcpListener> {
    let host = bind.trim().trim_start_matches('[').trim_end_matches(']');
    let host = if host.is_empty() { "127.0.0.1" } else { host };
    if port == 0 {
        return Ok(TcpListener::bind((host, 0)).await?);
    }
    let in_use = |e: &std::io::Error| e.kind() == std::io::ErrorKind::AddrInUse;
    if spread == 0 {
        let give_up = tokio::time::Instant::now() + BUSY_PORT_RETRY;
        loop {
            match TcpListener::bind((host, port)).await {
                Ok(l) => return Ok(l),
                Err(e) if in_use(&e) && tokio::time::Instant::now() < give_up => tokio::time::sleep(std::time::Duration::from_millis(250)).await,
                Err(e) if in_use(&e) => anyhow::bail!("port {port} on {host} is already in use"),
                Err(e) => return Err(anyhow::anyhow!("cannot bind {host}:{port}: {e}")),
            }
        }
    }
    let last = port.saturating_add(spread);
    let mut last_err = None;
    for p in port..=last {
        match TcpListener::bind((host, p)).await {
            Ok(l) => return Ok(l),
            Err(e) if in_use(&e) => {
                tracing::debug!("remote: port {p} in use, trying next");
                last_err = Some(e);
            }
            Err(e) => return Err(anyhow::anyhow!("cannot bind {host}:{p}: {e}")),
        }
    }
    Err(anyhow::anyhow!("ports {port}-{last} on {host} are all in use ({})", last_err.map(|e| e.to_string()).unwrap_or_default()))
}

fn local_url_for(addr: SocketAddr) -> String {
    let ip = match addr.ip() {
        ip if ip.is_unspecified() => primary_local_ip().unwrap_or(IpAddr::V4(Ipv4Addr::LOCALHOST)),
        ip => ip,
    };
    let host = match ip {
        IpAddr::V4(v4) => v4.to_string(),
        IpAddr::V6(v6) => format!("[{v6}]"),
    };
    format!("http://{host}:{}/", addr.port())
}

/// The primary LAN address: "connect" a UDP socket (no packets are sent) and read the
/// local address the OS routed it through.
pub fn primary_local_ip() -> Option<IpAddr> {
    let sock = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)).ok()?;
    sock.connect((Ipv4Addr::new(192, 0, 2, 1), 9)).ok()?;
    let ip = sock.local_addr().ok()?.ip();
    (!ip.is_unspecified() && !ip.is_loopback()).then_some(ip)
}

// The fake CLIs are shell scripts, so the tests using them are Unix-only.
#[cfg(all(test, unix))]
pub(crate) mod test_util {
    use std::path::{Path, PathBuf};

    /// Tests that write and exec fake CLIs race with concurrent forks (ETXTBSY); run them serially.
    pub static PROC_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

    pub fn fake_cli(dir: &Path, script: &str) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;
        std::fs::create_dir_all(dir).unwrap();
        let path = dir.join("fake-cli");
        std::fs::write(&path, format!("#!/bin/sh\n{script}\n")).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        path
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn token_shape() {
        let t = generate_token();
        assert_eq!(t.len(), 43);
        assert!(
            t.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
        );
        assert_ne!(t, generate_token());
    }

    #[test]
    fn qr_is_square() {
        let m =
            qr_matrix("http://192.168.1.2:7878/?token=abcdefghijklmnopqrstuvwxyz0123456789ABCDEFG");
        assert!(!m.is_empty());
        assert!(m.iter().all(|r| r.len() == m.len()));
        // Finder pattern: top-left corner module is dark.
        assert!(m[0][0]);
    }

    #[test]
    fn pairing_url_building() {
        assert_eq!(
            with_token("https://h.ts.net/", "a-b_c"),
            "https://h.ts.net/?token=a-b_c"
        );
        assert_eq!(
            with_token("http://x/?a=1", "t+/"),
            "http://x/?a=1&token=t%2B%2F"
        );
    }

    #[test]
    fn pairing_needs_the_tunnel_when_one_is_selected() {
        let mut status = RemoteStatus {
            local_url: Some("http://127.0.0.1:7878/".into()),
            tunnel: TunnelKind::Tailscale,
            ..Default::default()
        };
        assert_eq!(pairing_base(&status), None);
        status.public_url = Some("https://h.ts.net/".into());
        assert_eq!(pairing_base(&status), Some("https://h.ts.net/"));
        status.tunnel = TunnelKind::None;
        status.public_url = None;
        assert_eq!(pairing_base(&status), Some("http://127.0.0.1:7878/"));
    }

    #[test]
    fn host_names() {
        assert_eq!(clean_host_name("Work-Mac.local").as_deref(), Some("Work-Mac"));
        assert_eq!(clean_host_name(" box\n").as_deref(), Some("box"));
        assert_eq!(clean_host_name("localhost"), None);
        assert_eq!(clean_host_name(""), None);
    }

    #[test]
    fn warns_about_addresses_a_phone_cannot_use() {
        let loopback = "127.0.0.1:7878".parse().unwrap();
        assert!(initial_warning(TunnelKind::None, loopback).is_some());
        let lan = "192.168.1.4:7878".parse().unwrap();
        assert_eq!(initial_warning(TunnelKind::None, lan), None);
        assert_eq!(initial_warning(TunnelKind::DevTunnel, loopback), None);
    }

    #[test]
    fn local_urls() {
        assert_eq!(
            local_url_for("127.0.0.1:80".parse().unwrap()),
            "http://127.0.0.1:80/"
        );
        assert_eq!(local_url_for("[::1]:9".parse().unwrap()), "http://[::1]:9/");
        let lan = local_url_for("0.0.0.0:7878".parse().unwrap());
        assert!(lan.starts_with("http://") && lan.ends_with(":7878/"));
    }
}
