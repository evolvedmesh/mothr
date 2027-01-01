//! Notifications: what can be told about, how loudly, and what each one says.
//!
//! The chats themselves say who needs the user ([`crate::attention`]); what happens outside them (a
//! workflow run, a pull request, a limit) the hub tells as an [`Alert`]. Either becomes [`News`],
//! which every device shows in its own way, as its own [`NotifyPrefs`] say.

use crate::{Attention, NoticeLevel, QuickReply, SessionId};
use chrono::{DateTime, TimeDelta, Utc};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap, HashSet};

/// Something a person may want to hear about while they aren't looking.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NotifyKind {
    /// An agent asked something and waits.
    Question,
    /// An agent needs a tool approved and waits.
    Permission,
    /// An agent finished its turn, and nobody has looked at the chat since.
    Finished,
    /// An agent stopped with an error, and nobody has looked at the chat since.
    Failed,
    /// A GitHub Actions run failed.
    RunFailed,
    /// A GitHub Actions run passed.
    RunPassed,
    /// A chat's pull request was reviewed, commented on, merged or closed.
    PullRequest,
    /// Something new in the user's own GitHub notifications.
    GithubInbox,
    /// An account is close to one of its limits.
    LimitNear,
    /// A limit that was nearly used up started over.
    LimitReset,
}

/// The headings notifications are listed under.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NotifyGroup {
    Chats,
    Github,
    Limits,
}

impl NotifyGroup {
    pub const ALL: [NotifyGroup; 3] = [NotifyGroup::Chats, NotifyGroup::Github, NotifyGroup::Limits];

    pub fn label(self) -> &'static str {
        match self {
            NotifyGroup::Chats => "Chats",
            NotifyGroup::Github => "GitHub",
            NotifyGroup::Limits => "Limits",
        }
    }

    pub fn kinds(self) -> impl Iterator<Item = NotifyKind> {
        NotifyKind::ALL.into_iter().filter(move |k| k.group() == self)
    }
}

impl NotifyKind {
    pub const ALL: [NotifyKind; 10] = [
        NotifyKind::Question,
        NotifyKind::Permission,
        NotifyKind::Finished,
        NotifyKind::Failed,
        NotifyKind::RunFailed,
        NotifyKind::RunPassed,
        NotifyKind::PullRequest,
        NotifyKind::GithubInbox,
        NotifyKind::LimitNear,
        NotifyKind::LimitReset,
    ];

    /// The agent can't go on without an answer.
    pub fn is_waiting(self) -> bool {
        matches!(self, NotifyKind::Question | NotifyKind::Permission)
    }

    pub fn group(self) -> NotifyGroup {
        match self {
            NotifyKind::Question | NotifyKind::Permission | NotifyKind::Finished | NotifyKind::Failed => NotifyGroup::Chats,
            NotifyKind::RunFailed | NotifyKind::RunPassed | NotifyKind::PullRequest | NotifyKind::GithubInbox => NotifyGroup::Github,
            NotifyKind::LimitNear | NotifyKind::LimitReset => NotifyGroup::Limits,
        }
    }

