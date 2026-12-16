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
use mothr_core::{Hello, HubInfo, JoinRequest, Nearby, SavedComputer, ScreenStatus, SessionStatus, Via};
use parking_lot::Mutex;
use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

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
    /// Its hub's id, once known: tells it apart from the computers found nearby.
    pub hub_id: Option<String>,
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
    /// A computer asks to join this one: someone has to answer.
    JoinAsked(JoinRequest),
    /// A computer connected: take its `Linked` and show it.
    Connected(ComputerId, Arc<Mutex<Option<Linked>>>),
    /// A computer was removed.
    Removed(ComputerId),
    /// Another computer is on screen.
    Switched,
}

impl EventEmitter<ComputersEvent> for Computers {}

/// Joining a computer found nearby.
#[derive(Debug, Clone, PartialEq)]
pub enum Joining {
    Asking,
    /// Someone at that computer has to allow it.
    Waiting,
    Failed(String),
}

/// Opening a computer's screen.
#[derive(Debug, Clone, PartialEq)]
pub enum Viewing {
    Busy(String),
    Failed(String),
}

/// What the Remote page shows, kept fresh while it is on screen (the join requests always).
#[derive(Default)]
pub struct RemoteView {
    /// Hubs found on the network and the tailnet, by this computer's hub.
    pub nearby: Vec<Nearby>,
    /// Computers asking to join this one.
    pub joins: Vec<JoinRequest>,
    /// Screen sharing on each computer that answered.
    pub screens: HashMap<ComputerId, ScreenStatus>,
    pub joining: HashMap<String, Joining>,
    pub viewing: HashMap<ComputerId, Viewing>,
    /// Who this computer's hub is to others.
    pub me: Option<Hello>,
    /// Asked for at least once.
    pub loaded: bool,
    wanted_at: Option<Instant>,
    join_jobs: HashMap<String, tokio::task::AbortHandle>,
}

impl RemoteView {
    /// Computers found nearby that aren't added yet.
    pub fn new_nearby<'a>(&'a self, list: &'a [Computer]) -> impl Iterator<Item = &'a Nearby> {
        self.nearby.iter().filter(move |n| {
            !list.iter().any(|c| c.hub_id.as_deref() == Some(n.id.as_str()) || matches!(&c.via, Some(Via::Link { url }) if url.trim_end_matches('/') == n.url.trim_end_matches('/')))
        })
    }
}

/// How long the Remote page counts as on screen after it was last drawn.
const WANTED_FOR: Duration = Duration::from_secs(4);
const POLL_EVERY: Duration = Duration::from_millis(1500);

pub struct Computers {
    rt: tokio::runtime::Handle,
    /// This computer's hub: the desktop's own settings, and the saved list.
    desktop: Arc<HubClient>,
    pub list: Vec<Computer>,
    pub active: ComputerId,
    /// MOTHR_DEV_COMPUTER=<name>: put that computer on screen when it connects.
    dev_select: Option<String>,
    pub remote: RemoteView,
    _retry: Task<()>,
    _poll: Task<()>,
    _subs: Vec<Subscription>,
}

