//! Which transcripts a client holds, when the hub sends chats as outlines.
//!
//! A hub serving `?transcripts=on_demand` puts [`SessionState::outline`]s in its snapshot. The
//! client shows one chat at a time: it asks for the newest page of that chat's transcript, and
//! for the pages above while the user scrolls up. This keeps what has been asked for, applies the
//! pages and the events that follow ([`SessionState::apply_partial`] while something above is
//! still missing), and survives a reconnect. The phone's `Store` (one chat on screen) and the
//! desktop's (several, side by side) use the same bookkeeping, so they behave the same.

use mothr_core::{Entry, SessionEvent, SessionId, SessionState, Unloaded};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

/// A transcript page to ask the hub for: the newest, or the one ending before an entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PageRequest {
    pub session_id: SessionId,
    pub before: Option<String>,
}

#[derive(Debug, Clone, Default)]
pub struct Pages {
    /// The hub sends chats as outlines, and a transcript when asked.
    on_demand: bool,
    /// This connection takes transcript requests (its snapshot has arrived and said so).
    serving: bool,
    /// The chats on screen, whose transcripts are wanted.
    open: Vec<SessionId>,
    /// Chats whose transcript this connection has asked for.
    asked: HashSet<SessionId>,
    /// Chats whose newest transcript page has arrived, with what's above the entries held
    /// (`None`: nothing, the transcript is whole).
    shown: HashMap<SessionId, Option<Unloaded>>,
    /// Chats waiting for an older page.
    paging: HashSet<SessionId>,
    /// The open chats as they were before a reconnect, shown until their transcripts are back,
    /// and whether each was whole. Only for the screen: the sessions have what the hub says now.
    previous: HashMap<SessionId, (Arc<SessionState>, bool)>,
}

impl Pages {
    /// Whether the hub sends outlines (older ones send every transcript).
    pub fn on_demand(&self) -> bool {
        self.on_demand
    }

    /// `id` is the one chat on screen: its transcript is the one to fetch.
    pub fn open(&mut self, id: SessionId) {
        self.set_open(vec![id]);
    }

    /// These are the chats on screen.
    pub fn set_open(&mut self, ids: Vec<SessionId>) {
        self.open = ids;
    }

    /// The chats on screen. A caller handling a snapshot takes their states out of its sessions
    /// (before replacing them) and hands them to [`Self::snapshot`].
    pub fn open_ids(&self) -> &[SessionId] {
        &self.open
    }

    /// A snapshot arrived. `taken` are the open chats' states from before it. They stay readable
    /// while their transcripts are fetched again.
    pub fn snapshot(&mut self, on_demand: bool, taken: Vec<SessionState>) {
        let mut previous = HashMap::new();
        for s in taken {
            let id = s.meta.id;
            if !self.open.contains(&id) {
                continue;
            }
            let was = match self.shown.get(&id).map(Option::is_none) {
                _ if !self.on_demand => Some((Arc::new(s), true)),
                Some(whole) => Some((Arc::new(s), whole)),
                None => self.previous.remove(&id),
            };
            previous.extend(was.map(|w| (id, w)));
        }
        self.on_demand = on_demand;
        self.serving = on_demand;
        self.asked.clear();
        self.shown.clear();
        self.paging.clear();
        self.previous = if on_demand { previous } else { HashMap::new() };
    }

    /// A page of `s`'s transcript arrived: the newest carries the chat itself (`state`); one
    /// without it goes before the entries held. Returns whether it was used.
    pub fn transcript(&mut self, s: &mut SessionState, state: Option<Box<SessionState>>, mut entries: Vec<Entry>, mut unloaded: Option<Unloaded>) -> bool {
        let id = s.meta.id;
        // Only an older page that was waited for continues what's held.
        let waited = self.paging.remove(&id);
        match state {
            Some(state) => {
                *s = SessionState { entries, ..*state };
                // After a reconnect, the older pages already read stay.
                if let Some((before, whole)) = self.previous.remove(&id)
                    && s.keep_earlier(Arc::unwrap_or_clone(before))
                    && whole
                {
                    unloaded = None;
                }
            }
            None if waited => {
                // An entry that changed while it was up there may have been added at the end;
                // the page has it where it belongs.
                let ids: HashSet<&str> = entries.iter().map(Entry::id).collect();
                s.entries.retain(|e| !ids.contains(e.id()));
                drop(ids);
                entries.append(&mut s.entries);
                s.entries = entries;
            }
            None => return false,
        }
        self.shown.insert(id, unloaded);
        true
    }

    /// Apply a session event to `s`, as far as what's loaded allows.
    pub fn apply(&mut self, s: &mut SessionState, event: &SessionEvent) {
        let id = s.meta.id;
        let rewritten = match self.shown.get(&id) {
            Some(Some(unloaded)) => !s.apply_partial(event, unloaded),
            _ => {
                s.apply(event);
                false
            }
        };
        if rewritten {
            self.forget(id);
        }
    }

    /// An outline replaced whatever was known of this chat (or it is gone).
    pub fn forget(&mut self, id: SessionId) {
        self.asked.remove(&id);
        self.shown.remove(&id);
        self.paging.remove(&id);
    }