    /// As it is stored and sent.
    pub fn id(self) -> &'static str {
        match self {
            NotifyKind::Question => "question",
            NotifyKind::Permission => "permission",
            NotifyKind::Finished => "finished",
            NotifyKind::Failed => "failed",
            NotifyKind::RunFailed => "run_failed",
            NotifyKind::RunPassed => "run_passed",
            NotifyKind::PullRequest => "pull_request",
            NotifyKind::GithubInbox => "github_inbox",
            NotifyKind::LimitNear => "limit_near",
            NotifyKind::LimitReset => "limit_reset",
        }
    }

    /// What happened, as it reads after "when".
    pub fn label(self) -> &'static str {
        match self {
            NotifyKind::Question => "An agent asks you a question",
            NotifyKind::Permission => "An agent needs your permission",
            NotifyKind::Finished => "An agent finishes",
            NotifyKind::Failed => "An agent stops with an error",
            NotifyKind::RunFailed => "A GitHub Actions run fails",
            NotifyKind::RunPassed => "A GitHub Actions run passes",
            NotifyKind::PullRequest => "Someone responds to your pull request",
            NotifyKind::GithubInbox => "You get a GitHub notification",
            NotifyKind::LimitNear => "You are close to a usage limit",
            NotifyKind::LimitReset => "A usage limit resets",
        }
    }

    /// When exactly a device is told, for the settings.
    pub fn detail(self) -> &'static str {
        match self {
            NotifyKind::Question => "The agent has stopped and can't continue until you reply. You can often answer from the notification itself.",
            NotifyKind::Permission => "The agent wants to run a command or edit a file, and waits for you to allow or deny it.",
            NotifyKind::Finished => "Sent when an agent has done what you asked. You won't get it for a chat you are already looking at.",
            NotifyKind::Failed => "Sent when something goes wrong and an agent can't finish. Open the chat to see the error and try again.",
            NotifyKind::RunFailed => "Covers repos you have pinned, used recently or have a chat open in.",
            NotifyKind::RunPassed => "Covers the same repos. If they run workflows all day, expect a lot of these.",
            NotifyKind::PullRequest => "Sent when a pull request from one of your chats is reviewed, commented on, merged or closed.",
            NotifyKind::GithubInbox => "Mentions, review requests and replies from your GitHub account. Mothr checks for new ones every minute.",
            NotifyKind::LimitNear => "Sent when an account has used most of its allowance, so you can slow down or switch accounts.",
            NotifyKind::LimitReset => "Sent when an account that was almost out of usage can be used normally again.",
        }
    }

    /// What the button that opens its page says.
    pub fn link_label(self) -> &'static str {
        match self {
            NotifyKind::RunFailed | NotifyKind::RunPassed => "Open the run",
            NotifyKind::PullRequest => "Open the pull request",
            _ => "Open on GitHub",
        }
    }

    /// What a device does about it until the user says otherwise.
    pub fn usual(self) -> NotifyStyle {
        if self.is_waiting() { NotifyStyle::Ring } else { NotifyStyle::Off }
    }
}

/// How a device tells.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NotifyStyle {
    #[default]
    Off,
    /// A notification.
    Notify,
    /// Ring like a call, over the lock screen. A device that can't shows a notification.
    Ring,
}

impl NotifyStyle {
    pub fn is_on(self) -> bool {
        self != NotifyStyle::Off
    }

    pub fn label(self) -> &'static str {
        match self {
            NotifyStyle::Off => "Off",
            NotifyStyle::Notify => "Notify",
            NotifyStyle::Ring => "Ring",
        }
    }
}

/// What one device tells about, and how. It holds only what the user chose: the rest is
/// [`NotifyKind::usual`].
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct NotifyPrefs {
    #[serde(deserialize_with = "crate::config::lenient_map")]
    pub chosen: BTreeMap<NotifyKind, NotifyStyle>,
}

impl NotifyPrefs {
    pub const fn new() -> Self {
        Self { chosen: BTreeMap::new() }
    }

    pub fn style(&self, kind: NotifyKind) -> NotifyStyle {
        self.chosen.get(&kind).copied().unwrap_or(kind.usual())
    }

    pub fn is_on(&self, kind: NotifyKind) -> bool {
        self.style(kind).is_on()
    }

    pub fn set(&mut self, kind: NotifyKind, style: NotifyStyle) {
        if style == kind.usual() {
            self.chosen.remove(&kind);
        } else {
            self.chosen.insert(kind, style);
        }
    }

    /// On or off, for a device that has one way to tell. On is the usual way where that isn't off.
    pub fn switch(&mut self, kind: NotifyKind, on: bool) {
        let on_style = if kind.usual().is_on() { kind.usual() } else { NotifyStyle::Notify };
        self.set(kind, if on { on_style } else { NotifyStyle::Off });
    }

