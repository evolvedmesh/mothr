//! When the hub has nothing left to do and should go.

use std::time::{Duration, Instant};

/// How long a hub with nothing to do waits before it exits.
pub const IDLE_TIMEOUT: Duration = Duration::from_secs(5 * 60);

/// What keeps a hub alive.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Activity {
    /// Chats working or waiting for an answer.
    pub busy_chats: usize,
    /// Desktop apps connected.
    pub clients: usize,
    /// The phone / web server is on: pairing has to keep working with the desktop closed.
    pub remote_running: bool,
    /// Files have a public link, which works only while the hub runs.
    pub sharing: bool,
}

impl Activity {
    pub fn is_idle(&self) -> bool {
        self.busy_chats == 0 && self.clients == 0 && !self.remote_running && !self.sharing
    }
}

/// Watches [`Activity`] and says when the hub has been idle for long enough.
#[derive(Debug, Default)]
pub struct IdleClock {
    idle_since: Option<Instant>,
}

impl IdleClock {
    /// Note what is going on at `now`; true once it has been nothing for `timeout`.
    pub fn should_exit(&mut self, now: Instant, activity: Activity, timeout: Duration) -> bool {
        if !activity.is_idle() {
            self.idle_since = None;
            return false;
        }
        now.duration_since(*self.idle_since.get_or_insert(now)) >= timeout
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const IDLE: Activity = Activity { busy_chats: 0, clients: 0, remote_running: false, sharing: false };

    #[test]
    fn it_exits_after_the_timeout_of_doing_nothing() {
        let t0 = Instant::now();
        let mut clock = IdleClock::default();
        assert!(!clock.should_exit(t0, IDLE, Duration::from_secs(60)));
        assert!(!clock.should_exit(t0 + Duration::from_secs(59), IDLE, Duration::from_secs(60)));
        assert!(clock.should_exit(t0 + Duration::from_secs(60), IDLE, Duration::from_secs(60)));
    }

    #[test]
    fn anything_going_on_starts_the_wait_over() {
        let t0 = Instant::now();
        let mut clock = IdleClock::default();
        let limit = Duration::from_secs(60);
        assert!(!clock.should_exit(t0, IDLE, limit));
        // A chat works for a while, then finishes: the wait starts from there.
        assert!(!clock.should_exit(t0 + Duration::from_secs(50), Activity { busy_chats: 1, ..IDLE }, limit));
        assert!(!clock.should_exit(t0 + Duration::from_secs(100), IDLE, limit));
        assert!(!clock.should_exit(t0 + Duration::from_secs(159), IDLE, limit));
        assert!(clock.should_exit(t0 + Duration::from_secs(160), IDLE, limit));
    }

    #[test]
    fn a_connected_desktop_the_phone_server_or_a_shared_file_keeps_it_alive() {
        let t0 = Instant::now();
        let limit = Duration::from_secs(1);
        let mut clock = IdleClock::default();
        for busy in [Activity { clients: 1, ..IDLE }, Activity { remote_running: true, ..IDLE }, Activity { sharing: true, ..IDLE }] {
            assert!(!clock.should_exit(t0, busy, limit));
            assert!(!clock.should_exit(t0 + Duration::from_secs(3600), busy, limit));
        }
    }
}
