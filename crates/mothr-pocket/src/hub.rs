//! One paired computer: its live connection and what it last said, for the screens to read.

use crate::platform::{Notifications, platform};
use crate::prefs::{self, Computer};
use gpui_kit::component::{WindowExt as _, notification::Notification};
use gpui_kit::*;
use mothr_client::{Client, ClientError, ConnectionInfo, Store};
use mothr_core::*;
use mothr_ui::host::Picture;
use mothr_ui::menus::image_format;
use std::cell::RefCell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

/// The store is read again at most this often while a reply streams in.
const FRAME: Duration = Duration::from_millis(16);

/// A chat's files are read again this long after the last thing that may have changed them.
const FILES_AFTER: Duration = Duration::from_millis(600);

pub enum HubEvent {
    /// Notices from the hub, for the screen that is up.
    Toasts(Vec<mothr_client::Toast>),
    PrDraft(SessionId),
    /// Name this file in the message of the chat.
    Mention(SessionId, PathBuf),
}

pub struct Hub {
    pub client: Client,
    /// What the computer last said. Transcripts are shared with the client, not copied.
    pub store: Store,
    pub conn: ConnectionInfo,
    pub saved: Computer,
    pictures: RefCell<HashMap<PathBuf, Picture>>,
    /// The files each chat made, as last read, for the chats that were opened.
    files: HashMap<SessionId, Vec<ChatFile>>,
    reading_files: HashMap<SessionId, Task<()>>,
    _task: Task<()>,
}

impl EventEmitter<HubEvent> for Hub {}

impl Hub {
    pub fn new(client: Client, saved: Computer, cx: &mut Context<Self>) -> Self {
        let rx = client.changes();
        client.connect();
        let task = cx.spawn(async move |this, cx| {
            while let Ok(first) = rx.recv().await {
                let mut changes = vec![first];
                while let Ok(more) = rx.try_recv() {
                    changes.push(more);
                }
                if this.update(cx, |hub: &mut Self, cx| hub.read(changes, cx)).is_err() {
                    return;
                }
                cx.background_executor().timer(FRAME).await;
            }
        });
        Self { conn: client.connection(), store: client.with(Store::clone), client, saved, pictures: RefCell::default(), files: HashMap::new(), reading_files: HashMap::new(), _task: task }
    }

    fn read(&mut self, changes: Vec<mothr_client::Change>, cx: &mut Context<Self>) {
        use mothr_client::{Change, SessionChange};
        self.refresh(cx);
        for change in changes {
            match change {
                Change::Session(id, SessionChange::PrDraft) => cx.emit(HubEvent::PrDraft(id)),
                Change::Session(id, SessionChange::Removed) => {
                    self.files.remove(&id);
                }
                Change::Session(id, what) => {
                    let Some(s) = self.session(id) else { continue };
                    // A subagent's files are in its parent's list.
                    let top = s.meta.parent.unwrap_or(id);
                    let news = match &what {
                        SessionChange::Entry(entry) => s.entries.iter().rev().find(|e| e.id() == entry).is_some_and(Entry::makes_files),
                        SessionChange::Transcript => true,
                        _ => !s.meta.status.is_live(),
                    };
                    if news && self.files.contains_key(&top) {
                        self.load_files(top, cx);
                    }
                }
                Change::Snapshot => {
                    for id in self.files.keys().copied().collect::<Vec<_>>() {
                        self.load_files(id, cx);
                    }
                }
                Change::Connection | Change::Other => {}
            }
        }
    }

    /// The files a chat and its subagents made, once [`Self::load_files`] has read them.
    pub fn chat_files(&self, id: SessionId) -> Option<&[ChatFile]> {
        self.files.get(&id).map(Vec::as_slice)
    }

    /// One file of a chat, whichever chat's list has it.
    pub fn chat_file(&self, id: SessionId, entry: &str) -> Option<ChatFile> {
        let listed = || self.files.values().flatten().find(|f| f.session == id && f.entry == entry).cloned();
        self.session(id).and_then(|s| s.file(entry)).or_else(listed)
    }

