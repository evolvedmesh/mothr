//! What a person should hear about while the app isn't on screen: an agent waiting for an answer,
//! or one that is done. The app shows a notification for each, and takes it back once it's gone
//! from the list (answered or read anywhere).

use crate::model::{Store, clip, latest};
use chrono::{DateTime, Utc};
use mothr_core::{AgentKind, Entry, EntryId, PermissionOptionKind, SessionCommand, SessionId, SessionMeta, SessionState, SessionStatus};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AttentionKind {
    Permission,
    Question,
    /// The agent finished its turn, and nobody has looked at the chat since.
    Finished,
    /// The agent stopped with an error, and nobody has looked at the chat since.
    Error,
}

impl AttentionKind {
    /// The agent can't go on without an answer.
    pub fn is_waiting(self) -> bool {
        matches!(self, Self::Permission | Self::Question)
    }
}

/// An answer that can be given without opening the chat.
#[derive(Debug, Clone, PartialEq)]
pub struct QuickReply {
    pub label: String,
    /// The approving choice (shown first).
    pub allow: bool,
    /// What to send the chat: `AppCommand::Session { id: attention.chat, command }`.
    pub command: SessionCommand,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Attention {
    /// Stays the same for as long as this is the thing to look at, so it's told about once.
    pub key: String,
    pub chat: SessionId,
    /// The request to answer.
    pub entry: Option<EntryId>,
    /// Chats to open, outermost first (an orchestrator, then its subagent).
    pub open_path: Vec<SessionId>,
    pub kind: AttentionKind,
    pub agent: AgentKind,
    pub chat_title: String,
    pub project: String,
    /// "Claude Code needs permission", "Codex has a question".
    pub title: String,
    /// What it's asking, or the last thing it said.
    pub text: String,
    /// One-time allow and deny, or the options of a single, single-choice question with at most
    /// three. Empty: open the chat.
    pub replies: Vec<QuickReply>,
    pub at: DateTime<Utc>,
}

/// What an [`Attention`] says, before where it is from.
struct Say {
    /// Tells it apart from the chat's others.
    key: String,
    entry: Option<EntryId>,
    kind: AttentionKind,
    title: String,
    text: String,
    replies: Vec<QuickReply>,
}

impl Store {
    /// How many chats wait for the user.
    pub fn needs_you_count(&self) -> usize {
        self.sessions.values().filter(|s| !s.meta.archived && s.meta.status == SessionStatus::NeedsInput).count()
    }

    /// Everything to notify about, oldest first.
    pub fn attention(&self) -> Vec<Attention> {
        let mut out: Vec<Attention> = Vec::new();
        for s in self.sessions.values().filter(|s| !s.meta.archived) {
            let m = &s.meta;
            let says = match m.status {
                SessionStatus::NeedsInput => s.entries.iter().filter_map(|e| request(m.agent, e)).collect(),
                // A subagent's end is its orchestrator's business.
                _ if m.unread && m.parent.is_none() => ended(s).into_iter().collect(),
                _ => vec![],
            };
            out.extend(says.into_iter().map(|say| self.place(m, say)));
        }
        out.sort_by(|a, b| a.at.cmp(&b.at).then_with(|| a.key.cmp(&b.key)));
        out
    }

