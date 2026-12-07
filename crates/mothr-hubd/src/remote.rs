//! The phone and web server of the hub, started and stopped to follow the settings.
//!
//! It lives here, not in the desktop app, so a paired phone keeps working while the desktop is
//! closed. It also serves the routes a desktop uses ([`crate::admin`]), so a desktop on another
//! computer can work with this hub by the same pairing link a phone uses.

use crate::admin::{Admin, Quit};
use chrono::{DateTime, Utc};
use mothr_core::{HubApi, RemoteSettings, RemoteState, RemoteStatus};
use mothr_hub::Hub;
use parking_lot::Mutex;
use std::sync::Arc;
use tokio::runtime::Handle;
use tokio::sync::mpsc;

#[derive(Clone)]
pub struct RemoteHost {
    rt: Handle,
    hub: Arc<Hub>,
    server: Arc<Mutex<Option<mothr_remote::RemoteServer>>>,
    status: Arc<Mutex<RemoteStatus>>,
    pairing: Arc<Mutex<Option<String>>>,
    busy: Arc<Mutex<bool>>,
    started_at: DateTime<Utc>,
    quit: mpsc::UnboundedSender<Quit>,
}

impl RemoteHost {
    /// With `autostart` the server comes up if the settings say it is on.
    pub fn new(rt: Handle, hub: Arc<Hub>, started_at: DateTime<Utc>, quit: mpsc::UnboundedSender<Quit>, autostart: bool) -> Self {
        let this = Self { rt, hub: hub.clone(), server: Default::default(), status: Default::default(), pairing: Default::default(), busy: Default::default(), started_at, quit };
        let settings = hub.settings().remote;
        if autostart && settings.enabled {
            this.start(settings);
        }
        this
    }

    /// Wait until the server has started (or failed to), and say why it failed.
    pub async fn started(&self) -> Result<(), String> {
        loop {
            let state = self.state();
            if !state.busy {
                return state.status.error.map_or(Ok(()), Err);
            }
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
    }

    pub fn state(&self) -> RemoteState {
        RemoteState { status: self.status.lock().clone(), pairing_url: self.pairing.lock().clone(), busy: *self.busy.lock() }
    }

    pub fn running(&self) -> bool {
        self.status.lock().running
    }

    /// Follow a change of the remote settings: start (or restart) the server, or stop it.
    pub fn apply(&self, before: &RemoteSettings, after: &RemoteSettings) {
        if before == after {
            return;
        }
        if after.enabled {
            self.start(after.clone());
        } else if before.enabled {
            self.stop();
        }
    }

    pub fn start(&self, settings: RemoteSettings) {
        let this = self.clone();
        *self.busy.lock() = true;
        self.rt.spawn(async move {
            let old = this.server.lock().take();
            if let Some(old) = old {
                old.stop().await;
            }
            let hub: Arc<dyn HubApi> = this.hub.clone();
            let admin = this.clone();
            let routes = move |status: &tokio::sync::watch::Sender<RemoteStatus>| {
                crate::admin::routes(Admin { hub: admin.hub.clone(), remote: admin.clone(), started_at: admin.started_at, clients: status.clone(), quit: admin.quit.clone() })
            };
            match mothr_remote::RemoteServer::start_with(hub, settings, routes).await {
                Ok(server) => {
                    let mut rx = server.subscribe_status();
                    *this.status.lock() = server.status();
                    *this.pairing.lock() = server.pairing_url();
                    *this.server.lock() = Some(server);
                    *this.busy.lock() = false;
                    while rx.changed().await.is_ok() {
                        let st = rx.borrow().clone();
                        *this.status.lock() = st;
                        let url = this.server.lock().as_ref().and_then(|s| s.pairing_url());
                        *this.pairing.lock() = url;
                    }
                }
                Err(e) => {
                    tracing::warn!("remote control didn't start: {e:#}");
                    *this.status.lock() = RemoteStatus { error: Some(e.to_string()), ..Default::default() };
                    *this.busy.lock() = false;
                }
            }
        });
    }

    pub fn stop(&self) {
        let this = self.clone();
        *self.busy.lock() = true;
        self.rt.spawn(async move {
            let server = this.server.lock().take();
            if let Some(s) = server {
                s.stop().await;
            }
            *this.status.lock() = RemoteStatus::default();
            *this.pairing.lock() = None;
            *this.busy.lock() = false;
        });
    }

    /// Stop the server and wait until it is down.
    pub async fn stop_and_wait(&self) {
        let server = self.server.lock().take();
        if let Some(s) = server {
            s.stop().await;
        }
    }
}