    /// The newest pages to ask the hub for now: those of the open chats not asked for yet, once
    /// connected. `known`: the chat is among the sessions.
    pub fn next_requests(&mut self, known: impl Fn(SessionId) -> bool) -> Vec<PageRequest> {
        if !self.serving {
            return vec![];
        }
        let wanted: Vec<SessionId> = self.open.iter().copied().filter(|id| known(*id)).collect();
        wanted.into_iter().filter(|id| self.asked.insert(*id)).map(|id| PageRequest { session_id: id, before: None }).collect()
    }

    /// The page above what's held of a chat, if there is one and it isn't on its way.
    /// `first`: the id of the first entry held.
    pub fn earlier_request(&mut self, id: SessionId, first: Option<String>) -> Option<PageRequest> {
        if !self.serving || !matches!(self.shown.get(&id), Some(Some(_))) {
            return None;
        }
        let before = first?;
        self.paging.insert(id).then_some(PageRequest { session_id: id, before: Some(before) })
    }

    /// The connection is gone: nothing can be asked until the next snapshot.
    pub fn disconnected(&mut self) {
        self.serving = false;
    }

    /// Whether the entries held of `id` are the chat's transcript (not just an outline).
    pub fn has_transcript(&self, id: SessionId) -> bool {
        !self.on_demand || self.shown.contains_key(&id)
    }

    /// The open chat as it was before a reconnect, while its transcript is on its way.
    pub fn previous(&self, id: SessionId) -> Option<&SessionState> {
        self.previous.get(&id).map(|(p, _)| &**p)
    }

    /// Whether older entries than the ones held exist on the hub.
    pub fn has_earlier(&self, id: SessionId) -> bool {
        matches!(self.shown.get(&id), Some(Some(_)))
    }

    /// Whether the open chat's newest page is still on its way.
    pub fn loading(&self, id: SessionId) -> bool {
        self.on_demand && !self.shown.contains_key(&id)
    }

    /// Whether an older page of `id` is on its way.
    pub fn paging(&self, id: SessionId) -> bool {
        self.paging.contains(&id)
    }

    #[cfg(test)]
    pub(crate) fn drop_previous(&mut self) {
        self.previous.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mothr_core::{AgentKind, PermissionMode, SessionKind, SessionMeta};

    fn chat(n: usize) -> SessionState {
        let mut s = SessionState::new(SessionMeta::new(AgentKind::ClaudeCode, SessionKind::Chat, "/work".into(), PermissionMode::Ask));
        s.entries = (0..n).map(|i| Entry::Assistant { id: format!("a{i}"), text: format!("line {i}"), streaming: false }).collect();
        s
    }

    #[test]
    fn every_chat_on_screen_is_asked_for_once() {
        let (a, b) = (chat(0), chat(0));
        let (ia, ib) = (a.meta.id, b.meta.id);
        let mut pages = Pages::default();
        pages.snapshot(true, vec![]);
        pages.set_open(vec![ia, ib]);
        let known = |_: SessionId| true;
        let asked: Vec<SessionId> = pages.next_requests(known).into_iter().map(|r| r.session_id).collect();
        assert_eq!(asked, vec![ia, ib]);
        assert!(pages.next_requests(known).is_empty(), "not again");
        // A chat that isn't known yet waits.
        let c = chat(0);
        pages.set_open(vec![ia, c.meta.id]);
        assert!(pages.next_requests(|id| id == ia).is_empty());
        assert_eq!(pages.next_requests(known).len(), 1);
        // Nothing is asked while the connection is down.
        pages.disconnected();
        pages.forget(ia);
        pages.set_open(vec![ia]);
        assert!(pages.next_requests(known).is_empty());
    }

    #[test]
    fn a_reconnect_keeps_the_chats_readable_until_their_pages_are_back() {
        let full = chat(6);
        let id = full.meta.id;
        let mut pages = Pages::default();
        pages.snapshot(true, vec![]);
        pages.set_open(vec![id]);
        // The newest three entries arrive; three more are above.
        let mut held = full.outline();
        let newest = full.entries[3..].to_vec();
        let unloaded = full.unloaded_before(3);
        assert!(pages.transcript(&mut held, Some(Box::new(full.outline())), newest, unloaded));
        assert!(pages.has_transcript(id) && pages.has_earlier(id));
        // The link drops and comes back with an outline: what was read is shown meanwhile.
        pages.disconnected();
        pages.snapshot(true, vec![held]);
        assert!(!pages.has_transcript(id));
        assert_eq!(pages.previous(id).map(|p| p.entries.len()), Some(3));
        assert!(pages.loading(id));
    }

    #[test]
    fn a_hub_that_sends_everything_needs_no_pages() {
        let mut pages = Pages::default();
        pages.snapshot(false, vec![]);
        let c = chat(2);
        pages.set_open(vec![c.meta.id]);
        assert!(pages.has_transcript(c.meta.id));
        assert!(pages.next_requests(|_| true).is_empty());
    }
}
