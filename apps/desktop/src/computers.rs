//! The computers this desktop works with: this one, and any others added by pairing link or over
//! SSH. Each has a hub of its own and its own window content (a `Workspace` over its own
//! `Store`); this keeps who they are, whether they are connected, and which one is on screen.
//!
//! The saved list is part of the settings of this computer's hub ([`Settings::computers`]); the
//! tokens of computers added by link live in a private file ([`mothr_core::computers::Tokens`]).
//! Every saved computer is connected at startup, in the background, so its "needs you" badge and
//! its notifications arrive whichever computer is on screen.

use crate::hub_link::{self, Linked};
use crate::store::{LinkState, Store, StoreEvent};
use gpui_kit::*;
use mothr_client::local::{HubClient, Options, REJECTED, StartError, Target};
use mothr_core::computers::Tokens;
use mothr_core::{HubInfo, SavedComputer, SessionStatus, Via};
use parking_lot::Mutex;
use std::sync::Arc;

pub type ComputerId = String;

/// The id of the computer the app runs on.
pub const LOCAL: &str = "local";

#[derive(Debug, Clone, PartialEq)]
pub enum Status {
    Connecting,
    Online,
    /// Was connected; the link dropped and is being found again.
    Reconnecting(String),
    /// Couldn't connect, and will try again.
    Failed(String),
    /// A hub with chats running that this version can't talk to: restarting it stops them.
    NeedsRestart(Box<HubInfo>),
}

impl Status {
    /// The last thing that went wrong.
    pub fn error(&self) -> Option<String> {
        match self {
            Status::Failed(e) | Status::Reconnecting(e) => Some(e.clone()),
            Status::NeedsRestart(info) => Some(format!("Its hub (Mothr {}) has chats running and needs a restart", info.version)),
            _ => None,
        }
    }
}

pub struct Computer {
    pub id: ComputerId,
    pub name: String,
    /// `None` for this computer.
    pub via: Option<Via>,
    pub status: Status,
    hub: Option<Arc<HubClient>>,
    store: Option<Entity<Store>>,
    /// Chats waiting on you, and chats working, as last counted.
    counts: (usize, usize),
}

impl Computer {
    pub fn is_local(&self) -> bool {
        self.via.is_none()
    }

    /// Chats waiting on you.
    pub fn needs(&self) -> usize {
        self.counts.0
    }

    pub fn working(&self) -> usize {
        self.counts.1
    }

    /// A short line about how it is reached, for a tooltip.
    pub fn address(&self) -> String {
        match &self.via {
            None => "On this desktop".into(),
            Some(Via::Ssh(t)) => format!("Over SSH: {}", t.host),
            Some(Via::Link { url }) => url.clone(),
        }
    }
}

pub enum ComputersEvent {
    /// A computer connected: take its `Linked` and show it.
    Connected(ComputerId, Arc<Mutex<Option<Linked>>>),
    /// A computer was removed.
    Removed(ComputerId),
    /// Another computer is on screen.
    Switched,
}

impl EventEmitter<ComputersEvent> for Computers {}

pub struct Computers {
    rt: tokio::runtime::Handle,
    /// This computer's hub: the desktop's own settings, and the saved list.
    desktop: Arc<HubClient>,
    pub list: Vec<Computer>,
    pub active: ComputerId,
    /// MOTHR_DEV_COMPUTER=<name>: put that computer on screen when it connects.
    dev_select: Option<String>,
    _retry: Task<()>,
    _subs: Vec<Subscription>,
}

