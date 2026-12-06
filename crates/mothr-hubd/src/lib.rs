//! Mothr's background hub.
//!
//! The chats, their agents, the terminals, the usage polling, the saved transcripts and the
//! phone/web server live in this process instead of in the desktop app, so quitting the app
//! doesn't stop them. The desktop is a client: it finds the hub through `hub.json`
//! ([`mothr_core::HubState`]), talks to the API of `mothr-remote` on the hub's own loopback
//! endpoint ([`mothr_remote::LocalServer`]) with the extra routes of [`admin`], and starts the
//! hub (this crate's binary) when none is running. One hub runs per `MOTHR_HOME`
//! ([`lock::InstanceLock`]); it exits on its own when nothing is going on ([`idle`]).
//!
//! The same split is what lets a desktop one day work with a hub on another computer: it only
//! needs the address and the token.

pub mod admin;
pub mod idle;
pub mod lock;
pub mod remote;

use admin::{Admin, Quit};
use idle::{Activity, IdleClock};
use mothr_core::{HubState, PROTOCOL, Settings};
use mothr_hub::Hub;
use remote::RemoteHost;
use std::time::{Duration, Instant};
use tokio::sync::mpsc;

/// How often the hub looks at whether it has anything to do.
const CHECK_EVERY: Duration = Duration::from_secs(5);
/// A hub being replaced gets this long to let go of the lock.
const LOCK_WAIT: Duration = Duration::from_secs(15);

/// How long without anything to do before the hub exits (`MOTHR_HUB_IDLE_SECS` changes it, for
/// tests).
fn idle_timeout() -> Duration {
    std::env::var("MOTHR_HUB_IDLE_SECS").ok().and_then(|s| s.parse().ok()).map(Duration::from_secs).unwrap_or(idle::IDLE_TIMEOUT)
}

/// What ended the hub.
#[derive(Debug, PartialEq, Eq)]
pub enum Exit {
    /// Another hub already runs for this `MOTHR_HOME`.
    AlreadyRunning,
    /// Nothing to do for a while.
    Idle,
    /// A desktop app asked, or the system did (logout, `kill`).
    Stopped,
}

/// Run the hub until it ends.
pub fn run() -> anyhow::Result<Exit> {
    mothr_core::config::migrate_legacy_dirs();
    // A hub that holds the lock and still has its state file is running. One that has removed it
    // is on its way out (being replaced): wait for the lock.
    let lock = match lock::InstanceLock::try_acquire() {
        Err(lock::LockError::Taken) if HubState::read().is_some() => return Ok(Exit::AlreadyRunning),
        Err(lock::LockError::Taken) => lock::InstanceLock::acquire(LOCK_WAIT),
        other => other,
    };
    let _lock = match lock {
        Ok(lock) => lock,
        Err(lock::LockError::Taken) => return Ok(Exit::AlreadyRunning),
        Err(e) => return Err(anyhow::anyhow!("{e}")),
    };
    // Agents, networking and file IO run on tokio.
    let runtime = tokio::runtime::Builder::new_multi_thread().worker_threads(4).thread_name("mothr-hub").enable_all().build()?;
    let exit = runtime.block_on(serve(idle_timeout()))?;
    drop(runtime);
    Ok(exit)
}

async fn serve(idle_timeout: Duration) -> anyhow::Result<Exit> {
    let mut settings = Settings::load();
    if settings.remote.token.is_empty() {
        settings.remote.token = mothr_remote::generate_token();
        let _ = settings.save();
    }
    let handle = tokio::runtime::Handle::current();
    let hub = Hub::start(handle.clone(), settings);
    let remote = RemoteHost::new(handle, hub.clone());
    let (quit, mut quit_requests) = mpsc::unbounded_channel();
    let started_at = chrono::Utc::now();

    let token = mothr_remote::generate_token();
    let admin_hub = hub.clone();
    let admin_remote = remote.clone();
    let local = mothr_remote::LocalServer::start(hub.clone(), token.clone(), move |status| {
        admin::routes(Admin { hub: admin_hub, remote: admin_remote, started_at, clients: status.clone(), quit })
    })
    .await?;
    let state = HubState { pid: std::process::id(), port: local.port(), token, protocol: PROTOCOL, version: env!("CARGO_PKG_VERSION").to_string(), started_at };
    state.write()?;
    tracing::info!("hub {} (protocol {PROTOCOL}) listening on 127.0.0.1:{}, pid {}", state.version, state.port, state.pid);

    let mut clock = IdleClock::default();
    let mut check = tokio::time::interval(CHECK_EVERY.min(idle_timeout / 2).max(Duration::from_millis(100)));
    let mut signals = std::pin::pin!(terminated());
    let exit = loop {
        tokio::select! {
            _ = check.tick() => {
                let activity = Activity { busy_chats: hub.busy_chats(), clients: local.clients(), remote_running: remote.running() };
                if clock.should_exit(Instant::now(), activity, idle_timeout) {
                    tracing::info!("nothing to do for {}s; exiting", idle_timeout.as_secs());
                    break Exit::Idle;
                }
            }
            Some(Quit::Asked) = quit_requests.recv() => {
                tracing::info!("a desktop app asked the hub to exit");
                break Exit::Stopped;
            }
            _ = &mut signals => {
                tracing::info!("the system asked the hub to exit");
                break Exit::Stopped;
            }
        }
    };

    // Nobody should pick this hub up from here on; then save the chats before anything slow.
    HubState::remove(state.pid);
    let saved = hub.clone();
    let _ = tokio::task::spawn_blocking(move || saved.shutdown()).await;
    local.stop().await;
    // A tunnel can take a while to come down; the chats are saved already.
    let _ = tokio::time::timeout(Duration::from_secs(10), remote.stop_and_wait()).await;
    Ok(exit)
}

/// Resolves when the system asks the process to stop.
async fn terminated() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};
        let (Ok(mut term), Ok(mut int), Ok(mut hup)) = (signal(SignalKind::terminate()), signal(SignalKind::interrupt()), signal(SignalKind::hangup())) else {
            return std::future::pending().await;
        };
        tokio::select! { _ = term.recv() => {}, _ = int.recv() => {}, _ = hup.recv() => {} }
    }
    #[cfg(not(unix))]
    let _ = tokio::signal::ctrl_c().await;
}