    /// Read a chat's files, and from then on whenever it may have changed them.
    pub fn load_files(&mut self, id: SessionId, cx: &mut Context<Self>) {
        let first = !self.files.contains_key(&id);
        let client = self.client.clone();
        let task = cx.spawn(async move |this, cx| {
            if !first {
                cx.background_executor().timer(FILES_AFTER).await;
            }
            let answer = client.chat_files(id).await;
            let _ = this.update(cx, |hub, cx| {
                let files = match answer {
                    Ok(files) => files,
                    // Unreachable: what was read before still holds.
                    Err(_) if hub.files.contains_key(&id) => return,
                    // A hub from before there was a list: what of the transcript is here.
                    Err(_) => hub.session(id).map(SessionState::files).unwrap_or_default(),
                };
                if hub.files.get(&id) != Some(&files) {
                    hub.files.insert(id, files);
                    cx.notify();
                }
            });
        });
        self.reading_files.insert(id, task);
    }

    /// Look at the client again (after a change made here).
    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        self.store = self.client.with(Store::clone);
        self.conn = self.client.connection();
        let toasts = self.client.take_toasts();
        if !toasts.is_empty() {
            cx.emit(HubEvent::Toasts(toasts));
        }
        if let Some(name) = self.conn.computer.clone().filter(|n| self.saved.host.as_ref() != Some(n)) {
            self.saved.host = Some(name.clone());
            let link = self.saved.link.clone();
            prefs::update(cx, |p| {
                if let Some(c) = p.computers.iter_mut().find(|c| c.link == link) {
                    c.host = Some(name);
                }
            });
        }
        cx.notify();
    }

    pub fn name(&self) -> String {
        self.saved.label()
    }

    pub fn session(&self, id: SessionId) -> Option<&SessionState> {
        self.store.sessions.get(&id).map(|s| &**s)
    }

    /// A picture by its path on the computer, fetched the first time it is asked for.
    pub fn picture(hub: &Entity<Self>, path: &Path, cx: &App) -> Picture {
        let this = hub.read(cx);
        if let Some(p) = this.pictures.borrow().get(path) {
            return p.clone();
        }
        this.pictures.borrow_mut().insert(path.to_path_buf(), Picture::Loading);
        let (bytes, path, weak) = (this.client.fetch_file(path), path.to_path_buf(), hub.downgrade());
        cx.spawn(async move |cx| {
            let picture = match (bytes.await, image_format(&path)) {
                (Ok(bytes), Some(format)) => Picture::Bytes(Arc::new(Image::from_bytes(format, bytes))),
                _ => Picture::Missing,
            };
            let _ = weak.update(cx, |hub, cx| {
                hub.pictures.borrow_mut().insert(path, picture);
                cx.notify();
            });
        })
        .detach();
        Picture::Loading
    }

    /// Show a picture under a path before the computer has it: one the user just picked.
    pub fn remember_picture(&self, path: PathBuf, bytes: Vec<u8>) {
        if let Some(format) = image_format(&path) {
            self.pictures.borrow_mut().insert(path, Picture::Bytes(Arc::new(Image::from_bytes(format, bytes))));
        }
    }
}

/// Send a command, and say so when the computer refuses it or can't be reached.
pub fn command(hub: &Entity<Hub>, command: AppCommand, window: &mut Window, cx: &mut App) {
    let answer = hub.read(cx).client.command(command);
    say_failure(answer, window, cx);
}

/// Tell the user when `answer` is an error.
pub fn say_failure<T: 'static>(answer: impl Future<Output = Result<T, ClientError>> + 'static, window: &mut Window, cx: &mut App) {
    window
        .spawn(cx, async move |cx| {
            if let Err(e) = answer.await {
                let _ = cx.update(|window, cx| fail(e.to_string(), window, cx));
            }
        })
        .detach();
}

pub fn fail(text: impl Into<SharedString>, window: &mut Window, cx: &mut App) {
    crate::platform::platform(cx).haptic(crate::platform::Haptic::Warning);
    window.push_notification(Notification::error(text), cx);
}

/// Every paired computer, all connected, and the one on screen.
pub struct Computers {
    pub list: Vec<Entity<Hub>>,
    current: usize,
    _subs: Vec<Subscription>,
}

pub enum ComputersEvent {
    /// Another computer is on screen, or none is left.
    Switched,
}

impl EventEmitter<ComputersEvent> for Computers {}

