//! Joining without a pairing link.
//!
//! A computer that found this one (see [`crate::nearby`]) asks to join (`POST /api/join`). A
//! device on the tailnet signed in to the same Tailscale account is let in at once when the
//! settings trust the tailnet; anyone else waits until this computer's user allows it (the
//! desktop shows the request) and asks again with its ticket (`GET /api/join/{ticket}`). Letting
//! one in hands it the server's token: the same a pairing link carries.

use crate::tailnet;
use mothr_core::{Hello, JoinAnswer, JoinAsk, JoinRequest, PROTOCOL};
use parking_lot::Mutex;
use std::net::IpAddr;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

/// How long a request waits for an answer.
const WAIT_FOR: Duration = Duration::from_secs(10 * 60);
/// How long an answer waits to be picked up.
const KEEP_ANSWER: Duration = Duration::from_secs(2 * 60);
/// Requests waiting at once; more are turned away.
const MAX_WAITING: usize = 8;

struct Pending {
    ticket: String,
    request: JoinRequest,
    asker: String,
    answer: Option<bool>,
    at: Instant,
}

/// Who this hub is to others, and the joins waiting on its user.
pub struct Door {
    id: String,
    name: String,
    screen: AtomicBool,
    trust_tailnet: AtomicBool,
    pending: Mutex<Vec<Pending>>,
}

impl Door {
    pub fn new(id: String, name: String) -> Arc<Self> {
        Arc::new(Self { id, name, screen: AtomicBool::new(false), trust_tailnet: AtomicBool::new(true), pending: Mutex::new(vec![]) })
    }