impl Computers {
    /// `local` is connected already. The saved computers start connecting.
    pub fn new(rt: tokio::runtime::Handle, desktop: Arc<HubClient>, cx: &mut Context<Self>) -> Self {
        let saved = desktop.settings().computers;
        let mut list = vec![Computer { id: LOCAL.into(), name: "This computer".into(), via: None, status: Status::Online, hub: Some(desktop.clone()), store: None, counts: (0, 0) }];
        list.extend(saved.into_iter().map(|c| Computer { id: c.id, name: c.name, via: Some(c.via), status: Status::Connecting, hub: None, store: None, counts: (0, 0) }));
        let retry = cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(std::time::Duration::from_secs(20)).await;
                if this.update(cx, |this, cx| this.retry_failed(cx)).is_err() {
                    break;
                }
            }
        });
        let mut this = Self { rt, desktop, list, active: LOCAL.into(), dev_select: std::env::var("MOTHR_DEV_COMPUTER").ok(), _retry: retry, _subs: vec![] };
        let ids: Vec<ComputerId> = this.list.iter().skip(1).map(|c| c.id.clone()).collect();
        for id in ids {
            this.connect(&id, false, cx);
        }
        this
    }

    pub fn get(&self, id: &str) -> Option<&Computer> {
        self.list.iter().find(|c| c.id == id)
    }

    fn get_mut(&mut self, id: &str) -> Option<&mut Computer> {
        self.list.iter_mut().find(|c| c.id == id)
    }

    pub fn active(&self) -> &Computer {
        self.get(&self.active).unwrap_or(&self.list[0])
    }

    /// Chats waiting on you on computers other than the one on screen.
    pub fn needs_elsewhere(&self) -> usize {
        self.list.iter().filter(|c| c.id != self.active).map(Computer::needs).sum()
    }

    pub fn select(&mut self, id: &str, cx: &mut Context<Self>) {
        if self.get(id).is_some() && self.active != id {
            self.active = id.to_string();
            cx.emit(ComputersEvent::Switched);
            cx.notify();
        }
    }

    /// The options to connect `computer` with.
    fn options_for(&self, via: &Via, id: &str) -> Result<Options, String> {
        let version = env!("CARGO_PKG_VERSION").to_string();
        let target = match via {
            Via::Link { url } => {
                let token = Tokens::load().get(id).map(str::to_string).ok_or_else(|| "The token for this computer is missing. Remove it and add it again with a fresh link".to_string())?;
                Target::Link { base: url.clone(), token }
            }
            Via::Ssh(target) => Target::Ssh { target: target.clone(), hubd: mothr_client::local::find_hub_binary() },
        };
        Ok(Options { version, binary: None, target })
    }

    /// Connect a saved computer (or try again). `replace`: also stop a hub there that has chats
    /// running and can't be talked to.
    pub fn connect(&mut self, id: &str, replace: bool, cx: &mut Context<Self>) {
        let Some(via) = self.get(id).and_then(|c| c.via.clone()) else { return };
        let options = match self.options_for(&via, id) {
            Ok(o) => o,
            Err(e) => {
                self.set_status(id, Status::Failed(e), cx);
                return;
            }
        };
        self.set_status(id, Status::Connecting, cx);
        let (rt, id) = (self.rt.clone(), id.to_string());
        let job = self.rt.spawn(hub_link::connect(rt, options, replace));
        cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |this, cx| match result {
                Ok(Ok(linked)) => {
                    if let Some(c) = this.get_mut(&id) {
                        c.hub = Some(linked.hub.clone());
                    } else {
                        // Removed while it connected.
                        linked.hub.close();
                        return;
                    }
                    this.set_status(&id, Status::Online, cx);
                    cx.emit(ComputersEvent::Connected(id.clone(), Arc::new(Mutex::new(Some(linked)))));
                    if this.dev_select.as_deref().is_some_and(|n| this.get(&id).is_some_and(|c| c.name == n)) {
                        this.dev_select = None;
                        this.select(&id, cx);
                    }
                }
                Ok(Err(StartError::NeedsRestart(info))) => this.set_status(&id, Status::NeedsRestart(info), cx),
                Ok(Err(e)) => this.set_status(&id, Status::Failed(e.to_string()), cx),
                Err(e) => this.set_status(&id, Status::Failed(e.to_string()), cx),
            });
        })
        .detach();
    }

    fn retry_failed(&mut self, cx: &mut Context<Self>) {
        let failed: Vec<ComputerId> = self.list.iter().filter(|c| matches!(c.status, Status::Failed(_)) && c.hub.is_none()).map(|c| c.id.clone()).collect();
        for id in failed {
            self.connect(&id, false, cx);
        }
    }

    fn set_status(&mut self, id: &str, status: Status, cx: &mut Context<Self>) {
        if let Some(c) = self.get_mut(id)
            && c.status != status
        {
            c.status = status;
            cx.notify();
        }
    }

    /// A computer's store exists now: follow its link and its chats.
    pub fn watch(&mut self, id: &str, store: Entity<Store>, cx: &mut Context<Self>) {
        if let Some(c) = self.get_mut(id) {
            c.store = Some(store.clone());
        }
        let id = id.to_string();
        let counted = id.clone();
        self._subs.push(cx.subscribe(&store, move |this, store, ev: &StoreEvent, cx| match ev {
            StoreEvent::Link(LinkState::Lost(why)) => this.set_status(&id, Status::Reconnecting(why.clone()), cx),
            StoreEvent::Link(LinkState::Rejected) => this.set_status(&id, Status::Failed(REJECTED.into()), cx),
            StoreEvent::Link(LinkState::Back) => this.set_status(&id, Status::Online, cx),
            _ => {
                let _ = store;
                this.recount(&id, cx);
            }
        }));
        self.recount(&counted, cx);
    }

    /// Count the chats of a computer that need you or work; only a change is news.
    fn recount(&mut self, id: &str, cx: &mut Context<Self>) {
        let Some(store) = self.get(id).and_then(|c| c.store.clone()) else { return };
        let (needs, working) = {
            let s = store.read(cx);
            let top = || s.sessions.iter().filter(|s| s.meta.parent.is_none());
            (top().filter(|s| s.meta.status == SessionStatus::NeedsInput).count(), top().filter(|s| matches!(s.meta.status, SessionStatus::Working | SessionStatus::Starting)).count())
        };
        if let Some(c) = self.get_mut(id)
            && c.counts != (needs, working)
        {
            c.counts = (needs, working);
            cx.notify();
        }
    }

    /// Save a computer, connect it and put it on screen.
    pub fn add(&mut self, name: String, via: Via, token: Option<String>, cx: &mut Context<Self>) -> ComputerId {
        let saved = SavedComputer::new(name, via);
        if let Some(token) = token {
            let mut tokens = Tokens::load();
            tokens.set(&saved.id, &token);
            if let Err(e) = tokens.save() {
                tracing::warn!("couldn't save the token of {}: {e:#}", saved.name);
            }
        }
        let id = saved.id.clone();
        self.list.push(Computer { id: id.clone(), name: saved.name.clone(), via: Some(saved.via.clone()), status: Status::Connecting, hub: None, store: None, counts: (0, 0) });
        self.save_list();
        self.connect(&id, false, cx);
        self.select(&id, cx);
        cx.notify();
        id
    }

    /// Forget a computer: let go of its hub (which carries on) and drop what is saved of it.
    pub fn remove(&mut self, id: &str, cx: &mut Context<Self>) {
        let Some(i) = self.list.iter().position(|c| c.id == id && !c.is_local()) else { return };
        let gone = self.list.remove(i);
        if let Some(hub) = gone.hub {
            hub.close();
        }
        let mut tokens = Tokens::load();
        if tokens.forget(id) {
            let _ = tokens.save();
        }
        self.save_list();
        cx.emit(ComputersEvent::Removed(id.to_string()));
        if self.active == id {
            self.active = LOCAL.into();
            cx.emit(ComputersEvent::Switched);
        }
        cx.notify();
    }

    fn save_list(&self) {
        let mut settings = self.desktop.settings();
        settings.computers = self.list.iter().filter_map(|c| c.via.clone().map(|via| SavedComputer { id: c.id.clone(), name: c.name.clone(), via })).collect();
        self.desktop.update_settings(settings);
    }
}

