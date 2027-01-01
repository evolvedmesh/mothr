//! The phone and web server of the hub, started and stopped to follow the settings.
//!
//! It lives here, not in the desktop app, so a paired phone keeps working while the desktop is
//! closed. It also serves the routes a desktop uses ([`crate::admin`]), so a desktop on another
//! computer can work with this hub by the same pairing link a phone uses.

use crate::admin::{Admin, Quit};
use chrono::{DateTime, Utc};
use mothr_core::{HubApi, RemoteSettings, RemoteState, RemoteStatus, TunnelKind};
use mothr_remote::{Discovery, Door};
use mothr_screen::Host;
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
    /// Joining without a link, and who this hub is to other computers.
    pub door: Arc<Door>,
    /// Other computers' hubs, found on the network and the tailnet; this one announced.
    pub nearby: Arc<Discovery>,
    /// Sharing this screen.
    pub screen: Arc<Host>,
}

impl RemoteHost {
    /// With `autostart` the server comes up if the settings say it is on.
    pub fn new(rt: Handle, hub: Arc<Hub>, started_at: DateTime<Utc>, quit: mpsc::UnboundedSender<Quit>, autostart: bool) -> Self {
        let name = mothr_remote::computer_name().unwrap_or_else(|| "Mothr".into());
        let door = Door::new(mothr_core::hub_id(), name.clone());
        let nearby = Discovery::new(door.clone());
        // Streams run in the desktop app next to the hub; a hub installed alone can't share.
        let screen = Host::new(mothr_screen::screen_dir(), mothr_screen::app_binary(), name);
        let this = Self { rt, hub: hub.clone(), server: Default::default(), status: Default::default(), pairing: Default::default(), busy: Default::default(), started_at, quit, door, nearby, screen };
        let all = hub.settings();
        this.apply_screen(&mothr_core::ScreenSettings::default(), &all.screen);
        let settings = all.remote;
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
        RemoteState { status: self.status.lock().clone(), pairing_url: self.pairing.lock().clone(), busy: *self.busy.lock(), joins: self.door.waiting() }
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

    /// Follow a change of the screen settings: start or stop sharing, and tell whoever asks.
    pub fn apply_screen(&self, before: &mothr_core::ScreenSettings, after: &mothr_core::ScreenSettings) {
        self.door.set_screen(after.share);
        if before == after {
            return;
        }
        if before.share != after.share {
            // Announced again, with the new flag.
            self.announce_if_open();
        }
        let (screen, after) = (self.screen.clone(), after.clone());
        self.rt.spawn(async move { screen.apply(&after).await });
    }

    /// Announce this hub on the network if its server is open to it.
    fn announce_if_open(&self) {
        let settings = self.hub.settings().remote;
        let addr = self.server.lock().as_ref().map(|s| s.local_addr());
        match addr {
            Some(addr) if settings.discoverable && settings.tunnel == TunnelKind::None && !addr.ip().is_loopback() => self.nearby.announce(addr.port()),
            _ => self.nearby.withdraw(),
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
            match mothr_remote::RemoteServer::start_with_door(hub, settings, this.door.clone(), Some(mothr_core::data_dir().join("push.json")), routes).await {
                Ok(server) => {
                    let mut rx = server.subscribe_status();
                    *this.status.lock() = server.status();
                    *this.pairing.lock() = server.pairing_url();
                    *this.server.lock() = Some(server);
                    *this.busy.lock() = false;
                    this.announce_if_open();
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
            this.nearby.withdraw();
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
        self.nearby.withdraw();
        self.screen.stop().await;
        let server = self.server.lock().take();
        if let Some(s) = server {
            s.stop().await;
        }
    }
}
