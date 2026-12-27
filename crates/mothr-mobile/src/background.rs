//! The computers while the app isn't on screen: stay connected, and turn every request an agent is
//! blocked on into a notification that can answer it.
//!
//! On screen, the app has its own connections, and shows what needs the user itself. The process may
//! also run with no screen at all, when the system brings the connection service back.

use crate::bridge::{Notice, NoticeReply, shell};
use crate::saved::{self, Computer, Saved};
use mothr_client::{Attention, AttentionKind, Client, ClientError, ConnectionState};
use mothr_core::{AppCommand, SessionCommand};
use parking_lot::Mutex;
use std::collections::HashSet;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc;
use std::time::{Duration, Instant};

/// A user who opens the app gets the first connections from there.
const START_DELAY: Duration = Duration::from_millis(1500);
/// A streaming reply is many small changes, none of which matter here.
const SETTLE: Duration = Duration::from_millis(250);
/// Android gives a notification's action ten seconds.
const ANSWER_LIMIT: Duration = Duration::from_secs(9);

static WATCH: Mutex<Watch> = Mutex::new(Watch::new());

struct Watched {
    computer: Computer,
    client: Client,
    /// Connected from here.
    on: bool,
    /// Requests that were told about, by [`Attention::key`]. They stay after an answer was given
    /// here until the computer has taken it.
    seen: HashSet<String>,
    /// Those whose notification is up.
    shown: HashSet<String>,
}

impl Watched {
    fn notice_key(&self, key: &str) -> String {
        format!("{}/{key}", self.computer.id())
    }

    fn withdraw(&mut self, key: &str) {
        if self.shown.remove(key) {
            shell().notifier.withdraw(self.notice_key(key));
        }
    }

    fn withdraw_all(&mut self) {
        for key in std::mem::take(&mut self.shown) {
            shell().notifier.withdraw(self.notice_key(&key));
        }
        self.seen.clear();
    }

    /// Notify about new requests, and withdraw the answered ones.
    fn track(&mut self, label: Option<&str>) {
        let info = self.client.connection();
        // What was there before the connection dropped says nothing about now.
        if !self.on || !info.loaded || info.state != ConnectionState::Connected {
            return;
        }
        let waiting: Vec<Attention> = self.client.with(|s| s.attention()).into_iter().filter(|a| a.kind.is_waiting()).collect();
        for a in &waiting {
            if self.seen.insert(a.key.clone()) {
                self.shown.insert(a.key.clone());
                shell().notifier.show(notice(self.notice_key(&a.key), self.computer.id(), label, a));
            }
        }
        let keys: HashSet<&String> = waiting.iter().map(|a| &a.key).collect();
        self.seen.retain(|k| keys.contains(k));
        for gone in self.shown.iter().filter(|k| !keys.contains(k)).cloned().collect::<Vec<_>>() {
            self.withdraw(&gone);
        }
    }
}

fn notice(key: String, computer: &str, label: Option<&str>, a: &Attention) -> Notice {
    let mut context: Vec<&str> = Vec::new();
    for part in [label.unwrap_or_default(), &a.project, &a.chat_title] {
        if !part.trim().is_empty() && !context.contains(&part) {
            context.push(part);
        }
    }
    Notice {
        key,
        computer: computer.to_string(),
        chat: a.chat.to_string(),
        permission: a.kind == AttentionKind::Permission,
        title: a.title.clone(),
        body: a.text.clone(),
        context: context.join(" · "),
        color: a.agent.accent(),
        replies: a
            .replies
            .iter()
            .filter_map(|r| Some(NoticeReply { label: r.label.clone(), allow: r.allow, command: serde_json::to_string(&r.command).ok()? }))
            .collect(),
        updated_ms: a.at.timestamp_millis(),
    }
}

struct Watch {
    /// Nothing connects before the app had a chance to come on screen.
    started: bool,
    on_screen: bool,
    /// The user's setting.
    enabled: bool,
    /// Disconnected from the notification, until the app is opened.
    stopped: bool,
    saved: Saved,
    computers: Vec<Watched>,
    status: String,
}

