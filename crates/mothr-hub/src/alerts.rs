//! What happens outside the chats and may be worth a notification: workflow runs, the chats' pull
//! requests, the user's GitHub notifications and account limits. Every [`Alert`] goes to every
//! device; each shows what its own settings say.

use super::*;
use mothr_core::{Alert, NotifyKind, PrDetails, PrState, ReviewDecision, WorkflowRun};
use mothr_github::inbox::Thread;
use std::time::Instant;

/// How often the user's GitHub notifications are read, once a device wants them.
const INBOX_EVERY: Duration = Duration::from_secs(60);
const TEXT_MAX: usize = 300;

#[derive(Default)]
pub(crate) struct AlertState {
    /// The latest, oldest first, for a device that was away.
    pub(crate) recent: Vec<Alert>,
    /// A device shows the user's GitHub notifications.
    inbox_wanted: bool,
    inbox_due: Option<Instant>,
    /// When each GitHub notification last changed. `None` until the first read.
    inbox_seen: Option<HashMap<String, String>>,
    /// The comments of each chat's pull request that were there already.
    comments: HashMap<SessionId, HashSet<String>>,
}

impl AlertState {
    pub(crate) fn forget(&mut self, id: SessionId) {
        self.comments.remove(&id);
    }
}

fn clip(s: &str, max: usize) -> String {
    let s = s.trim();
    if s.chars().count() <= max { s.to_string() } else { s.chars().take(max).chain(['…']).collect() }
}

pub(crate) fn run_alert(repo: &str, run: &WorkflowRun, chat: Option<SessionId>) -> Alert {
    let passed = run.state == RunState::Success;
    Alert {
        id: format!("run/{repo}/{}", run.id),
        kind: if passed { NotifyKind::RunPassed } else { NotifyKind::RunFailed },
        title: format!("{} {} on {}", run.workflow, if passed { "passed" } else { "failed" }, run.branch),
        text: clip(&run.title, TEXT_MAX),
        context: repo.to_string(),
        chat,
        url: (!run.url.is_empty()).then(|| run.url.clone()),
        at: Utc::now(),
        seen: false,
    }
}

/// The chat a run of `branch` in the repo at `paths` is about: the one that works on the branch.
pub(crate) fn chat_on<'a>(chats: impl Iterator<Item = &'a SessionMeta>, paths: &[PathBuf], branch: &str) -> Option<SessionId> {
    let on = |m: &SessionMeta| m.worktree.as_ref().is_some_and(|w| !w.removed && w.branch == branch) || m.pr.as_ref().is_some_and(|pr| pr.head == branch);
    chats
        .filter(|m| !m.archived && m.parent.is_none() && !branch.is_empty() && on(m))
        .filter(|m| std::iter::once(&m.project).chain(&m.extra_projects).any(|p| paths.contains(p)))
        .max_by_key(|m| m.updated_at)
        .map(|m| m.id)
}

/// A comment of a pull request, as it is told apart from the others.
fn comments(pr: &PrDetails) -> impl Iterator<Item = (String, &mothr_core::ReviewThread, &mothr_core::ThreadComment)> {
    pr.threads.iter().flat_map(|t| {
        t.comments.iter().enumerate().map(move |(i, c)| (if c.url.is_empty() { format!("{}/{i}", t.id) } else { c.url.clone() }, t, c))
    })
}

/// What moved on a chat's pull request since `before`. `known` are the comments that were there;
/// `me` is the GitHub user Mothr is signed in as, whose own doings are no news.
fn pr_alerts(chat: SessionId, before: &PrDetails, now: &PrDetails, known: &HashSet<String>, me: &str) -> Vec<Alert> {
    if before.number != now.number {
        return vec![];
    }
    let alert = |what: String, title: String, text: String, url: &str| Alert {
        id: format!("pr/{}/{what}", now.url),
        kind: NotifyKind::PullRequest,
        title,
        text,
        context: now.title.clone(),
        chat: Some(chat),
        url: Some(if url.is_empty() { now.url.clone() } else { url.to_string() }),
        at: Utc::now(),
        seen: false,
    };
    let mut out = vec![];
    if before.state.is_live() && !now.state.is_live() {
        let verb = if now.state == PrState::Merged { "merged" } else { "closed" };
        out.push(alert(verb.into(), format!("#{} was {verb}", now.number), String::new(), ""));
    }
    if before.review != now.review {
        let title = match now.review {
            ReviewDecision::Approved => Some(format!("#{} was approved", now.number)),
            ReviewDecision::ChangesRequested => Some(format!("Changes requested on #{}", now.number)),
            ReviewDecision::None | ReviewDecision::ReviewRequired => None,
        };
        // A review can be given again after more commits.
        out.extend(title.map(|t| alert(format!("review/{}", Utc::now().timestamp()), t, String::new(), "")));
    }
    let new: Vec<_> = comments(now).filter(|(key, _, c)| !known.contains(key) && !c.author.eq_ignore_ascii_case(me)).collect();
    match new.as_slice() {
        [] => {}
        [(key, thread, c)] => out.push(alert(
            format!("comment/{key}"),
            format!("{} commented on #{}", if c.author.is_empty() { "Someone" } else { &c.author }, now.number),
            clip(&if thread.path.is_some() { format!("{}\n{}", thread.place(), c.body) } else { c.body.clone() }, TEXT_MAX),
            &c.url,
        )),
        [(key, _, first), ..] => {
            out.push(alert(format!("comment/{key}"), format!("{} new comments on #{}", new.len(), now.number), clip(&first.body, TEXT_MAX), ""))
        }
    }
    out
}

