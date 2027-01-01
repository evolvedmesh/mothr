//! Whether the user is at a desktop app of this hub. It shows them everything, so phones and
//! browsers keep quiet until they are gone.

use super::*;
use mothr_core::Desk;
use std::time::Instant;

#[derive(Default)]
pub(crate) struct Desks {
    /// Each desktop app's word, and when it runs out: one that crashed, or whose computer went to
    /// sleep, doesn't say goodbye.
    apps: HashMap<String, Seen>,
    pub(crate) now: Desk,
}

struct Seen {
    until: Instant,
    last: DateTime<Utc>,
}

impl Desks {
    fn say(&mut self, app: String, for_secs: u32, idle_secs: u32) {
        let ago = chrono::TimeDelta::seconds(idle_secs.min(24 * 60 * 60) as i64);
        self.apps.insert(app, Seen { until: Instant::now() + Duration::from_secs(for_secs.min(10 * 60) as u64), last: Utc::now() - ago });
    }

    /// What is different now, if anything.
    fn look(&mut self, now: Instant) -> Option<Desk> {
        let here = self.apps.values().any(|s| s.until > now);
        let last = self.apps.values().map(|s| s.last).max();
        self.apps.retain(|_, s| s.until > now);
        if here == self.now.here {
            return None;
        }
        self.now = Desk { here, since: if here { Some(Utc::now()) } else { last } };
        Some(self.now)
    }

    /// When somebody's word runs out next.
    fn next(&self) -> Option<Instant> {
        self.apps.values().map(|s| s.until).min()
    }
}

impl Hub {
    pub(crate) fn desk_says(&self, app: String, for_secs: u32, idle_secs: u32) {
        self.state.write().desks.say(app, for_secs, idle_secs);
        self.desk_moved();
        self.desk_wake.notify_one();
    }

    fn desk_moved(&self) {
        let mut st = self.state.write();
        if let Some(desk) = st.desks.look(Instant::now()) {
            self.broadcast(HubEvent::Desk { desk });
        }
    }

    pub(crate) async fn desk_loop(self: Arc<Self>) {
        loop {
            let next = self.state.read().desks.next();
            let over = async {
                match next {
                    Some(t) => tokio::time::sleep_until(t.into()).await,
                    None => std::future::pending().await,
                }
            };
            tokio::select! {
                _ = over => self.desk_moved(),
                _ = self.desk_wake.notified() => {}
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_user_is_there_while_any_app_says_so() {
        let mut d = Desks::default();
        let soon = |s| Instant::now() + Duration::from_secs(s);
        assert_eq!(d.look(soon(0)), None);
        d.say("a".into(), 60, 0);
        assert!(d.look(soon(0)).unwrap().here);
        d.say("b".into(), 90, 0);
        // They left `a`, which wasn't touched for a while, but not `b`.
        d.say("a".into(), 0, 120);
        assert_eq!(d.look(soon(1)), None);
        d.say("b".into(), 0, 100);
        let left = d.look(soon(1)).unwrap();
        assert!(!left.here);
        let ago = (Utc::now() - left.since.unwrap()).num_seconds();
        assert!((99..=102).contains(&ago), "{ago}");
        // One that says nothing anymore is gone when its time is up.
        d.say("a".into(), 60, 0);
        assert!(d.look(soon(1)).unwrap().here);
        assert!(!d.look(soon(61)).unwrap().here);
        assert_eq!(d.next(), None);
    }
}
