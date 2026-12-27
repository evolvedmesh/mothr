//! Telling the app what changed, so a screen redraws only what it shows.
//!
//! A reader that falls behind doesn't make this grow: what waits for it is swapped for one
//! [`Change::Snapshot`], which means "look at everything again".

use async_channel::{Receiver, Sender, TrySendError, WeakReceiver};
use mothr_core::{EntryId, HubEvent, SessionEvent, SessionId};
use parking_lot::Mutex;

/// Changes waiting for a reader before they are folded into one.
const WAITING: usize = 256;

/// Something in the [`crate::Store`] changed. It already has the new state.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Change {
    /// The link went up or down.
    Connection,
    /// Anything may be different, the connection too: the hub sent everything anew, or the
    /// reader fell behind.
    Snapshot,
    Session(SessionId, SessionChange),
    /// Everything that isn't about one chat: limits, projects, drafts, agents, toasts, …
    Other,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SessionChange {
    /// An entry was added or changed; again and again while a reply streams in. It can be one
    /// above the pages held. A request (and its answer) changes the chat's status with it.
    Entry(EntryId),
    /// Its entries are other ones: the chat is new, a page of its transcript arrived, or it was
    /// cut for an edit.
    Transcript,
    /// What is known of the chat beside its transcript: title, status, mode, queue, subagents.
    Meta,
    Terminal,
    /// Its pull request or checkout.
    PullRequest,
    /// The hub drafted a commit message or pull request text.
    PrDraft,
    Removed,
}

impl Change {
    /// What `event` changes.
    pub(crate) fn of(event: &HubEvent) -> Self {
        use SessionChange as C;
        let (id, what) = match event {
            HubEvent::SessionCreated { state } => (state.meta.id, C::Transcript),
            HubEvent::Session { id, event } => (
                *id,
                match event {
                    SessionEvent::Upsert { entry } => C::Entry(entry.id().to_string()),
                    SessionEvent::AppendText { entry_id, .. } | SessionEvent::StreamEnd { entry_id } | SessionEvent::UserRef { entry_id, .. } | SessionEvent::Resolved { entry_id, .. } => C::Entry(entry_id.clone()),
                    SessionEvent::Truncate { .. } => C::Transcript,
                    _ => C::Meta,
                },
            ),
            HubEvent::SessionMeta { meta } => (meta.id, C::Meta),
            HubEvent::SessionRemoved { id } => (*id, C::Removed),
            HubEvent::PrStatus { status } => (status.chat, C::PullRequest),
            HubEvent::PrDraft { id, .. } => (*id, C::PrDraft),
            HubEvent::Terminal { screen } => (screen.id, C::Terminal),
            HubEvent::TerminalClosed { id } => (*id, C::Terminal),
            _ => return Self::Other,
        };
        Self::Session(id, what)
    }
}

struct Reader {
    tx: Sender<Change>,
    /// Weak, so the channel closes when the reader lets go of it.
    rx: WeakReceiver<Change>,
    last: Option<Change>,
}

impl Reader {
    /// False once nobody listens.
    fn tell(&mut self, change: &Change) -> bool {
        // The same again while it still waits to be read says nothing new.
        if self.last.as_ref() == Some(change) && !self.tx.is_empty() {
            return !self.tx.is_closed();
        }
        let sent = match self.tx.try_send(change.clone()) {
            Ok(()) => change.clone(),
            Err(TrySendError::Closed(_)) => return false,
            Err(TrySendError::Full(_)) => {
                let Some(rx) = self.rx.upgrade() else { return false };
                while rx.try_recv().is_ok() {}
                let _ = self.tx.try_send(Change::Snapshot);
                Change::Snapshot
            }
        };
        self.last = Some(sent);
        true
    }
}

#[derive(Default)]
pub(crate) struct Readers(Mutex<Vec<Reader>>);

impl Readers {
    pub fn add(&self) -> Receiver<Change> {
        let (tx, rx) = async_channel::bounded(WAITING);
        self.0.lock().push(Reader { tx, rx: rx.downgrade(), last: None });
        rx
    }

    /// Call after the change is in the store: a reader looks there as soon as it hears.
    pub fn tell(&self, change: Change) {
        self.0.lock().retain_mut(|r| r.tell(&change));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(id: SessionId, n: usize) -> Change {
        Change::Session(id, SessionChange::Entry(format!("e{n}")))
    }

    #[test]
    fn a_streaming_reply_waits_as_one_change() {
        let readers = Readers::default();
        let rx = readers.add();
        let id = SessionId::new_v4();
        for _ in 0..1000 {
            readers.tell(entry(id, 0));
        }
        readers.tell(Change::Connection);
        readers.tell(entry(id, 0));
        assert_eq!(rx.len(), 3);
        assert_eq!(rx.try_recv(), Ok(entry(id, 0)));
        // Read, so the next one is news again.
        while rx.try_recv().is_ok() {}
        readers.tell(entry(id, 0));
        assert_eq!(rx.try_recv(), Ok(entry(id, 0)));
    }

    #[test]
    fn a_slow_reader_is_told_to_look_at_everything() {
        let readers = Readers::default();
        let (slow, quick) = (readers.add(), readers.add());
        let id = SessionId::new_v4();
        for n in 0..WAITING * 3 {
            readers.tell(entry(id, n));
            assert_eq!(quick.try_recv(), Ok(entry(id, n)));
        }
        assert!(slow.len() <= WAITING);
        assert_eq!(slow.try_recv(), Ok(Change::Snapshot));
    }

    #[test]
    fn a_reader_that_left_is_forgotten() {
        let readers = Readers::default();
        drop(readers.add());
        readers.tell(Change::Other);
        assert!(readers.0.lock().is_empty());
    }
}