    /// Whether Mothr lists it among what is new: whatever belongs to a chat, and what the user
    /// wants to hear about. A chat's run that passed is as it should be.
    pub fn lists(&self, a: &Alert) -> bool {
        self.is_on(a.kind) || (a.chat.is_some() && a.kind != NotifyKind::RunPassed)
    }

    pub fn any_on(&self) -> bool {
        NotifyKind::ALL.into_iter().any(|k| self.is_on(k))
    }
}

/// Something that happened outside the chats, told by the hub. Every alert is sent; the devices
/// decide which they show.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Alert {
    /// The same for the same news.
    pub id: String,
    pub kind: NotifyKind,
    pub title: String,
    #[serde(default)]
    pub text: String,
    /// Where it is from: a repo, an account.
    #[serde(default)]
    pub context: String,
    /// The chat it is about.
    #[serde(default)]
    pub chat: Option<SessionId>,
    /// The page that shows it.
    #[serde(default)]
    pub url: Option<String>,
    pub at: DateTime<Utc>,
    /// The user has read it, on any device.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub seen: bool,
}

impl Alert {
    /// The page that shows it, if it is one to open.
    pub fn page(&self) -> Option<&str> {
        self.url.as_deref().filter(|u| u.starts_with("https://"))
    }
}

/// How many alerts the hub keeps for a device that was away.
pub const ALERTS_KEPT: usize = 40;

/// Keep `alert` with the others, oldest first. `false`: it is there already.
pub fn keep_alert(alerts: &mut Vec<Alert>, alert: Alert) -> bool {
    if alerts.iter().any(|a| a.id == alert.id) {
        return false;
    }
    alerts.push(alert);
    let extra = alerts.len().saturating_sub(ALERTS_KEPT);
    alerts.drain(..extra);
    true
}

/// The user read these. Returns which of them they hadn't.
pub fn see_alerts(alerts: &mut [Alert], ids: &[String]) -> Vec<String> {
    let new = alerts.iter_mut().filter(|a| !a.seen && ids.contains(&a.id));
    new.map(|a| {
        a.seen = true;
        a.id.clone()
    })
    .collect()
}

/// Whether the user is at a Mothr desktop app, which shows everything there is: until they leave
/// it, other devices neither notify nor ring.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Desk {
    pub here: bool,
    /// When they came. Once they left: when they were last seen there.
    pub since: Option<DateTime<Utc>>,
}

/// A notification, ready to be shown.
#[derive(Debug, Clone, PartialEq)]
pub struct News {
    /// Stays the same for as long as this is the thing to look at, so it is told about once and
    /// can be taken back.
    pub key: String,
    pub kind: NotifyKind,
    pub title: String,
    pub body: String,
    /// "mothr · Fix the tests".
    pub context: String,
    /// The chat to open.
    pub chat: Option<SessionId>,
    /// The page that shows it. With a chat too, the chat is what a click opens.
    pub url: Option<String>,
    /// 0xRRGGBB
    pub color: u32,
    pub replies: Vec<QuickReply>,
    pub at: DateTime<Utc>,
}

impl News {
    /// The [`Alert`] it is from, to say that it was read ([`crate::AppCommand::SeeAlerts`]).
    pub fn alert_id(&self) -> Option<&str> {
        Self::alert_of(&self.key)
    }

    /// The same, where only the `key` was kept.
    pub fn alert_of(key: &str) -> Option<&str> {
        key.strip_prefix(ALERT_KEY)
    }

    /// The button for its page, where a click on the rest opens its chat.
    pub fn link(&self) -> Option<(&'static str, &str)> {
        self.url.as_deref().filter(|_| self.chat.is_some()).map(|url| (self.kind.link_label(), url))
    }
}

const ALERT_KEY: &str = "alert/";

/// Mothr's own colour, for what no agent said.
const VIOLET: u32 = 0x8B7CF6;

impl From<&Attention> for News {
    fn from(a: &Attention) -> Self {
        News {
            key: a.key.clone(),
            kind: a.kind,
            title: a.title.clone(),
            body: a.text.clone(),
            context: join_context(&[&a.project, &a.chat_title]),
            chat: Some(a.chat),
            url: None,
            color: a.agent.accent(),
            replies: a.replies.clone(),
            at: a.at,
        }
    }
}

