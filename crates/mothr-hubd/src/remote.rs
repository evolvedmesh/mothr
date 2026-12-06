//! The phone and web server of the hub, started and stopped to follow the settings.
//!
//! It lives here, not in the desktop app, so a paired phone keeps working while the desktop is
//! closed.

use mothr_core::{HubApi, RemoteSettings, RemoteState, RemoteStatus};
use mothr_hub::Hub;
use parking_lot::Mutex;
use std::sync::Arc;
use tokio::runtime::Handle;

#[derive(Clone)]
pub struct RemoteHost {
    rt: Handle,
    hub: Arc<Hub>,
    server: Arc<Mutex<Option<mothr_remote::RemoteServer>>>,
    status: Arc<Mutex<RemoteStatus>>,
    pairing: Arc<Mutex<Option<String>>>,
    busy: Arc<Mutex<bool>>,
}

impl RemoteHost {
    pub fn new(rt: Handle, hub: Arc<Hub>) -> Self {
        let this = Self { rt, hub: hub.clone(), server: Default::default(), status: Default::default(), pairing: Default::default(), busy: Default::default() };
        let settings = hub.settings().remote;
        if settings.enabled {
            this.start(settings);
        }
        this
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
            match mothr_remote::RemoteServer::start(hub, settings).await {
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
