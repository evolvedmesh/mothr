//! What in a chat a person should hear about while they aren't looking: an agent waiting for an
//! answer, or one that is done. Whoever shows it takes it back once it's gone from the list
//! (answered or read anywhere).

use crate::{AgentKind, Entry, EntryId, NotifyKind, PermissionOptionKind, SessionCommand, SessionId, SessionState, SessionStatus};
use chrono::{DateTime, Utc};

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
    /// Chats to open, outermost first (an orchestrator, then its subagent). From a chat alone it
    /// is just that one.
    pub open_path: Vec<SessionId>,
    pub kind: NotifyKind,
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
    kind: NotifyKind,
    title: String,
    text: String,
    replies: Vec<QuickReply>,
}

impl SessionState {
    /// What this chat wants from the user now.
    pub fn attention(&self) -> Vec<Attention> {
        let m = &self.meta;
        if m.archived {
            return vec![];
        }
        let says: Vec<Say> = match m.status {
            SessionStatus::NeedsInput => self.entries.iter().filter_map(|e| request(m.agent, e)).collect(),
            // A subagent's end is its orchestrator's business.
            _ if m.unread && m.parent.is_none() => ended(self).into_iter().collect(),
            _ => vec![],
        };
        says.into_iter()
            .map(|say| Attention {
                key: format!("{}/{}", m.id, say.key),
                chat: m.id,
                entry: say.entry,
                open_path: vec![m.id],
                kind: say.kind,
                agent: m.agent,
                chat_title: m.title.clone(),
                project: m.project_name(),
                title: say.title,
                text: say.text,
                replies: say.replies,
                at: m.updated_at,
            })
            .collect()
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
            (NotifyKind::Permission, format!("{agent} needs permission"), text, replies)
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
            (NotifyKind::Question, title, if text.is_empty() { "Question".into() } else { clip(&text, 400) }, replies)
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
        SessionStatus::Error(e) => (NotifyKind::Failed, format!("{agent} stopped with an error"), clip(e.trim(), 400)),
        SessionStatus::Idle | SessionStatus::Ended => (NotifyKind::Finished, format!("{agent} finished"), line),
        _ => return None,
    };
    let key = if kind == NotifyKind::Failed { format!("error/{last}") } else { format!("finished/{last}") };
    Some(Say { key, entry: None, kind, title, text, replies: vec![] })
}

/// The latest line worth showing under a chat's title, or what the agent waits for.
pub fn headline(s: &SessionState) -> String {
    latest(s).map(|(_, line)| line).unwrap_or_default()
}

/// [`headline`] and the entry it is from, which is the same in an outline and in the chat.
fn latest(s: &SessionState) -> Option<(&str, String)> {
    s.entries.iter().rev().find_map(|e| {
        let text = match e {
            Entry::Permission(p) if p.resolved.is_none() => return Some((e.id(), format!("Waiting: {}", p.title))),
            Entry::Question(q) if q.answers.is_none() => {
                return Some((e.id(), q.questions.first().map(|x| x.question.clone()).unwrap_or_else(|| "Question".into())));
            }
            Entry::Assistant { text, .. } | Entry::User { text, .. } => text,
            Entry::Tool(t) => &t.title,
            _ => return None,
        };
        let line = text.lines().map(str::trim).find(|l| !l.is_empty())?;
        Some((e.id(), clip(&line.replace(['#', '*', '`'], ""), 120)))
    })
}

pub fn clip(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        s.to_string()
    } else {
        let mut out: String = s.chars().take(max).collect();
        out.push('…');
        out
    }
}