impl Computers {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let mut this = Self { list: vec![], current: 0, _subs: vec![] };
        #[cfg(target_family = "wasm")]
        match Client::of_page() {
            Ok(client) => this.push(client, Computer::default(), cx),
            Err(e) => tracing::error!("{e}"),
        }
        #[cfg(not(target_family = "wasm"))]
        {
            let saved = prefs::prefs(cx).clone();
            for c in saved.computers {
                match Client::new(&c.link) {
                    Ok(client) => this.push(client, c, cx),
                    Err(e) => tracing::warn!("a saved computer can't be used: {e}"),
                }
            }
            this.current = this.list.iter().position(|h| Some(&h.read(cx).saved.link) == saved.current.as_ref()).unwrap_or(0);
        }
        this
    }

    fn push(&mut self, client: Client, saved: Computer, cx: &mut Context<Self>) {
        let hub = cx.new(|cx| Hub::new(client, saved, cx));
        self._subs.push(cx.observe(&hub, |_, _, cx| cx.notify()));
        self.list.push(hub);
    }

    pub fn current(&self) -> Option<Entity<Hub>> {
        self.list.get(self.current).cloned()
    }

    /// Pair with the computer behind `link`, or go to it when it is paired already.
    pub fn add(&mut self, link: &str, cx: &mut Context<Self>) -> Result<(), String> {
        let client = Client::new(link).map_err(|e| e.to_string())?;
        let link = client.link();
        let at = match self.list.iter().position(|h| h.read(cx).saved.link == link) {
            Some(i) => i,
            None => {
                // The same computer with a new token takes the old one's place.
                let same = self.list.iter().position(|h| h.read(cx).client.server() == client.server());
                let saved = Computer { link: link.clone(), ..same.map(|i| self.list[i].read(cx).saved.clone()).unwrap_or_default() };
                if let Some(i) = same {
                    self.list.remove(i).read(cx).client.disconnect();
                    prefs::update(cx, |p| p.computers.retain(|c| c.link != link && client.server() != server_of(&c.link)));
                }
                prefs::update(cx, |p| p.computers.push(saved.clone()));
                self.push(client, saved, cx);
                self.list.len() - 1
            }
        };
        // Once: where it was refused, asking again opens the system's settings.
        if self.list.len() == 1 && platform(cx).notifications() == Notifications::Off {
            platform(cx).ask_notifications();
        }
        self.go(at, cx);
        Ok(())
    }

    pub fn has(&self, link: &str, cx: &App) -> bool {
        self.list.iter().any(|h| h.read(cx).saved.link == link)
    }

    pub fn switch(&mut self, link: &str, cx: &mut Context<Self>) -> bool {
        let Some(i) = self.list.iter().position(|h| h.read(cx).saved.link == link) else { return false };
        if i != self.current {
            self.go(i, cx);
        }
        true
    }

    fn go(&mut self, i: usize, cx: &mut Context<Self>) {
        self.current = i;
        let link = self.current().map(|h| h.read(cx).saved.link.clone());
        prefs::update(cx, |p| p.current = link);
        cx.emit(ComputersEvent::Switched);
        cx.notify();
    }

    pub fn rename(&mut self, link: &str, name: &str, cx: &mut Context<Self>) {
        let name = Some(name.trim().to_string()).filter(|n| !n.is_empty());
        if let Some(h) = self.list.iter().find(|h| h.read(cx).saved.link == link).cloned() {
            h.update(cx, |h, cx| {
                h.saved.name = name.clone();
                cx.notify();
            });
        }
        prefs::update(cx, |p| {
            if let Some(c) = p.computers.iter_mut().find(|c| c.link == link) {
                c.name = name;
            }
        });
    }

    pub fn remove(&mut self, link: &str, cx: &mut Context<Self>) {
        let Some(i) = self.list.iter().position(|h| h.read(cx).saved.link == link) else { return };
        self.list.remove(i).read(cx).client.disconnect();
        prefs::update(cx, |p| p.computers.retain(|c| c.link != link));
        let next = if i < self.current { self.current - 1 } else { self.current.min(self.list.len().saturating_sub(1)) };
        self.go(next, cx);
    }

    /// The app left the screen: the shell's service keeps the connections from here.
    pub fn pause(&self, cx: &App) {
        self.list.iter().for_each(|h| h.read(cx).client.disconnect());
    }

    pub fn resume(&self, cx: &App) {
        for h in &self.list {
            let client = &h.read(cx).client;
            client.connect();
            client.reconnect_now();
        }
    }

    /// Chats that wait for the user on the computers that aren't on screen.
    pub fn waiting_elsewhere(&self, cx: &App) -> usize {
        self.list.iter().enumerate().filter(|(i, _)| *i != self.current).map(|(_, h)| h.read(cx).conn.needs_you).sum()
    }
}

fn server_of(link: &str) -> String {
    mothr_client::Pairing::parse(link).map(|p| p.base).unwrap_or_default()
}