/// Limits that `now` is close to and `before` wasn't, and the ones that were nearly used up and
/// started over. `who` is the account ("Claude · Work").
fn limit_alerts(before: &ProviderUsage, now: &ProviderUsage, warn_at: f32, who: &str) -> Vec<Alert> {
    let mut out = vec![];
    for w in &now.windows {
        let Some(was) = before.windows.iter().find(|b| b.kind == w.kind && b.label == w.label) else { continue };
        // The time a window resets wobbles by seconds between two reads; the hour it is in doesn't.
        let hour = |t: Option<DateTime<Utc>>| t.map_or(0, |t| (t.timestamp() + 1800) / 3600);
        let id = |what: &str, t| format!("limit/{}/{}/{what}/{}", now.provider.display_name(), now.account.as_deref().unwrap_or_default(), hour(t)) + "/" + &w.label;
        let alert = |id: String, kind, title: String, text: String| Alert { id, kind, title, text, context: String::new(), chat: None, url: None, at: Utc::now(), seen: false };
        let over = |f: f32| f >= warn_at;
        if over(w.used_fraction) && !over(was.used_fraction) {
            let resets = w.resets_at.map(|t| format!("Starts over in {}", how_long(t - Utc::now()))).unwrap_or_default();
            let title = format!("{who}: {}% of the {} limit used", (w.used_fraction * 100.).round(), w.label);
            out.push(alert(id("near", w.resets_at), NotifyKind::LimitNear, title, resets));
        } else if over(was.used_fraction) && !over(w.used_fraction) && hour(w.resets_at) != hour(was.resets_at) {
            out.push(alert(id("reset", was.resets_at), NotifyKind::LimitReset, format!("{who}: the {} limit started over", w.label), String::new()));
        }
    }
    out
}

/// "3 h 20 min", "2 days".
fn how_long(d: chrono::TimeDelta) -> String {
    let min = d.num_minutes().max(1);
    match (min / 60, min % 60) {
        (0, m) => format!("{m} min"),
        (h, _) if h >= 48 => format!("{} days", h / 24),
        (h, 0) => format!("{h} h"),
        (h, m) => format!("{h} h {m} min"),
    }
}

/// GitHub notifications that are new, or moved, since `seen`.
fn inbox_alerts(seen: &HashMap<String, String>, threads: &[Thread]) -> Vec<Alert> {
    threads
        .iter()
        .filter(|t| seen.get(&t.id) != Some(&t.updated_at))
        .map(|t| Alert {
            id: format!("inbox/{}/{}", t.id, t.updated_at),
            kind: NotifyKind::GithubInbox,
            title: t.says().to_string(),
            text: clip(&t.title, TEXT_MAX),
            context: t.repo.clone(),
            chat: None,
            url: Some(t.url.clone()),
            at: Utc::now(),
            seen: false,
        })
        .collect()
}

fn alerts_path() -> PathBuf {
    data_dir().join("alerts.json")
}

impl Hub {
    pub(crate) fn alert(&self, alert: Alert) {
        // Under the lock, as with session events: a snapshot either has it or is followed by it.
        let mut st = self.state.write();
        if mothr_core::keep_alert(&mut st.alerts.recent, alert.clone()) {
            self.broadcast(HubEvent::Alert { alert });
            save_json(&alerts_path(), &st.alerts.recent);
        }
    }

