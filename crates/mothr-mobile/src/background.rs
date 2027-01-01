//! The computers while the app isn't on screen: stay connected, and turn what the user wants to
//! hear about into notifications. A request an agent is blocked on can be answered from its own.
//!
//! On screen, the app has its own connections, and shows what needs the user itself. The process may
//! also run with no screen at all, when the system brings the connection service back.

use crate::bridge::{Notice, NoticeLook, NoticeReply, Ring, shell};
use crate::saved::{self, Computer, Saved};
use chrono::{DateTime, TimeDelta, Utc};
use mothr_client::{Client, ClientError, ConnectionState, News, NotifyKind};
use mothr_core::{AppCommand, Fresh, NotifyStyle, SessionCommand, join_context};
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
/// How far back the system may have kept the process from running without anything going untold.
const MISSED: TimeDelta = TimeDelta::minutes(5);

static WATCH: Mutex<Watch> = Mutex::new(Watch::new());

struct Watched {
    computer: Computer,
    client: Client,
    /// Connected from here.
    on: bool,
    /// What was told about. An answered request stays known until the computer has the answer.
    fresh: Fresh,
    /// Looked at since it was connected from here.
    looked: bool,
    /// Asked to follow the user's GitHub notifications, over this connection.
    asked_inbox: bool,
    /// The keys whose notification is up, and goes when they are over.
    shown: HashSet<String>,
    /// The user is at that computer, in Mothr.
    at_desk: bool,
}

impl Watched {
    fn new(computer: Computer, client: Client) -> Self {
        Self { computer, client, on: false, fresh: Fresh::default(), looked: false, asked_inbox: false, shown: HashSet::new(), at_desk: false }
    }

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
    }

    /// Notify about what is new since `since`, and withdraw what is over. Returns when to look
    /// again although nothing changed.
    fn track(&mut self, saved: &Saved, label: Option<&str>, since: DateTime<Utc>) -> Option<Duration> {
        let info = self.client.connection();
        let connected = info.state == ConnectionState::Connected;
        self.asked_inbox &= connected;
        // What was there before the connection dropped says nothing about now.
        if !self.on || !info.loaded || !connected {
            return None;
        }
        if !self.asked_inbox && saved.notifications.is_on(NotifyKind::GithubInbox) {
            self.asked_inbox = true;
            let client = self.client.clone();
            std::thread::spawn(move || _ = futures::executor::block_on(client.command(AppCommand::WatchGithubInbox)));
        }
        let (news, desk) = self.client.with(|s| (s.news(), s.desk));
        let news: Vec<News> = news.into_iter().filter(|n| saved.notifications.is_on(n.kind)).collect();
        if desk.here && !self.at_desk {
            // Whatever rings is on the screen in front of them now.
            for n in news.iter().filter(|n| self.shown.contains(&n.key) && saved.notifications.style(n.kind) == NotifyStyle::Ring) {
                shell().notifier.withdraw(self.notice_key(&n.key));
                shell().notifier.show(notice(self.notice_key(&n.key), self.computer.id(), label, saved, n, true));
            }
        }
        self.at_desk = desk.here;
        let changed = self.fresh.look(news, Utc::now(), desk);
        let first = !std::mem::replace(&mut self.looked, true);
        for n in changed.new {
            // The user has seen it in the app: it is only there to be found again.
            let quiet = first && n.at < since;
            shell().notifier.show(notice(self.notice_key(&n.key), self.computer.id(), label, saved, &n, quiet));
            self.shown.insert(n.key);
        }
        changed.gone.iter().for_each(|k| self.withdraw(k));
        changed.again
    }
}

fn look(kind: NotifyKind) -> NoticeLook {
    match kind {
        NotifyKind::Permission => NoticeLook::Permission,
        NotifyKind::Question => NoticeLook::Question,
        NotifyKind::Finished => NoticeLook::Done,
        NotifyKind::Failed | NotifyKind::RunFailed => NoticeLook::Failed,
        _ => NoticeLook::News,
    }
}