impl Computers {
    /// `local` is connected already. The saved computers start connecting.
    pub fn new(rt: tokio::runtime::Handle, desktop: Arc<HubClient>, cx: &mut Context<Self>) -> Self {
        let saved = desktop.settings().computers;
        let mut list = vec![Computer { id: LOCAL.into(), name: "This computer".into(), via: None, status: Status::Online, hub: Some(desktop.clone()), store: None, counts: (0, 0), hub_id: None }];
        list.extend(saved.into_iter().map(|c| Computer { id: c.id, name: c.name, via: Some(c.via), status: Status::Connecting, hub: None, store: None, counts: (0, 0), hub_id: c.hub_id }));
        let retry = cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(std::time::Duration::from_secs(20)).await;
                if this.update(cx, |this, cx| this.retry_failed(cx)).is_err() {
                    break;
                }
            }
        });
        let poll = cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(POLL_EVERY).await;
                let Ok(job) = this.update(cx, |this, _| this.poll_job()) else { break };
                let Ok(found) = job.await else { continue };
                if this.update(cx, |this, cx| this.take_poll(found, cx)).is_err() {
                    break;
                }
            }
        });
        let mut this = Self { rt, desktop, list, active: LOCAL.into(), dev_select: std::env::var("MOTHR_DEV_COMPUTER").ok(), remote: RemoteView::default(), _retry: retry, _poll: poll, _subs: vec![] };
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
        self.add_with_id(name, via, token, None, cx)
    }

    /// [`Self::add`] for a computer whose hub's id is known.
    pub fn add_with_id(&mut self, name: String, via: Via, token: Option<String>, hub_id: Option<String>, cx: &mut Context<Self>) -> ComputerId {
        let mut saved = SavedComputer::new(name, via);
        saved.hub_id = hub_id;
        if let Some(token) = token {
            let mut tokens = Tokens::load();
            tokens.set(&saved.id, &token);
            if let Err(e) = tokens.save() {
                tracing::warn!("couldn't save the token of {}: {e:#}", saved.name);
            }
        }
        let id = saved.id.clone();
        self.list.push(Computer { id: id.clone(), name: saved.name.clone(), via: Some(saved.via.clone()), status: Status::Connecting, hub: None, store: None, counts: (0, 0), hub_id: saved.hub_id.clone() });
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
        settings.computers = self.list.iter().filter_map(|c| c.via.clone().map(|via| SavedComputer { id: c.id.clone(), name: c.name.clone(), via, hub_id: c.hub_id.clone() })).collect();
        self.desktop.update_settings(settings);
    }

    // ------------------------------------------------------------------------------ remote

    /// The hub of a connected computer.
    pub fn hub(&self, id: &str) -> Option<Arc<HubClient>> {
        self.get(id).and_then(|c| c.hub.clone())
    }

    /// This computer's hub (its settings are the desktop's).
    pub fn desktop(&self) -> &Arc<HubClient> {
        &self.desktop
    }

    /// The Remote page is on screen: keep what it shows fresh.
    pub fn want_remote(&mut self) {
        self.remote.wanted_at = Some(Instant::now());
    }

    fn wants_remote(&self) -> bool {
        self.remote.wanted_at.is_some_and(|at| at.elapsed() < WANTED_FOR)
    }

    /// What to ask the hubs this round: the join requests always, the rest while the Remote page
    /// shows.
    fn poll_job(&self) -> tokio::task::JoinHandle<Polled> {
        let desktop = self.desktop.clone();
        let wanted = self.wants_remote();
        let hubs: Vec<(ComputerId, Arc<HubClient>)> = self.list.iter().filter(|c| c.status == Status::Online).filter_map(|c| c.hub.clone().map(|h| (c.id.clone(), h))).collect();
        let unknown: Vec<ComputerId> = self.list.iter().filter(|c| c.hub_id.is_none() && c.status == Status::Online).map(|c| c.id.clone()).collect();
        self.rt.spawn(async move {
            let quick = Duration::from_secs(3);
            let joins = desktop.remote_state().await.ok().map(|s| s.joins);
            if !wanted {
                return Polled { joins, ..Default::default() };
            }
            let nearby = tokio::time::timeout(quick, desktop.nearby()).await.ok().and_then(Result::ok);
            let asks = hubs.into_iter().map(|(id, hub)| {
                let learn = unknown.contains(&id);
                async move {
                    let screen = tokio::time::timeout(quick, hub.screen_status()).await.ok().and_then(Result::ok);
                    let hello = if learn { tokio::time::timeout(quick, hub.identity()).await.ok().and_then(Result::ok) } else { None };
                    (id, screen, hello)
                }
            });
            let answers = futures::future::join_all(asks).await;
            let mut polled = Polled { joins, nearby, wanted: true, ..Default::default() };
            for (id, screen, hello) in answers {
                if let Some(s) = screen {
                    polled.screens.insert(id.clone(), s);
                }
                if let Some(h) = hello {
                    polled.ids.insert(id, h);
                }
            }
            polled
        })
    }

    fn take_poll(&mut self, p: Polled, cx: &mut Context<Self>) {
        let mut changed = false;
        if let Some(joins) = p.joins
            && joins != self.remote.joins
        {
            for j in joins.iter().filter(|j| !self.remote.joins.iter().any(|k| k.id == j.id)) {
                cx.emit(ComputersEvent::JoinAsked(j.clone()));
            }
            self.remote.joins = joins;
            changed = true;
        }
        if p.wanted {
            // The page is on screen: what it shows may have changed.
            changed = true;
            if let Some(nearby) = p.nearby {
                self.remote.nearby = nearby;
            }
            self.remote.screens = p.screens;
            self.remote.loaded = true;
            let mut learned = false;
            for (id, hello) in p.ids {
                if id == LOCAL {
                    self.remote.me = Some(hello.clone());
                }
                if let Some(c) = self.get_mut(&id) {
                    c.hub_id = Some(hello.id);
                    learned |= id != LOCAL;
                }
            }
            if learned {
                self.save_list();
            }
        }
        if changed {
            cx.notify();
        }
    }

    /// Turn sharing a computer's screen on or off (its settings, through its hub).
    pub fn set_sharing(&mut self, id: &str, share: bool, cx: &mut Context<Self>) {
        self.change_screen(id, cx, |s| s.share = share);
    }

    /// Stream a display made for the viewer, or the real screen.
    pub fn set_virtual_display(&mut self, id: &str, on: bool, cx: &mut Context<Self>) {
        self.change_screen(id, cx, |s| s.virtual_display = on);
    }

    fn change_screen(&mut self, id: &str, cx: &mut Context<Self>, f: impl FnOnce(&mut mothr_core::ScreenSettings)) {
        let Some(hub) = self.hub(id) else { return };
        let mut settings = hub.settings();
        f(&mut settings.screen);
        if let Some(status) = self.remote.screens.get_mut(id) {
            // Show it at once; the next look says how it went.
            status.running = settings.screen.share && status.capture.is_some();
        }
        hub.update_settings(settings);
        self.remote.wanted_at = Some(Instant::now());
        cx.notify();
    }

    /// Answer a computer asking to join this one.
    pub fn answer_join(&mut self, request: &str, allow: bool, cx: &mut Context<Self>) {
        self.remote.joins.retain(|j| j.id != request);
        let (desktop, request) = (self.desktop.clone(), request.to_string());
        self.rt.spawn(async move {
            if let Err(e) = desktop.answer_join(&request, allow).await {
                tracing::warn!("couldn't answer a join: {e:#}");
            }
        });
        cx.notify();
    }

    /// Open a computer's screen in a window; `size` is the largest picture this screen shows.
    pub fn view_screen(&mut self, id: &str, size: (u32, u32), cx: &mut Context<Self>) {
        let Some(c) = self.get(id) else { return };
        let Some(hub) = c.hub.clone() else { return };
        if matches!(self.remote.viewing.get(id), Some(Viewing::Busy(_))) {
            return;
        }
        let name = c.name.clone();
        let settings = self.desktop.settings().screen;
        let (tx, rx) = async_channel::unbounded::<Result<Option<String>, String>>();
        self.remote.viewing.insert(id.to_string(), Viewing::Busy("Starting…".into()));
        let step = tx.clone();
        self.rt.spawn(async move {
            let result = crate::screen::view(hub, name, settings, size, move |s| {
                let _ = step.try_send(Ok(Some(s)));
            })
            .await;
            let _ = tx.send(result.map(|()| None).map_err(|e| format!("{e:#}"))).await;
        });
        let id = id.to_string();
        cx.spawn(async move |this, cx| {
            while let Ok(msg) = rx.recv().await {
                let done = !matches!(msg, Ok(Some(_)));
                let _ = this.update(cx, |this, cx| {
                    match msg {
                        Ok(Some(step)) => {
                            this.remote.viewing.insert(id.clone(), Viewing::Busy(step));
                        }
                        Ok(None) => {
                            this.remote.viewing.remove(&id);
                        }
                        Err(e) => {
                            this.remote.viewing.insert(id.clone(), Viewing::Failed(e));
                        }
                    }
                    cx.notify();
                });
                if done {
                    break;
                }
            }
        })
        .detach();
        cx.notify();
    }

    /// Join a computer found nearby; it is added (and shown) once it lets this one in.
    pub fn join(&mut self, nearby: Nearby, cx: &mut Context<Self>) {
        if matches!(self.remote.joining.get(&nearby.id), Some(Joining::Asking | Joining::Waiting)) {
            return;
        }
        let me = self.remote.me.clone().unwrap_or_else(|| Hello { id: mothr_core::hub_id(), name: crate::screen::my_name(), ..Default::default() });
        let (tx, rx) = async_channel::unbounded::<Option<crate::screen::Joined>>();
        self.remote.joining.insert(nearby.id.clone(), Joining::Asking);
        let url = nearby.url.clone();
        let wait = tx.clone();
        let job = self.rt.spawn(async move {
            let said = std::sync::atomic::AtomicBool::new(false);
            let joined = crate::screen::join(url, me, || {
                if !said.swap(true, std::sync::atomic::Ordering::Relaxed) {
                    let _ = wait.try_send(None);
                }
            })
            .await;
            let _ = tx.send(Some(joined)).await;
        });
        self.remote.join_jobs.insert(nearby.id.clone(), job.abort_handle());
        cx.spawn(async move |this, cx| {
            while let Ok(msg) = rx.recv().await {
                let done = msg.is_some();
                let _ = this.update(cx, |this, cx| {
                    match msg {
                        None => {
                            this.remote.joining.insert(nearby.id.clone(), Joining::Waiting);
                        }
                        Some(crate::screen::Joined::Yes { token, name, id }) => {
                            this.remote.joining.remove(&nearby.id);
                            this.remote.join_jobs.remove(&nearby.id);
                            let name = if name.is_empty() { nearby.name.clone() } else { name };
                            this.add_with_id(name, Via::Link { url: nearby.url.trim_end_matches('/').to_string() }, Some(token), Some(id), cx);
                        }
                        Some(crate::screen::Joined::No(why)) => {
                            this.remote.join_jobs.remove(&nearby.id);
                            this.remote.joining.insert(nearby.id.clone(), Joining::Failed(why));
                        }
                    }
                    cx.notify();
                });
                if done {
                    break;
                }
            }
        })
        .detach();
        cx.notify();
    }

    /// Stop waiting to join a computer.
    pub fn cancel_join(&mut self, hub_id: &str, cx: &mut Context<Self>) {
        if let Some(job) = self.remote.join_jobs.remove(hub_id) {
            job.abort();
        }
        self.remote.joining.remove(hub_id);
        cx.notify();
    }
}

/// One round of asking the hubs.
#[derive(Default)]
struct Polled {
    joins: Option<Vec<JoinRequest>>,
    wanted: bool,
    nearby: Option<Vec<Nearby>>,
    screens: HashMap<ComputerId, ScreenStatus>,
    /// Hub ids learned, by computer.
    ids: HashMap<ComputerId, Hello>,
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