/// Where the user's `~/.ssh/config` names hosts, for the Add computer form to suggest.
pub fn ssh_config_hosts() -> Vec<String> {
    let Some(text) = std::fs::read_to_string(mothr_core::config::home_dir().join(".ssh").join("config")).ok() else { return vec![] };
    parse_ssh_hosts(&text)
}

/// The `Host` names of an ssh config, without patterns (`*`, `?`, `!`).
pub fn parse_ssh_hosts(config: &str) -> Vec<String> {
    let mut hosts: Vec<String> = vec![];
    for line in config.lines() {
        let line = line.trim();
        let Some(rest) = line.strip_prefix("Host ").or_else(|| line.strip_prefix("Host\t")).or_else(|| line.strip_prefix("host ")) else { continue };
        for name in rest.split_whitespace() {
            if !name.contains(['*', '?', '!']) && !hosts.iter().any(|h| h == name) {
                hosts.push(name.to_string());
            }
        }
    }
    hosts
}

/// `user@host:2222` as the ssh target it means: the host (with its user) and the port.
pub fn split_ssh_port(input: &str) -> (String, Option<u16>) {
    let input = input.trim();
    if let Some((host, port)) = input.rsplit_once(':')
        && !host.contains(':')
        && let Ok(port) = port.parse::<u16>()
    {
        return (host.to_string(), Some(port));
    }
    (input.to_string(), None)
}

#[cfg(test)]
mod tests {
    use super::{parse_ssh_hosts, split_ssh_port};

    #[test]
    fn ssh_hosts_come_from_the_config_without_patterns() {
        let config = "Host *\n  ServerAliveInterval 30\n\nHost devbox build-1\n  HostName 10.0.0.5\nHost *.internal !bad\nhost lower\n# Host commented\n";
        assert_eq!(parse_ssh_hosts(config), ["devbox", "build-1", "lower"]);
    }

    #[test]
    fn a_port_after_the_host_is_split_off() {
        assert_eq!(split_ssh_port("me@box:2222"), ("me@box".into(), Some(2222)));
        assert_eq!(split_ssh_port(" box "), ("box".into(), None));
        assert_eq!(split_ssh_port("::1"), ("::1".into(), None));
        assert_eq!(split_ssh_port("box:notaport"), ("box:notaport".into(), None));
    }
}