impl From<&Alert> for News {
    fn from(a: &Alert) -> Self {
        News {
            key: format!("{ALERT_KEY}{}", a.id),
            kind: a.kind,
            title: a.title.clone(),
            body: a.text.clone(),
            context: a.context.clone(),
            chat: a.chat,
            url: a.page().map(String::from),
            color: VIOLET,
            replies: vec![],
            at: a.at,
        }
    }
}

/// The parts that say something, each once.
pub fn join_context(parts: &[&str]) -> String {
    let mut said: Vec<&str> = Vec::new();
    for part in parts.iter().map(|p| p.trim()) {
        if !part.is_empty() && !said.contains(&part) {
            said.push(part);
        }
    }
    said.join(" · ")
}

/// How long a chat must stay unread before its end is told: one that is on screen somewhere is
/// read right away.
const UNREAD_FOR: TimeDelta = TimeDelta::seconds(2);

/// Tells what is new in a list of [`News`] that is looked at again and again. What is there at the
/// first look isn't: nobody wants to hear about yesterday when an app starts.
#[derive(Debug, Default)]
pub struct Fresh {
    known: HashSet<String>,
    /// Seen, but not for long enough to be told.
    held: HashMap<String, DateTime<Utc>>,
    started: bool,
    since: Option<DateTime<Utc>>,
}

/// What changed between two looks.
#[derive(Debug, Default, PartialEq)]
pub struct Changed {
    pub new: Vec<News>,
    /// The keys of what was answered, read or is over.
    pub gone: Vec<String>,
    /// Something may be new once this has passed: look again then.
    pub again: Option<std::time::Duration>,
}

impl Fresh {
    /// For someone who was told nothing after `since`: what happened from then on is new at the
    /// first look too, and so is every request that still waits.
    pub fn since(since: DateTime<Utc>) -> Self {
        Self { since: Some(since), ..Default::default() }
    }

    /// While the user is at their desk nothing is new. What still waits for them when they leave
    /// is, and so is what happened after they were last seen.
    pub fn look(&mut self, news: Vec<News>, now: DateTime<Utc>, desk: Desk) -> Changed {
        let keys: HashSet<&str> = news.iter().map(|n| n.key.as_str()).collect();
        let gone: Vec<String> = self.known.iter().filter(|k| !keys.contains(k.as_str())).cloned().collect();
        gone.iter().for_each(|k| _ = self.known.remove(k));
        self.held.retain(|k, _| keys.contains(k.as_str()));
        let mut out = Changed { gone, ..Default::default() };
        for n in news {
            if self.known.contains(&n.key) {
                continue;
            }
            if !self.started && !self.since.is_some_and(|t| n.at >= t || n.kind.is_waiting()) {
                self.known.insert(n.key);
                continue;
            }
            if desk.here {
                continue;
            }
            if !n.kind.is_waiting() && desk.since.is_some_and(|t| n.at < t) {
                self.known.insert(n.key);
                continue;
            }
            if matches!(n.kind, NotifyKind::Finished | NotifyKind::Failed) {
                let left = UNREAD_FOR - (now - *self.held.entry(n.key.clone()).or_insert(now));
                if let Some(left) = left.to_std().ok().filter(|l| !l.is_zero()) {
                    out.again = Some(out.again.map_or(left, |a| a.min(left)));
                    continue;
                }
                self.held.remove(&n.key);
            }
            self.known.insert(n.key.clone());
            out.new.push(n);
        }
        self.started = true;
        out
    }

    /// Tell this again when it is still there at the next look.
    pub fn forget(&mut self, key: &str) {
        self.known.remove(key);
    }
}

impl NotifyKind {
    /// How a toast for it looks.
    pub fn level(self) -> NoticeLevel {
        match self {
            NotifyKind::Failed | NotifyKind::RunFailed | NotifyKind::LimitNear => NoticeLevel::Warning,
            _ => NoticeLevel::Info,
        }
    }
}