fn notice(key: String, computer: &str, label: Option<&str>, saved: &Saved, n: &News, quiet: bool) -> Notice {
    let rings = saved.notifications.style(n.kind) == NotifyStyle::Ring && !quiet;
    Notice {
        key,
        computer: computer.to_string(),
        chat: n.chat.map(|c| c.to_string()).unwrap_or_default(),
        url: n.url.clone(),
        link: n.link().map(|(label, _)| label.to_string()),
        look: look(n.kind),
        waiting: n.kind.is_waiting(),
        quiet,
        ring: rings.then(|| saved.ring()),
        title: n.title.clone(),
        body: n.body.clone(),
        context: join_context(&[label.unwrap_or_default(), &n.context]),
        color: n.color,
        replies: n
            .replies
            .iter()
            .filter_map(|r| Some(NoticeReply { label: r.label.clone(), allow: r.allow, command: serde_json::to_string(&r.command).ok()? }))
            .collect(),
        updated_ms: n.at.timestamp_millis(),
    }
}

/// Show one that means nothing, to see and hear what they are like.
pub fn try_out(style: NotifyStyle) {
    // One from before is still up: this one should be heard too.
    shell().notifier.withdraw("try".into());
    let ring = (style == NotifyStyle::Ring).then(|| Ring { after_secs: 0, ..saved::load().ring() });
    shell().notifier.show(Notice {
        key: "try".into(),
        computer: String::new(),
        chat: String::new(),
        url: None,
        link: None,
        look: NoticeLook::Question,
        waiting: true,
        quiet: false,
        title: if ring.is_some() { "Test call" } else { "Notifications are working" }.into(),
        body: "When an agent has a question, you can read it here and pick an answer.".into(),
        context: "Mothr".into(),
        color: VIOLET,
        ring,
        replies: vec![],
        updated_ms: Utc::now().timestamp_millis(),
    });
}

/// Mothr's own color.
const VIOLET: u32 = 0x8B7CF6;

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
    /// When the app left the screen: what happened before, the user has seen there.
    since: Option<DateTime<Utc>>,
    /// Going to look again by itself.
    again: bool,
}

impl Watch {
    const fn new() -> Self {
        Self { started: false, on_screen: false, enabled: false, stopped: false, saved: Saved::new(), computers: Vec::new(), status: String::new(), since: None, again: false }
    }

    fn since(&mut self) -> DateTime<Utc> {
        *self.since.get_or_insert_with(|| Utc::now() - MISSED)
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
                    self.computers.push(Watched::new(computer.clone(), client));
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
        let since = self.since();
        for w in &mut self.computers {
            if on && !w.on {
                (w.fresh, w.looked) = (Fresh::since(since), false);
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
        let since = self.since();
        let mut again: Option<Duration> = None;
        for w in &mut self.computers {
            let label = several.then(|| self.saved.label(&w.computer));
            let wait = w.track(&self.saved, label.as_deref(), since);
            again = again.into_iter().chain(wait).min();
        }
        if let Some(wait) = again.filter(|_| !std::mem::replace(&mut self.again, true)) {
            std::thread::spawn(move || {
                std::thread::sleep(wait);
                let mut watch = WATCH.lock();
                watch.again = false;
                watch.track();
            });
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
    if !on && (watch.on_screen || watch.since.is_none()) {
        watch.since = Some(Utc::now());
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
            // Off the shade right away; it stays known until the computer has it.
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
        w.fresh.forget(key);
    }
    watch.track();
    shell().notifier.failed(reason);
}

/// What a notification tells was looked at. When the computer can't be told, it stays new there.
pub fn seen(notice_key: &str, computer: &str) {
    let found = {
        let watch = WATCH.lock();
        let w = watch.computers.iter().find(|w| w.computer.id() == computer);
        w.and_then(|w| Some((w.client.clone(), News::alert_of(notice_key.strip_prefix(&w.notice_key(""))?)?.to_string())))
    };
    if let Some((client, id)) = found
        && let Err(e) = post(client, AppCommand::SeeAlerts { ids: vec![id] })
    {
        log::debug!("{computer}: {e}");
    }
}

fn send(client: Option<Client>, chat: &str, command: &str) -> Result<(), String> {
    let client = client.ok_or("That computer isn't paired anymore")?;
    let id = chat.parse().map_err(|_| "That chat is gone")?;
    let command: SessionCommand = serde_json::from_str(command).map_err(|e| e.to_string())?;
    post(client, AppCommand::Session { id, command })
}

fn post(client: Client, command: AppCommand) -> Result<(), String> {
    let (tx, rx) = mpsc::channel::<Result<(), ClientError>>();
    std::thread::spawn(move || {
        let sent = futures::executor::block_on(client.command(command));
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