    fn place(&self, m: &SessionMeta, say: Say) -> Attention {
        Attention {
            key: format!("{}/{}", m.id, say.key),
            chat: m.id,
            entry: say.entry,
            open_path: self.open_path(m.id),
            kind: say.kind,
            agent: m.agent,
            chat_title: m.title.clone(),
            project: m.project_name(),
            title: say.title,
            text: say.text,
            replies: say.replies,
            at: m.updated_at,
        }
    }
}

/// An unanswered permission request or question.
fn request(agent: AgentKind, e: &Entry) -> Option<Say> {
    let agent = agent.display_name();
    let (kind, title, text, replies) = match e {
        Entry::Permission(p) if p.resolved.is_none() => {
            let text = match p.detail.as_deref().map(str::trim).filter(|d| !d.is_empty()) {
                Some(d) => format!("{}\n{}", p.title, clip(d, 300)),
                None => p.title.clone(),
            };
            let pick = |kind: PermissionOptionKind, allow: bool| {
                let o = p.options.iter().find(|o| o.kind == kind)?;
                Some(QuickReply { label: o.label.clone(), allow, command: SessionCommand::RespondPermission { entry_id: p.id.clone(), option_id: o.id.clone() } })
            };
            let replies = [pick(PermissionOptionKind::AllowOnce, true), pick(PermissionOptionKind::RejectOnce, false)].into_iter().flatten().collect();
            (AttentionKind::Permission, format!("{agent} needs permission"), text, replies)
        }
        Entry::Question(q) if q.answers.is_none() => {
            let text = q.questions.iter().map(|x| x.question.trim()).filter(|t| !t.is_empty()).collect::<Vec<_>>().join("\n");
            let replies = match q.questions.as_slice() {
                [only] if !only.multi_select && (1..=3).contains(&only.options.len()) => {
                    let reply = |label: &String| SessionCommand::AnswerQuestion { entry_id: q.id.clone(), answers: vec![vec![label.clone()]] };
                    only.options.iter().map(|o| QuickReply { label: clip(&o.label, 24), allow: false, command: reply(&o.label) }).collect()
                }
                _ => vec![],
            };
            let title = if q.questions.len() > 1 { format!("{agent} has {} questions", q.questions.len()) } else { format!("{agent} has a question") };
            (AttentionKind::Question, title, if text.is_empty() { "Question".into() } else { clip(&text, 400) }, replies)
        }
        _ => return None,
    };
    Some(Say { key: e.id().to_string(), entry: Some(e.id().to_string()), kind, title, text, replies })
}

/// How a chat that isn't running any more ended.
fn ended(s: &SessionState) -> Option<Say> {
    let agent = s.meta.agent.display_name();
    let (last, line) = latest(s).unwrap_or_default();
    let (kind, title, text) = match &s.meta.status {
        SessionStatus::Error(e) => (AttentionKind::Error, format!("{agent} stopped with an error"), clip(e.trim(), 400)),
        SessionStatus::Idle | SessionStatus::Ended => (AttentionKind::Finished, format!("{agent} finished"), line),
        _ => return None,
    };
    let key = if kind == AttentionKind::Error { format!("error/{last}") } else { format!("finished/{last}") };
    Some(Say { key, entry: None, kind, title, text, replies: vec![] })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::tests::{session, store};
    use mothr_core::{PermissionOption, PermissionRequest, Question, QuestionOption, QuestionRequest, ToolKind};

    fn question(id: &str, text: &str, options: &[&str], answers: Option<Vec<Vec<String>>>) -> Entry {
        let options = options.iter().map(|l| QuestionOption { label: l.to_string(), description: None }).collect();
        Entry::Question(QuestionRequest { id: id.into(), questions: vec![Question { header: None, question: text.into(), options, multi_select: false }], answers })
    }

    #[test]
    fn open_requests_come_with_quick_replies() {
        let mut parent = session("Orchestrator", SessionStatus::Working);
        parent.meta.agent = AgentKind::Codex;
        let mut child = session("Sub", SessionStatus::NeedsInput);
        child.meta.parent = Some(parent.meta.id);
        let option = |id: &str, label: &str, kind| PermissionOption { id: id.into(), label: label.into(), kind };
        child.entries.push(Entry::Permission(PermissionRequest {
            id: "p1".into(),
            tool_call_id: None,
            title: "Run cargo test".into(),
            detail: Some("cargo test --workspace".into()),
            kind: ToolKind::Execute,
            options: vec![
                option("always", "Always allow", PermissionOptionKind::AllowAlways),
                option("y", "Allow", PermissionOptionKind::AllowOnce),
                option("n", "Deny", PermissionOptionKind::RejectOnce),
            ],
            resolved: None,
            diffs: vec![],
        }));
        let mut asking = session("Pick a db", SessionStatus::NeedsInput);
        asking.entries.push(question("q1", "Which database?", &["Postgres", "SQLite"], None));
        let mut answered = session("Answered", SessionStatus::NeedsInput);
        answered.entries.push(question("q2", "Done?", &["Yes"], Some(vec![vec!["Yes".into()]])));
        let (pid, cid, aid) = (parent.meta.id, child.meta.id, asking.meta.id);
        let st = store(vec![parent, child, asking, answered]);
        let mut items = st.attention();
        items.sort_by(|a, b| a.entry.cmp(&b.entry));
        let [perm, q] = items.as_slice() else { panic!("{items:?}") };
        assert_eq!((perm.kind, perm.key.as_str()), (AttentionKind::Permission, format!("{cid}/p1").as_str()));
        assert_eq!(perm.open_path, [pid, cid]);
        assert_eq!((perm.title.as_str(), perm.text.as_str()), ("Claude Code needs permission", "Run cargo test\ncargo test --workspace"));
        let command = |id: &str| SessionCommand::RespondPermission { entry_id: "p1".into(), option_id: id.into() };
        assert_eq!(perm.replies.iter().map(|r| (r.label.as_str(), r.allow, r.command.clone())).collect::<Vec<_>>(), [("Allow", true, command("y")), ("Deny", false, command("n"))]);
        assert_eq!((q.kind, q.chat, q.text.as_str()), (AttentionKind::Question, aid, "Which database?"));
        assert_eq!(q.replies[1].command, SessionCommand::AnswerQuestion { entry_id: "q1".into(), answers: vec![vec!["SQLite".into()]] });
    }

    #[test]
    fn a_finished_chat_is_told_about_until_it_is_read() {
        let mut done = session("Fix it", SessionStatus::Idle);
        done.entries.push(Entry::Assistant { id: "a1".into(), text: "**Fixed** the test.\nMore".into(), streaming: false });
        done.meta.unread = true;
        let mut child = session("Sub", SessionStatus::Ended);
        child.meta.unread = true;
        child.meta.parent = Some(done.meta.id);
        let mut broken = session("Broken", SessionStatus::Error("no such model".into()));
        broken.meta.unread = true;
        let mut busy = session("Busy", SessionStatus::Working);
        busy.meta.unread = true;
        let read = session("Read", SessionStatus::Idle);
        let id = done.meta.id;
        let mut st = store(vec![done, child, broken, busy, read]);
        let mut items = st.attention();
        items.sort_by_key(|a| a.kind == AttentionKind::Error);
        let [finished, error] = items.as_slice() else { panic!("{items:?}") };
        assert_eq!((finished.kind, finished.title.as_str(), finished.text.as_str()), (AttentionKind::Finished, "Claude Code finished", "Fixed the test."));
        assert_eq!((error.kind, error.text.as_str()), (AttentionKind::Error, "no such model"));
        // The outline a reconnect brings is the same news.
        let key = finished.key.clone();
        let outline = st.sessions[&id].outline();
        st.sessions.insert(id, outline.into());
        assert!(st.attention().iter().any(|a| a.key == key));
        std::sync::Arc::make_mut(st.sessions.get_mut(&id).unwrap()).meta.unread = false;
        assert_eq!(st.attention().len(), 1);
    }
}
