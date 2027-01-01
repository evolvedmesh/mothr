//! Telling the user what happened on any connected computer: in the system's notification center
//! while they are in another app, as a toast while Mothr has the keyboard. The settings of this
//! computer say what about ([`mothr_core::NotifyPrefs`]).
//!
//! The chats say themselves who waits ([`Store::news`]), so a notification goes away when its chat
//! was answered or read anywhere.

use crate::computers::ComputerId;
use crate::presence::{Presence, Whereabouts};
use crate::store::{LinkState, Store, StoreEvent};
use crate::system_notes::{Clicked, Note, SystemNotes};
use gpui_kit::*;
use mothr_client::local::HubClient;
use mothr_core::{AppCommand, Fresh, News, NotifyKind, SessionId, join_context};
use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// A streaming reply is many small changes, none of which matter here.
const SETTLE: Duration = Duration::from_millis(250);
/// How often to see whether the user is still here, and how long a hub believes it.
const PRESENCE_EVERY: Duration = Duration::from_secs(5);
const PRESENCE_FOR: Duration = Duration::from_secs(30);

struct Watched {
    store: Entity<Store>,
    fresh: Fresh,
    /// Asked to follow the user's GitHub notifications, over this link.
    asked_inbox: bool,
    /// When this hub was told that the user is here.
    told_here: Option<Instant>,
    _subs: [Subscription; 2],
}

pub enum AlertsEvent {
    /// A notification was clicked: show this chat, or just the window.
    Open(Option<(ComputerId, SessionId)>),
    /// Something to say in the window.
    Toast(ComputerId, News),
    /// An answer given from a notification didn't arrive.
    Failed(String),
}

impl EventEmitter<AlertsEvent> for Alerts {}

pub struct Alerts {
    /// This computer's hub: what the user wants to hear about is in its settings.
    desktop: Arc<HubClient>,
    computers: HashMap<ComputerId, Watched>,
    notes: SystemNotes,
    /// What is in the notification center, by tag.
    up: HashMap<String, (ComputerId, News)>,
    /// Going to look.
    due: bool,
    presence: Presence,
    /// The user is here, as of the last look.
    here: bool,
    /// Tells this app from another desktop's on the same hub.
    app: String,
    _tasks: [Task<()>; 2],
}

/// Whether the hub, or the store, says it in the window already.
fn said(kind: NotifyKind) -> bool {
    kind.is_waiting() || matches!(kind, NotifyKind::RunFailed | NotifyKind::RunPassed | NotifyKind::LimitNear)
}

const TRY: &str = "try";
/// The button that opens the page of a note whose click opens its chat.
const LINK: &str = "link";

fn note(tag: String, n: &News) -> Note {
    let body = if n.body.is_empty() { n.context.clone() } else { format!("{}\n{}", n.context, n.body) };
    let replies = n.replies.iter().enumerate().map(|(i, r)| (i.to_string(), r.label.clone()));
    let actions = replies.chain(n.link().map(|(label, _)| (LINK.into(), label.into()))).collect();
    Note { tag, title: n.title.clone(), body, actions, stays: n.kind.is_waiting() }
}