    pub(crate) fn load_alerts(&self) {
        let saved = std::fs::read_to_string(alerts_path()).ok().and_then(|t| serde_json::from_str::<Vec<serde_json::Value>>(&t).ok());
        // One of a kind another version had is left out.
        self.state.write().alerts.recent = saved.into_iter().flatten().filter_map(|v| serde_json::from_value(v).ok()).collect();
    }

    pub(crate) fn see_alerts(&self, ids: &[String]) {
        let mut st = self.state.write();
        let ids = mothr_core::see_alerts(&mut st.alerts.recent, ids);
        if !ids.is_empty() {
            self.broadcast(HubEvent::AlertsSeen { ids });
            save_json(&alerts_path(), &st.alerts.recent);
        }
    }

    /// A chat's pull request was read again.
    pub(crate) fn pr_moved(&self, chat: SessionId, before: Option<PrDetails>, now: &PrDetails) {
        let alerts = {
            let mut st = self.state.write();
            let me = match &st.github.status {
                GithubStatus::Ready { user } => user.clone(),
                _ => String::new(),
            };
            let known = st.alerts.comments.entry(chat).or_default();
            let alerts = before.map(|b| pr_alerts(chat, &b, now, known, &me)).unwrap_or_default();
            known.extend(comments(now).map(|(key, ..)| key));
            alerts
        };
        alerts.into_iter().for_each(|a| self.alert(a));
    }

    pub(crate) fn limits_moved(&self, before: &ProviderUsage, now: &ProviderUsage) {
        let warn_at = self.settings.read().warn_threshold;
        let name = now.provider.display_name();
        let account = mothr_core::account_label(&self.state.read().accounts.list, now.provider.agent(), now.account.as_deref());
        let who = account.map_or(name.to_string(), |a| format!("{name} · {a}"));
        limit_alerts(before, now, warn_at, &who).into_iter().for_each(|a| self.alert(a));
    }

    pub(crate) fn watch_inbox(&self) {
        let started = !std::mem::replace(&mut self.state.write().alerts.inbox_wanted, true);
        if started {
            self.github_wake.notify_one();
        }
    }

