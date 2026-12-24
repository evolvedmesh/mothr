//! When to ask Claude's usage API again. It allows few requests per account, shared with
//! everything else that asks, so Mothr spaces its own out and stays away while it is refused.

use chrono::{DateTime, TimeDelta, Utc};
use serde::{Deserialize, Serialize};
use std::time::Duration;

const FIRST_WAIT: TimeDelta = TimeDelta::minutes(5);
const MIN_WAIT: TimeDelta = TimeDelta::minutes(1);
const MAX_WAIT: TimeDelta = TimeDelta::hours(1);

/// What the hub keeps between runs, so restarting it doesn't ask again right away.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Pace {
    /// The last request.
    asked_at: Option<DateTime<Utc>>,
    /// Set while the API is refusing requests.
    retry_at: Option<DateTime<Utc>>,
    /// Refusals in a row.
    refusals: u32,
}

impl Pace {
    /// Whether to send a request now, given the last one must be `min_age` old. Counts it as sent.
    pub(crate) fn ask(&mut self, now: DateTime<Utc>, min_age: Duration) -> bool {
        // Times the clock can't explain (it was set back) don't hold anything up.
        let refused = self.retry_at.is_some_and(|t| now < t && t - now <= MAX_WAIT);
        let recent = self.asked_at.is_some_and(|t| t <= now && (now - t).to_std().is_ok_and(|age| age < min_age));
        if refused || recent {
            return false;
        }
        self.asked_at = Some(now);
        true
    }

    /// The API refused (429), perhaps saying how many seconds to wait.
    pub(crate) fn refused(&mut self, now: DateTime<Utc>, retry_after: Option<i64>) {
        let wait = match retry_after {
            Some(secs) => TimeDelta::seconds(secs.clamp(0, MAX_WAIT.num_seconds())),
            None => FIRST_WAIT * (1 << self.refusals.min(4)),
        };
        self.refusals = self.refusals.saturating_add(1);
        self.retry_at = Some(now + wait.clamp(MIN_WAIT, MAX_WAIT));
    }

    pub(crate) fn accepted(&mut self) {
        self.retry_at = None;
        self.refusals = 0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const POLL: Duration = Duration::from_secs(300);

    #[test]
    fn requests_are_spaced_out() {
        let (mut p, now) = (Pace::default(), Utc::now());
        assert!(p.ask(now, POLL));
        assert!(!p.ask(now + TimeDelta::seconds(299), POLL));
        assert!(p.ask(now + TimeDelta::seconds(20), Duration::from_secs(10)), "asked for by hand");
        assert!(p.ask(now + TimeDelta::seconds(320), POLL));
        assert!(p.ask(now - TimeDelta::days(1), POLL), "the clock was set back");
    }

    #[test]
    fn refusals_hold_every_request_back_for_longer_each_time() {
        let (mut p, now) = (Pace::default(), Utc::now());
        let at = |mins| now + TimeDelta::minutes(mins);
        p.refused(now, None);
        assert!(!p.ask(at(4), Duration::ZERO));
        assert!(p.ask(at(5), Duration::ZERO));
        p.refused(at(5), None);
        assert!(!p.ask(at(14), Duration::ZERO));
        assert!(p.ask(at(15), Duration::ZERO));
        for _ in 0..40 {
            p.refused(now, None);
        }
        assert!(!p.ask(at(59), Duration::ZERO));
        assert!(p.ask(at(60), Duration::ZERO), "never longer than an hour");
        p.accepted();
        assert_eq!(p.refusals, 0);
        assert!(p.ask(now, Duration::ZERO));
    }

    #[test]
    fn the_api_says_how_long_to_wait() {
        let now = Utc::now();
        for (secs, wait) in [(600, 600), (0, 60), (-5, 60), (i64::MAX, 3600)] {
            let mut p = Pace::default();
            p.refused(now, Some(secs));
            assert_eq!(p.retry_at, Some(now + TimeDelta::seconds(wait)), "{secs}");
        }
    }
}