/// Alerts from a hub that may know kinds this version doesn't: those are left out.
pub(crate) fn lenient_alerts<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Vec<Alert>, D::Error> {
    let all = Vec::<serde_json::Value>::deserialize(d)?;
    Ok(all.into_iter().filter_map(|v| serde_json::from_value(v).ok()).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn alert(id: &str) -> Alert {
        Alert { id: id.into(), kind: NotifyKind::RunFailed, title: "CI failed".into(), text: String::new(), context: "acme/widgets".into(), chat: None, url: None, at: Utc::now(), seen: false }
    }

    #[test]
    fn only_waiting_chats_notify_until_told_otherwise() {
        let mut p = NotifyPrefs::default();
        let on: Vec<_> = NotifyKind::ALL.into_iter().filter(|k| p.is_on(*k)).collect();
        assert_eq!(on, [NotifyKind::Question, NotifyKind::Permission]);
        assert_eq!(p.style(NotifyKind::Question), NotifyStyle::Ring);
        p.set(NotifyKind::RunFailed, NotifyStyle::Ring);
        p.switch(NotifyKind::Finished, true);
        p.switch(NotifyKind::Question, false);
        assert_eq!(serde_json::to_string(&p).unwrap(), r#"{"question":"off","finished":"notify","run_failed":"ring"}"#);
        // Back to the usual leaves nothing behind.
        p.switch(NotifyKind::Question, true);
        p.switch(NotifyKind::Finished, false);
        p.set(NotifyKind::RunFailed, NotifyStyle::Off);
        assert_eq!(p, NotifyPrefs::default());
    }

    #[test]
    fn choices_of_another_version_are_skipped() {
        let p: NotifyPrefs = serde_json::from_str(r#"{"finished":"notify","moon_phase":"ring","failed":"sing"}"#).unwrap();
        assert_eq!(p.chosen, BTreeMap::from([(NotifyKind::Finished, NotifyStyle::Notify)]));
    }

    #[test]
    fn ids_are_what_is_stored() {
        for k in NotifyKind::ALL {
            assert_eq!(serde_json::to_value(k).unwrap(), k.id());
        }
        assert_eq!(NotifyGroup::ALL.into_iter().flat_map(NotifyGroup::kinds).count(), NotifyKind::ALL.len());
    }

    #[test]
    fn an_alert_is_kept_once() {
        let mut kept = vec![];
        for i in 0..ALERTS_KEPT + 5 {
            assert!(keep_alert(&mut kept, alert(&i.to_string())));
        }
        assert_eq!((kept.len(), kept[0].id.as_str()), (ALERTS_KEPT, "5"));
        assert!(!keep_alert(&mut kept, alert("7")));
    }

    #[test]
    fn a_snapshot_with_an_unknown_alert_still_loads() {
        let mut known = serde_json::to_value(crate::HubSnapshot { alerts: vec![alert("a")], ..Default::default() }).unwrap();
        known["alerts"].as_array_mut().unwrap().push(serde_json::json!({"id": "b", "kind": "moon_phase", "title": "Full", "at": Utc::now()}));
        let s: crate::HubSnapshot = serde_json::from_value(known).unwrap();
        assert_eq!(s.alerts.iter().map(|a| a.id.as_str()).collect::<Vec<_>>(), ["a"]);
    }

    fn keys(news: &[News]) -> Vec<&str> {
        news.iter().map(|n| n.key.as_str()).collect()
    }

    #[test]
    fn what_was_there_at_the_start_is_not_news() {
        let news = |ids: &[&str]| ids.iter().map(|i| News::from(&alert(i))).collect::<Vec<_>>();
        let (mut f, now) = (Fresh::default(), Utc::now());
        assert_eq!(f.look(news(&["a", "b"]), now, Desk::default()), Changed::default());
        let c = f.look(news(&["b", "c"]), now, Desk::default());
        assert_eq!((keys(&c.new), c.gone), (vec!["alert/c"], vec!["alert/a".to_string()]));
        assert_eq!(f.look(news(&["b", "c"]), now, Desk::default()), Changed::default());
        f.forget("alert/c");
        assert_eq!(keys(&f.look(news(&["b", "c"]), now, Desk::default()).new), ["alert/c"]);
    }

    #[test]
    fn someone_who_was_away_hears_what_they_missed() {
        let t = Utc::now();
        let at = |id: &str, kind, secs| News::from(&Alert { kind, at: t + TimeDelta::seconds(secs), ..alert(id) });
        let mut f = Fresh::since(t);
        let first = f.look(vec![at("old", NotifyKind::RunFailed, -60), at("new", NotifyKind::RunFailed, 1), at("asks", NotifyKind::Question, -60)], t, Desk::default());
        assert_eq!(keys(&first.new), ["alert/new", "alert/asks"]);
    }

    #[test]
    fn a_finished_chat_that_is_read_at_once_is_not_news() {
        let done = || vec![News::from(&Alert { kind: NotifyKind::Finished, ..alert("a") })];
        let (mut f, t) = (Fresh::default(), Utc::now());
        f.look(vec![], t, Desk::default());
        let c = f.look(done(), t, Desk::default());
        assert_eq!((c.new.len(), c.again), (0, Some(std::time::Duration::from_secs(2))));
        // Read before the time was up.
        assert_eq!(f.look(vec![], t + TimeDelta::seconds(1), Desk::default()), Changed::default());
        f.look(done(), t, Desk::default());
        assert_eq!(f.look(done(), t + TimeDelta::seconds(1), Desk::default()).again, Some(std::time::Duration::from_secs(1)));
        assert_eq!(keys(&f.look(done(), t + TimeDelta::seconds(2), Desk::default()).new), ["alert/a"]);
        assert_eq!(f.look(done(), t + TimeDelta::seconds(9), Desk::default()), Changed::default());
    }

    #[test]
    fn pages_are_https_only() {
        let page = |u: &str| News::from(&Alert { url: Some(u.into()), ..alert("a") }).url;
        assert_eq!(page("https://github.com/a/b"), Some("https://github.com/a/b".into()));
        assert_eq!(page("javascript:alert(1)"), None);
    }

    #[test]
    fn other_devices_wait_while_the_user_is_at_their_desk() {
        let t = Utc::now();
        let at = |id: &str, kind, secs| News::from(&Alert { kind, at: t + TimeDelta::seconds(secs), ..alert(id) });
        let all = || vec![at("asks", NotifyKind::Question, 10), at("before", NotifyKind::RunFailed, 20), at("after", NotifyKind::RunFailed, 50)];
        let mut f = Fresh::default();
        f.look(vec![], t, Desk::default());
        let here = Desk { here: true, since: Some(t) };
        assert_eq!(f.look(all(), t + TimeDelta::seconds(60), here), Changed::default());
        // They left unnoticed at 40 s: what still waits, and what they can't have seen.
        let left = Desk { here: false, since: Some(t + TimeDelta::seconds(40)) };
        assert_eq!(keys(&f.look(all(), t + TimeDelta::seconds(160), left).new), ["alert/asks", "alert/after"]);
        // Answered at the desk: nothing to take back, and nothing to tell.
        assert_eq!(f.look(vec![], t + TimeDelta::seconds(161), here).new, []);
    }

    #[test]
    fn a_chats_news_are_listed_and_others_when_asked_for() {
        let p = NotifyPrefs::default();
        let chat = Some(SessionId::new_v4());
        assert!(!p.lists(&alert("a")));
        assert!(p.lists(&Alert { chat, ..alert("a") }));
        assert!(!p.lists(&Alert { chat, kind: NotifyKind::RunPassed, ..alert("a") }));
        let mut kept = vec![alert("a"), alert("b")];
        assert_eq!(see_alerts(&mut kept, &["b".into(), "gone".into()]), ["b"]);
        assert!(see_alerts(&mut kept, &["b".into()]).is_empty());
    }
}