impl Watch {
    const fn new() -> Self {
        let saved = Saved { computers: Vec::new() };
        Self { started: false, on_screen: false, enabled: false, stopped: false, saved, computers: Vec::new(), status: String::new() }
    }

    /// Take over the paired computers from what the app saved.
    fn reload(&mut self) {
        self.saved = saved::load();
        let mut old = std::mem::take(&mut self.computers);
        for computer in &self.saved.computers {
            if let Some(i) = old.iter().position(|w| w.computer.link == computer.link) {
                let mut known = old.swap_remove(i);
                known.computer = computer.clone();
                self.computers.push(known);
                continue;
            }
            match Client::new(&computer.link) {
                Ok(client) => {
                    listen(&client, computer.id().to_string());
                    self.computers.push(Watched { computer: computer.clone(), client, on: false, seen: HashSet::new(), shown: HashSet::new() });
                }
                Err(e) => log::warn!("{}: {e}", computer.id()),
            }
        }
        old.iter_mut().for_each(Watched::withdraw_all);
    }

    /// Connect what should be connected now, and nothing else.
    fn settle(&mut self) {
        shell().device.keep_alive(self.enabled && !self.stopped && !self.computers.is_empty());
        if !self.started {
            return;
        }
        let on = self.enabled && !self.stopped && !self.on_screen;
        for w in &mut self.computers {
            if on && !w.on {
                w.client.connect();
            } else if !on && w.on {
                w.client.disconnect();
            }
            w.on = on;
            if !on {
                // On screen the request itself is there to see. If it is still open when the
                // app goes away, it notifies again.
                w.withdraw_all();
            }
        }
        self.track();
    }

    fn track(&mut self) {
        let several = self.saved.computers.len() > 1;
        for w in &mut self.computers {
            let label = several.then(|| self.saved.label(&w.computer));
            w.track(label.as_deref());
        }
        // The app counts for itself while it is on screen.
        if self.computers.iter().any(|w| w.on && w.client.connection().loaded) {
            badge(self.computers.iter().map(|w| w.client.connection().needs_you).sum());
        }
        let status = self.status();
        if status != self.status {
            shell().notifier.status(status.clone());
            self.status = status;
        }
    }

    /// The one line on the ongoing notification.
    fn status(&self) -> String {
        if self.on_screen {
            return "Mothr is open".into();
        }
        let info: Vec<_> = self.computers.iter().map(|w| w.client.connection()).collect();
        let connected = info.iter().filter(|i| i.state == ConnectionState::Connected).count();
        match info.iter().filter(|i| i.state == ConnectionState::Connected).map(|i| i.needs_you).sum::<usize>() {
            0 => {}
            1 => return "1 chat needs you".into(),
            n => return format!("{n} chats need you"),
        }
        match info.as_slice() {
            [] => "Disconnected".into(),
            [only] => match only.state {
                ConnectionState::Connected => format!("Connected to {}", self.computers[0].computer.name()),
                ConnectionState::Unauthorized => "Not paired anymore. Open Mothr to pair again.".into(),
                ConnectionState::Idle => "Disconnected".into(),
                _ => "Reconnecting…".into(),
            },
            all if connected == all.len() => format!("Connected to {connected} computers"),
            _ if connected == 0 => "Reconnecting…".into(),
            all => format!("Connected to {connected} of {} computers", all.len()),
        }
    }
}

/// How many chats wait for the user, on the app's icon. Only a change reaches the shell.
pub fn badge(chats: usize) {
    static LAST: AtomicUsize = AtomicUsize::new(usize::MAX);
    if LAST.swap(chats, Ordering::Relaxed) != chats {
        shell().notifier.badge(chats as u32);
    }
}

/// Look again whenever something changed on a computer. Ends with its client.
fn listen(client: &Client, id: String) {
    let changes = client.changes();
    std::thread::spawn(move || {
        while changes.recv_blocking().is_ok() {
            std::thread::sleep(SETTLE);
            while changes.try_recv().is_ok() {}
            log::debug!("{id} changed");
            WATCH.lock().track();
        }
    });
}