    pub fn id(&self) -> &str {
        &self.id
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    /// Whether this computer shares its screen (told to whoever asks [`Self::hello`]).
    pub fn set_screen(&self, on: bool) {
        self.screen.store(on, Ordering::Relaxed);
    }

    pub fn set_trust_tailnet(&self, on: bool) {
        self.trust_tailnet.store(on, Ordering::Relaxed);
    }

    pub fn hello(&self) -> Hello {
        Hello { app: "mothr".into(), id: self.id.clone(), name: self.name.clone(), version: env!("CARGO_PKG_VERSION").into(), protocol: PROTOCOL, screen: self.screen.load(Ordering::Relaxed) }
    }

    /// A computer asks to join from `from`; `token` is what it gets if it may.
    pub async fn ask(&self, ask: JoinAsk, from: IpAddr, token: &str) -> JoinAnswer {
        let from = tailnet::canonical(from);
        let name = clean(&ask.name).unwrap_or_else(|| from.to_string());
        if ask.id == self.id {
            return JoinAnswer::Denied;
        }
        if self.trust_tailnet.load(Ordering::Relaxed) && tailnet::same_owner(from).await {
            tracing::info!("remote: {name} ({from}) joined: same tailnet owner");
            return self.approved(token);
        }
        self.wait(ask.id, name, from)
    }

    fn approved(&self, token: &str) -> JoinAnswer {
        JoinAnswer::Approved { token: token.to_string(), name: self.name.clone(), id: self.id.clone() }
    }

    /// File a request for this computer's user to answer.
    fn wait(&self, asker: String, name: String, from: IpAddr) -> JoinAnswer {
        let mut pending = self.pending.lock();
        expire(&mut pending);
        // Asking again replaces the earlier request.
        pending.retain(|p| p.asker != asker || asker.is_empty());
        if pending.len() >= MAX_WAITING {
            return JoinAnswer::Denied;
        }
        let ticket = crate::generate_token();
        let request = JoinRequest { id: uuid::Uuid::new_v4().to_string(), name, from: from.to_string(), at: chrono::Utc::now() };
        tracing::info!("remote: {} ({from}) asks to join", request.name);
        pending.push(Pending { ticket: ticket.clone(), request, asker, answer: None, at: Instant::now() });
        JoinAnswer::Waiting { ticket }
    }

    /// How the request with `ticket` went. An answer is given once.
    pub fn check(&self, ticket: &str, token: &str) -> JoinAnswer {
        let mut pending = self.pending.lock();
        expire(&mut pending);
        let Some(i) = pending.iter().position(|p| crate::auth::constant_time_eq(p.ticket.as_bytes(), ticket.as_bytes())) else { return JoinAnswer::Unknown };
        match pending[i].answer {
            None => JoinAnswer::Waiting { ticket: ticket.to_string() },
            Some(allowed) => {
                pending.remove(i);
                if allowed { self.approved(token) } else { JoinAnswer::Denied }
            }
        }
    }

    /// This computer's user answers request `id`. False if there is no such request.
    pub fn answer(&self, id: &str, allow: bool) -> bool {
        let mut pending = self.pending.lock();
        let Some(p) = pending.iter_mut().find(|p| p.request.id == id && p.answer.is_none()) else { return false };
        p.answer = Some(allow);
        p.at = Instant::now();
        tracing::info!("remote: {} {}", p.request.name, if allow { "may join" } else { "was turned away" });
        true
    }

    /// The requests waiting on this computer's user.
    pub fn waiting(&self) -> Vec<JoinRequest> {
        let mut pending = self.pending.lock();
        expire(&mut pending);
        pending.iter().filter(|p| p.answer.is_none()).map(|p| p.request.clone()).collect()
    }
}

fn expire(pending: &mut Vec<Pending>) {
    pending.retain(|p| p.at.elapsed() < if p.answer.is_some() { KEEP_ANSWER } else { WAIT_FOR });
}

/// A name another computer sent: one line, not too long.
fn clean(name: &str) -> Option<String> {
    let name: String = name.chars().filter(|c| !c.is_control()).take(64).collect();
    let name = name.trim();
    (!name.is_empty()).then(|| name.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lan() -> IpAddr {
        "192.168.1.20".parse().unwrap()
    }

    #[tokio::test]
    async fn a_computer_on_the_network_waits_for_an_answer() {
        let door = Door::new("me".into(), "desk".into());
        let JoinAnswer::Waiting { ticket } = door.ask(JoinAsk { id: "laptop".into(), name: "Laptop".into() }, lan(), "tok").await else { panic!("should wait") };
        assert_eq!(door.check(&ticket, "tok"), JoinAnswer::Waiting { ticket: ticket.clone() });
        let waiting = door.waiting();
        assert_eq!(waiting.len(), 1);
        assert_eq!(waiting[0].name, "Laptop");
        assert_eq!(waiting[0].from, "192.168.1.20");
        assert!(door.answer(&waiting[0].id, true));
        assert!(door.waiting().is_empty());
        assert_eq!(door.check(&ticket, "tok"), JoinAnswer::Approved { token: "tok".into(), name: "desk".into(), id: "me".into() });
        // Given once.
        assert_eq!(door.check(&ticket, "tok"), JoinAnswer::Unknown);
    }

    #[tokio::test]
    async fn denied_and_unknown_tickets() {
        let door = Door::new("me".into(), "desk".into());
        let JoinAnswer::Waiting { ticket } = door.ask(JoinAsk { id: "x".into(), name: "X".into() }, lan(), "tok").await else { panic!() };
        let id = door.waiting()[0].id.clone();
        assert!(door.answer(&id, false));
        assert!(!door.answer(&id, true), "answered already");
        assert_eq!(door.check(&ticket, "tok"), JoinAnswer::Denied);
        assert_eq!(door.check("made-up", "tok"), JoinAnswer::Unknown);
    }

    #[tokio::test]
    async fn asking_again_replaces_and_the_queue_is_bounded() {
        let door = Door::new("me".into(), "desk".into());
        door.ask(JoinAsk { id: "a".into(), name: "A".into() }, lan(), "tok").await;
        door.ask(JoinAsk { id: "a".into(), name: "A again".into() }, lan(), "tok").await;
        assert_eq!(door.waiting().iter().map(|r| r.name.as_str()).collect::<Vec<_>>(), ["A again"]);
        for i in 0..20 {
            door.ask(JoinAsk { id: format!("b{i}"), name: "\u{7}B\nB".into() }, lan(), "tok").await;
        }
        assert_eq!(door.waiting().len(), MAX_WAITING);
        assert!(door.waiting().iter().all(|r| !r.name.contains('\n')));
        // A computer never joins itself.
        assert_eq!(door.ask(JoinAsk { id: "me".into(), name: "Me".into() }, lan(), "tok").await, JoinAnswer::Denied);
    }
}