impl Alerts {
    pub fn new(desktop: Arc<HubClient>, cx: &mut Context<Self>) -> Self {
        let (notes, clicks) = SystemNotes::new(cx);
        let clicks = cx.spawn(async move |this, cx| {
            while let Ok(click) = clicks.recv().await {
                if this.update(cx, |this, cx| this.clicked(click, cx)).is_err() {
                    break;
                }
            }
        });
        let presence = cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(PRESENCE_EVERY).await;
                if this.update(cx, |this, cx| this.look_around(cx)).is_err() {
                    break;
                }
            }
        });
        let app = uuid::Uuid::new_v4().to_string();
        Self { desktop, computers: HashMap::new(), notes, up: HashMap::new(), due: false, presence: Presence::new(cx), here: true, app, _tasks: [clicks, presence] }
    }

    /// The user pressed a key or moved the mouse in Mothr.
    pub fn used(&mut self, cx: &mut Context<Self>) {
        self.presence.used();
        if !self.here {
            self.look_around(cx);
        }
    }

    /// See whether the user is here, and let every hub know, so their other devices wait.
    fn look_around(&mut self, cx: &mut Context<Self>) {
        let s = self.desktop.settings();
        let at = self.presence.look(Duration::from_secs(s.away_after_secs.max(1) as u64), cx);
        let here = at == Whereabouts::Here;
        if std::mem::replace(&mut self.here, here) != here {
            cx.notify();
        }
        let say = here && s.others_wait;
        for w in self.computers.values_mut() {
            let (for_secs, idle_secs) = match (say, w.told_here) {
                (true, Some(t)) if t.elapsed() < PRESENCE_FOR / 2 => continue,
                (false, None) => continue,
                (true, _) => (PRESENCE_FOR.as_secs() as u32, 0),
                (false, Some(_)) => (0, if let Whereabouts::Away(ago) = at { ago.as_secs() as u32 } else { 0 }),
            };
            w.told_here = say.then(Instant::now);
            let (hub, command) = (w.store.read(cx).hub.clone(), AppCommand::Desk { app: self.app.clone(), for_secs, idle_secs });
            // One that is older, or can't be reached now, does without.
            cx.background_executor().spawn(async move { _ = hub.dispatch(command) }).detach();
        }
    }

    /// A computer connected. What already waits there isn't news: the window shows it.
    pub fn watch(&mut self, id: ComputerId, store: Entity<Store>, cx: &mut Context<Self>) {
        self.forget(&id, cx);
        let me = id.clone();
        let subs = [
            cx.observe(&store, |this, _, cx| this.look_soon(cx)),
            cx.subscribe(&store, move |this, _, ev: &StoreEvent, _| {
                if let StoreEvent::Link(LinkState::Lost(_)) = ev
                    && let Some(w) = this.computers.get_mut(&me)
                {
                    w.asked_inbox = false;
                    w.told_here = None;
                }
            }),
        ];
        self.computers.insert(id, Watched { store, fresh: Fresh::default(), asked_inbox: false, told_here: None, _subs: subs });
        self.look(cx);
        self.look_around(cx);
    }

    pub fn forget(&mut self, id: &str, cx: &mut Context<Self>) {
        self.computers.remove(id);
        let gone: Vec<String> = self.up.iter().filter(|(_, (c, _))| c == id).map(|(t, _)| t.clone()).collect();
        gone.iter().for_each(|tag| self.withdraw(tag, cx));
    }

    /// Show one that means nothing, where the real ones come up.
    pub fn try_out(&self, cx: &App) {
        let body = "When an agent has a question, you can read it here and pick an answer.".to_string();
        self.notes.show(Note { tag: TRY.into(), title: "Notifications are working".into(), body, actions: vec![], stays: false }, cx);
    }

    fn withdraw(&mut self, tag: &str, cx: &App) {
        if self.up.remove(tag).is_some() {
            self.notes.withdraw(tag, cx);
        }
    }

    fn look_soon(&mut self, cx: &mut Context<Self>) {
        self.look_in(SETTLE, cx);
    }

    fn look_in(&mut self, wait: Duration, cx: &mut Context<Self>) {
        if std::mem::replace(&mut self.due, true) {
            return;
        }
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(wait).await;
            let _ = this.update(cx, |this, cx| {
                this.due = false;
                this.look(cx);
            });
        })
        .detach();
    }

    /// The user is in another app, or isn't here at all.
    pub fn away(&self, cx: &App) -> bool {
        !self.here || !self.presence.in_front(cx)
    }

    fn look(&mut self, cx: &mut Context<Self>) {
        let prefs = self.desktop.settings().notifications;
        let away = self.away(cx);
        let now = chrono::Utc::now();
        let (mut new, mut gone, mut again) = (vec![], vec![], None::<Duration>);
        for (id, w) in &mut self.computers {
            let store = w.store.read(cx);
            if !w.asked_inbox && prefs.is_on(NotifyKind::GithubInbox) {
                w.asked_inbox = store.hub.dispatch(AppCommand::WatchGithubInbox).is_ok();
            }
            let news = store.news().into_iter().filter(|n| prefs.is_on(n.kind)).collect();
            let changed = w.fresh.look(news, now, Default::default());
            let computer = if store.hub.is_local() { "" } else { &store.computer_name };
            new.extend(changed.new.into_iter().map(|n| (id.clone(), News { context: join_context(&[computer, &n.context]), ..n })));
            gone.extend(changed.gone.into_iter().map(|key| format!("{id}/{key}")));
            again = again.into_iter().chain(changed.again).min();
        }
        for tag in gone {
            self.withdraw(&tag, cx);
        }
        for (computer, n) in new {
            if away {
                let tag = format!("{computer}/{}", n.key);
                self.notes.show(note(tag.clone(), &n), cx);
                self.up.insert(tag, (computer, n));
            } else if !said(n.kind) {
                cx.emit(AlertsEvent::Toast(computer, n));
            }
        }
        if let Some(wait) = again {
            self.look_in(wait, cx);
        }
    }

    /// The user went to see what this is about: it is read on every device.
    pub fn seen(&self, computer: &str, n: &News, cx: &App) {
        let (Some(id), Some(w)) = (n.alert_id(), self.computers.get(computer)) else { return };
        let (hub, command) = (w.store.read(cx).hub.clone(), AppCommand::SeeAlerts { ids: vec![id.to_string()] });
        cx.background_executor().spawn(async move { _ = hub.dispatch(command) }).detach();
    }

    fn clicked(&mut self, click: Clicked, cx: &mut Context<Self>) {
        // One from before the app was restarted, or the one to try: the window at least.
        let Some((computer, n)) = self.up.get(&click.tag).cloned() else { return cx.emit(AlertsEvent::Open(None)) };
        self.withdraw(&click.tag, cx);
        self.seen(&computer, &n, cx);
        if click.action.as_deref() == Some(LINK) {
            return n.url.iter().for_each(|url| cx.open_url(url));
        }
        let reply = click.action.and_then(|a| a.parse::<usize>().ok()).and_then(|i| n.replies.get(i).cloned());
        match (reply, n.chat) {
            (Some(reply), Some(id)) => {
                let Some(w) = self.computers.get_mut(&computer) else { return };
                if let Err(e) = w.store.read(cx).hub.dispatch(AppCommand::Session { id, command: reply.command }) {
                    // Still waiting: tell it again.
                    w.fresh.forget(&n.key);
                    cx.emit(AlertsEvent::Failed(format!("Couldn't send your answer: {e:#}")));
                    self.look_soon(cx);
                }
            }
            (None, Some(id)) => cx.emit(AlertsEvent::Open(Some((computer, id)))),
            (_, None) => match &n.url {
                Some(url) => cx.open_url(url),
                None => cx.emit(AlertsEvent::Open(None)),
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::note;
    use mothr_core::{News, NotifyKind, QuickReply, SessionCommand, SessionId};

    #[test]
    fn a_question_stays_up_with_its_answers() {
        let reply = |label: &str| QuickReply { label: label.into(), allow: false, command: SessionCommand::AnswerQuestion { entry_id: "q".into(), answers: vec![vec![label.into()]] } };
        let n = News {
            key: "c/q".into(),
            kind: NotifyKind::Question,
            title: "Codex has a question".into(),
            body: "Which one?".into(),
            context: "studio · widgets".into(),
            chat: None,
            url: None,
            color: 0,
            replies: vec![reply("Postgres"), reply("SQLite")],
            at: chrono::Utc::now(),
        };
        let note = note("local/c/q".into(), &n);
        assert_eq!(note.body, "studio · widgets\nWhich one?");
        assert_eq!(note.actions, [("0".into(), "Postgres".into()), ("1".into(), "SQLite".into())]);
        assert!(note.stays);
    }

    #[test]
    fn what_has_a_chat_and_a_page_opens_both() {
        let mut a = mothr_core::Alert { id: "run/o/r/1".into(), kind: NotifyKind::RunFailed, title: "ci failed".into(), text: String::new(), context: "o/r".into(), chat: Some(SessionId::new_v4()), url: Some("https://github.com/o/r/actions/runs/1".into()), at: chrono::Utc::now(), seen: false };
        assert_eq!(note("t".into(), &News::from(&a)).actions, [("link".into(), "Open the run".into())]);
        a.chat = None;
        assert!(note("t".into(), &News::from(&a)).actions.is_empty());
    }
}