pub fn start() {
    {
        let mut watch = WATCH.lock();
        watch.enabled = saved::in_background();
        watch.reload();
        watch.settle();
    }
    std::thread::spawn(|| {
        std::thread::sleep(START_DELAY);
        let mut watch = WATCH.lock();
        if !watch.started {
            watch.started = true;
            watch.settle();
        }
    });
}

/// The app saved something: maybe other computers.
pub fn reload() {
    let mut watch = WATCH.lock();
    watch.reload();
    watch.settle();
}

pub fn set_enabled(on: bool) {
    saved::set_in_background(on);
    let mut watch = WATCH.lock();
    watch.enabled = on;
    watch.settle();
}

/// The app came on screen, or left it.
pub fn screen(on: bool) {
    let mut watch = WATCH.lock();
    if on {
        watch.stopped = false;
    }
    if watch.on_screen != on || !watch.started {
        (watch.on_screen, watch.started) = (on, true);
        watch.settle();
    }
}

pub fn disconnect() {
    let mut watch = WATCH.lock();
    (watch.stopped, watch.started) = (true, true);
    watch.settle();
}

/// Send a reply given from a notification to the computer that asked.
pub fn answer(notice_key: &str, computer: &str, chat: &str, command: &str) {
    let client = {
        let mut watch = WATCH.lock();
        let watched = watch.computers.iter_mut().find(|w| w.computer.id() == computer);
        watched.map(|w| {
            // Off the shade right away; it stays "seen" until the computer has it.
            if let Some(key) = notice_key.strip_prefix(&w.notice_key("")) {
                w.shown.remove(key);
            }
            w.client.clone()
        })
    };
    shell().notifier.withdraw(notice_key.to_string());

    let Err(reason) = send(client, chat, command) else { return };
    let mut watch = WATCH.lock();
    if let Some(w) = watch.computers.iter_mut().find(|w| w.computer.id() == computer)
        && let Some(key) = notice_key.strip_prefix(&w.notice_key(""))
    {
        // Still waiting: ask again.
        w.seen.remove(key);
    }
    watch.track();
    shell().notifier.failed(reason);
}

fn send(client: Option<Client>, chat: &str, command: &str) -> Result<(), String> {
    let client = client.ok_or("That computer isn't paired anymore")?;
    let id = chat.parse().map_err(|_| "That chat is gone")?;
    let command: SessionCommand = serde_json::from_str(command).map_err(|e| e.to_string())?;
    let (tx, rx) = mpsc::channel::<Result<(), ClientError>>();
    std::thread::spawn(move || {
        let sent = futures::executor::block_on(client.command(AppCommand::Session { id, command }));
        let _ = tx.send(sent.map(drop));
    });
    match rx.recv_timeout(ANSWER_LIMIT) {
        Ok(sent) => sent.map_err(|e| e.to_string()),
        Err(_) => Err("Your computer didn't answer in time".into()),
    }
}

/// One look at every computer, side by side, for a system that allows no more (iOS background
/// refresh).
pub fn check_once(limit: Duration) {
    let until = Instant::now() + limit;
    let clients: Vec<Client> = {
        let mut watch = WATCH.lock();
        if watch.on_screen || !watch.enabled {
            return;
        }
        watch.started = true;
        watch.settle();
        watch.computers.iter().map(|w| w.client.clone()).collect()
    };
    // A connection from before the app was suspended may be dead without knowing.
    clients.iter().for_each(Client::reconnect_now);
    let answered = |c: &Client| {
        let info = c.connection();
        info.state == ConnectionState::Unauthorized || (info.loaded && info.state == ConnectionState::Connected)
    };
    // Give a dead connection time to be found out.
    std::thread::sleep(Duration::from_secs(2).min(limit));
    while Instant::now() < until && !clients.iter().all(answered) {
        std::thread::sleep(SETTLE);
    }
    WATCH.lock().track();
}
