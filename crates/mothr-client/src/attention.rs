//! What a person should hear about while the app isn't on screen: the chats that wait for an answer
//! or are done ([`mothr_core::SessionState::attention`]), and the hub's alerts.

use crate::model::Store;
use mothr_core::{Attention, News, SessionStatus};

impl Store {
    /// How many chats wait for the user.
    pub fn needs_you_count(&self) -> usize {
        self.sessions.values().filter(|s| !s.meta.archived && s.meta.status == SessionStatus::NeedsInput).count()
    }

    /// Everything to notify about in the chats, oldest first.
    pub fn attention(&self) -> Vec<Attention> {
        let mut out: Vec<Attention> =
            self.sessions.values().flat_map(|s| s.attention()).map(|a| Attention { open_path: self.open_path(a.chat), ..a }).collect();
        out.sort_by(|a, b| a.at.cmp(&b.at).then_with(|| a.key.cmp(&b.key)));
        out
    }

    /// Everything there is to notify about, chats first.
    pub fn news(&self) -> Vec<News> {
        self.attention().iter().map(News::from).chain(self.alerts.iter().filter(|a| !a.seen).map(News::from)).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::tests::{session, store};
    use mothr_core::{
        AgentKind, Alert, Entry, NotifyKind, PermissionOption, PermissionOptionKind, PermissionRequest, Question, QuestionOption, QuestionRequest, SessionCommand, ToolKind,
    };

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
        assert_eq!((perm.kind, perm.key.as_str()), (NotifyKind::Permission, format!("{cid}/p1").as_str()));
        assert_eq!(perm.open_path, [pid, cid]);
        assert_eq!((perm.title.as_str(), perm.text.as_str()), ("Claude Code needs permission", "Run cargo test\ncargo test --workspace"));
        let command = |id: &str| SessionCommand::RespondPermission { entry_id: "p1".into(), option_id: id.into() };
        assert_eq!(perm.replies.iter().map(|r| (r.label.as_str(), r.allow, r.command.clone())).collect::<Vec<_>>(), [("Allow", true, command("y")), ("Deny", false, command("n"))]);
        assert_eq!((q.kind, q.chat, q.text.as_str()), (NotifyKind::Question, aid, "Which database?"));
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
        items.sort_by_key(|a| a.kind == NotifyKind::Failed);
        let [finished, error] = items.as_slice() else { panic!("{items:?}") };
        assert_eq!((finished.kind, finished.title.as_str(), finished.text.as_str()), (NotifyKind::Finished, "Claude Code finished", "Fixed the test."));
        assert_eq!((error.kind, error.text.as_str()), (NotifyKind::Failed, "no such model"));
        // The outline a reconnect brings is the same news.
        let key = finished.key.clone();
        let outline = st.sessions[&id].outline();
        st.sessions.insert(id, outline.into());
        assert!(st.attention().iter().any(|a| a.key == key));
        std::sync::Arc::make_mut(st.sessions.get_mut(&id).unwrap()).meta.unread = false;
        assert_eq!(st.attention().len(), 1);
    }

    #[test]
    fn alerts_are_news_after_the_chats() {
        let mut asking = session("Pick a db", SessionStatus::NeedsInput);
        asking.entries.push(question("q1", "Which database?", &["Postgres"], None));
        let mut st = store(vec![asking]);
        let alert = Alert { id: "run/1".into(), kind: NotifyKind::RunFailed, title: "CI failed".into(), text: "main".into(), context: "acme/widgets".into(), chat: None, url: None, at: chrono::Utc::now(), seen: false };
        for _ in 0..2 {
            st.apply_event(mothr_core::HubEvent::Alert { alert: alert.clone() });
        }
        assert_eq!(st.news().iter().map(|n| n.kind).collect::<Vec<_>>(), [NotifyKind::Question, NotifyKind::RunFailed]);
    }
}