    /// Read the user's GitHub notifications, when it's time and somebody wants them.
    pub(crate) async fn inbox_tick(&self) {
        {
            let mut st = self.state.write();
            let a = &st.alerts;
            if !a.inbox_wanted || !st.github.status.is_ready() || a.inbox_due.is_some_and(|t| t > Instant::now()) {
                return;
            }
            st.alerts.inbox_due = Some(Instant::now() + INBOX_EVERY);
        }
        let threads = match tokio::task::spawn_blocking(mothr_github::inbox::unread).await {
            Ok(Ok(threads)) => threads,
            Ok(Err(e)) => return tracing::debug!("GitHub notifications: {e}"),
            Err(_) => return,
        };
        let alerts = {
            let now = threads.iter().map(|t| (t.id.clone(), t.updated_at.clone())).collect();
            // What was unread before Mothr looked is old news.
            let seen = self.state.write().alerts.inbox_seen.replace(now);
            seen.map(|seen| inbox_alerts(&seen, &threads)).unwrap_or_default()
        };
        alerts.into_iter().for_each(|a| self.alert(a));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mothr_core::{LimitWindow, ReviewThread, ThreadComment, WindowKind};

    fn pr() -> PrDetails {
        PrDetails {
            number: 7,
            title: "Faster cache".into(),
            url: "https://github.com/a/b/pull/7".into(),
            state: PrState::Open,
            head: "cache".into(),
            base: "dev".into(),
            checks: vec![],
            review: ReviewDecision::ReviewRequired,
            threads: vec![],
            mergeable: Default::default(),
            merge_methods: vec![],
        }
    }

    fn thread(id: &str, by: &[&str]) -> ReviewThread {
        let comments = by.iter().enumerate().map(|(i, a)| ThreadComment { author: a.to_string(), body: "Why?".into(), url: format!("https://github.com/c/{id}{i}") }).collect();
        ReviewThread { id: id.into(), path: Some("src/lib.rs".into()), line: Some(4), resolved: false, outdated: false, comments }
    }

    fn titles(alerts: &[Alert]) -> Vec<&str> {
        alerts.iter().map(|a| a.title.as_str()).collect()
    }

    #[test]
    fn a_pull_request_tells_reviews_comments_and_its_end() {
        let chat = SessionId::new_v4();
        let before = PrDetails { threads: vec![thread("t1", &["ana"])], ..pr() };
        let known: HashSet<String> = comments(&before).map(|c| c.0).collect();
        let tell = |now: &PrDetails| pr_alerts(chat, &before, now, &known, "me");
        assert!(tell(&before).is_empty());
        assert_eq!(titles(&tell(&PrDetails { review: ReviewDecision::Approved, ..before.clone() })), ["#7 was approved"]);
        assert_eq!(titles(&tell(&PrDetails { state: PrState::Merged, ..before.clone() })), ["#7 was merged"]);
        // An answer in a thread counts; the user's own doesn't.
        let answered = tell(&PrDetails { threads: vec![thread("t1", &["ana", "me", "bo"])], ..before.clone() });
        assert_eq!(titles(&answered), ["bo commented on #7"]);
        assert_eq!((answered[0].text.as_str(), answered[0].chat), ("src/lib.rs:4\nWhy?", Some(chat)));
        assert_eq!(titles(&tell(&PrDetails { threads: vec![thread("t2", &["ana", "bo"])], ..before.clone() })), ["2 new comments on #7"]);
    }

    fn usage(used: f32, resets_in_min: i64) -> ProviderUsage {
        let mut u = ProviderUsage::new(Provider::Anthropic, "test");
        u.windows.push(LimitWindow {
            kind: WindowKind::FiveHour,
            label: "5h".into(),
            used_fraction: used,
            resets_at: Some(DateTime::from_timestamp(1_900_000_800, 0).unwrap() + chrono::TimeDelta::minutes(resets_in_min)),
            used: None,
            limit: None,
            detail: None,
        });
        u
    }

    #[test]
    fn limits_tell_when_they_near_and_start_over() {
        let kinds = |a: &ProviderUsage, b: &ProviderUsage| limit_alerts(a, b, 0.8, "Claude").iter().map(|a| a.kind).collect::<Vec<_>>();
        assert_eq!(kinds(&usage(0.7, 0), &usage(0.82, 0)), [NotifyKind::LimitNear]);
        assert_eq!(kinds(&usage(0.82, 0), &usage(0.9, 0)), []);
        assert_eq!(kinds(&usage(0.9, 0), &usage(0.02, 300)), [NotifyKind::LimitReset]);
        // Two sources that disagree a little aren't a reset, nor is one that was hardly used.
        assert_eq!(kinds(&usage(0.81, 0), &usage(0.79, 1)), []);
        assert_eq!(kinds(&usage(0.3, 0), &usage(0.0, 300)), []);
        // The first reading says nothing about before.
        assert_eq!(kinds(&ProviderUsage::new(Provider::Anthropic, "test"), &usage(0.95, 0)), []);
        // Crossing the line twice in one window is the same news.
        let id = |used| limit_alerts(&usage(0.7, 0), &usage(used, 1), 0.8, "Claude")[0].id.clone();
        assert_eq!(id(0.81), id(0.84));
    }

    #[test]
    fn inbox_threads_tell_again_when_they_move() {
        let t = |id: &str, at: &str| Thread { id: id.into(), reason: "mention".into(), title: "Crash".into(), repo: "a/b".into(), url: "https://github.com/a/b/issues/1".into(), updated_at: at.into() };
        let seen = HashMap::from([("1".to_string(), "mon".to_string()), ("2".into(), "mon".into())]);
        let alerts = inbox_alerts(&seen, &[t("1", "mon"), t("2", "tue"), t("3", "tue")]);
        assert_eq!(alerts.iter().map(|a| a.id.as_str()).collect::<Vec<_>>(), ["inbox/2/tue", "inbox/3/tue"]);
    }

    #[test]
    fn a_run_is_about_the_chat_on_its_branch() {
        let repo = PathBuf::from("/r");
        let chat = |branch: &str| {
            let mut m = SessionMeta::new(AgentKind::Codex, SessionKind::Chat, repo.clone(), PermissionMode::Ask);
            m.worktree = Some(mothr_core::Worktree { path: "/w".into(), branch: branch.into(), base: "dev".into(), creating: false, removed: false });
            m
        };
        let (a, b) = (chat("mothr/a"), chat("mothr/b"));
        let of = |branch: &str, paths: &[PathBuf]| chat_on([&a, &b].into_iter(), paths, branch);
        assert_eq!(of("mothr/b", std::slice::from_ref(&repo)), Some(b.id));
        assert_eq!(of("dev", std::slice::from_ref(&repo)), None);
        assert_eq!(of("mothr/b", &["/other".into()]), None);
    }

    #[test]
    fn times_left() {
        let say = |min| how_long(chrono::TimeDelta::minutes(min));
        assert_eq!([say(0), say(45), say(120), say(200), say(60 * 72)], ["1 min", "45 min", "2 h", "3 h 20 min", "3 days"]);
    }
}
