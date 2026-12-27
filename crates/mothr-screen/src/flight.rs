//! How many frames may be on their way to the viewer, and whether the link is keeping up.
//!
//! The viewer acknowledges every frame. A long way there and back is not a slow link: frames
//! that are merely travelling must not count against it. What counts is how much longer the
//! acknowledgements take than the link's own round trip (the shortest seen lately): that is time
//! spent waiting in a queue, and a queue that stays is a link given more than it can carry.

use std::collections::VecDeque;
use std::sync::Mutex;
use std::time::Duration;

/// How much waiting in queues a stream may build up before pictures are dropped instead.
const QUEUE: Duration = Duration::from_millis(40);
/// Waiting longer than this, all through a [`Flight::congested`] window, is congestion.
const STANDING: Duration = Duration::from_millis(25);
/// Always this many frames, however short the round trip.
const MIN_FRAMES: usize = 3;
/// The round trip is the shortest of the last one to two of these (a route can change).
const REMEMBER: Duration = Duration::from_secs(10);

/// Times are since the stream began.
pub struct Flight {
    inner: Mutex<Inner>,
    frame: Duration,
}

#[derive(Default)]
struct Inner {
    /// Sent and not acknowledged: the capture time that names a frame, and when it was sent.
    away: VecDeque<(u64, Duration)>,
    /// The shortest round trip in this stretch of [`REMEMBER`] and in the one before.
    shortest: [Option<Duration>; 2],
    since: Duration,
    /// This window: the shortest wait in queues, frames sent, and pictures held back because
    /// the frames before them were waiting.
    waited: Option<Duration>,
    sent: u32,
    held: u32,
}

impl Inner {
    fn round_trip(&self) -> Option<Duration> {
        self.shortest.iter().flatten().min().copied()
    }
}

impl Flight {
    pub fn new(fps: u32) -> Self {
        Self { inner: Mutex::default(), frame: Duration::from_secs(1) / fps.max(1) }
    }

    fn inner(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn sent(&self, captured_us: u64, now: Duration) {
        let mut i = self.inner();
        i.away.push_back((captured_us, now));
        i.sent += 1;
    }

    /// The viewer has the frame captured at `captured_us` (and so every one before it).
    pub fn shown(&self, captured_us: u64, now: Duration) {
        let mut i = self.inner();
        let mut took = None;
        while let Some(&(c, at)) = i.away.front().filter(|(c, _)| *c <= captured_us) {
            i.away.pop_front();
            if c == captured_us {
                took = Some(now.saturating_sub(at));
            }
        }
        let Some(took) = took else { return };
        if now.saturating_sub(i.since) > REMEMBER {
            i.shortest = [None, i.shortest[0]];
            i.since = now;
        }
        i.shortest[0] = Some(i.shortest[0].map_or(took, |s| s.min(took)));
        let wait = took.saturating_sub(i.round_trip().unwrap_or(took));
        i.waited = Some(i.waited.map_or(wait, |w| w.min(wait)));
    }

    /// Whether the next picture should be dropped rather than sent after the others.
    pub fn full(&self, now: Duration) -> bool {
        let mut i = self.inner();
        let Some(r) = i.round_trip() else {
            // Not known yet: a few, to find out.
            return i.away.len() >= MIN_FRAMES;
        };
        let room = ((r + QUEUE).as_secs_f64() / self.frame.as_secs_f64()).ceil() as usize;
        // Big frames on a slow link are few, but each takes long: the oldest one's age counts too.
        let late = i.away.front().is_some_and(|&(_, at)| now.saturating_sub(at) > r + QUEUE * 2);
        let full = late || i.away.len() >= room.max(MIN_FRAMES);
        i.held += full as u32;
        full
    }

    /// Whether the link was given more than it carries since the last time this was asked.
    pub fn congested(&self, now: Duration) -> bool {
        let mut i = self.inner();
        let (sent, held) = (std::mem::take(&mut i.sent), std::mem::take(&mut i.held));
        match i.waited.take() {
            Some(w) => w > STANDING || held * 10 > held + sent,
            // Nothing came back at all: stuck, unless what's out there is just still travelling.
            None => match (i.round_trip(), i.away.front()) {
                (Some(r), Some(&(_, at))) => now.saturating_sub(at) > r + QUEUE,
                _ => false,
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Run {
        sent: u32,
        dropped: u32,
        congested: u32,
        /// The longest a frame took to be acknowledged, in the second half.
        slowest: Duration,
        /// Bits a second at the end.
        rate: f64,
    }

    /// `secs` of a picture that changes all the time over a link with this round trip that
    /// carries `link` bits a second, the bitrate following it as [`crate::codec::Video`]'s does.
    fn run(fps: u32, round_trip_ms: u64, link: f64, start: f64, secs: u32) -> Run {
        let f = Flight::new(fps);
        let mut out = Run { sent: 0, dropped: 0, congested: 0, slowest: Duration::ZERO, rate: start };
        let mut acks: VecDeque<(u64, Duration, Duration)> = VecDeque::new();
        let mut free = Duration::ZERO;
        let mut window = Duration::ZERO;
        for n in 0..fps * secs {
            let now = Duration::from_secs(1) * n / fps;
            while acks.front().is_some_and(|a| a.1 <= now) {
                let (id, at, sent) = acks.pop_front().unwrap();
                f.shown(id, at);
                if n > fps * secs / 2 {
                    out.slowest = out.slowest.max(at - sent);
                }
            }
            if now - window >= Duration::from_millis(500) {
                window = now;
                if f.congested(now) {
                    out.congested += 1;
                    out.rate *= 0.7;
                } else {
                    out.rate = (out.rate * 1.15).min(start);
                }
            }
            if f.full(now) {
                out.dropped += 1;
                continue;
            }
            let id = now.as_micros() as u64;
            f.sent(id, now);
            out.sent += 1;
            free = free.max(now) + Duration::from_secs_f64(out.rate / fps as f64 / link);
            acks.push_back((id, free + Duration::from_millis(round_trip_ms), now));
        }
        out
    }

    #[test]
    fn distance_is_not_congestion() {
        for fps in [30, 60, 120, 240] {
            for ms in [1, 20, 60, 100, 250] {
                let r = run(fps, ms, 1e9, 20e6, 6);
                assert_eq!(r.congested, 0, "{fps} fps, {ms} ms");
                // Only while the first frames find out how far it is.
                let first = (ms as u32 * fps).div_ceil(1000) + 1;
                assert!(r.dropped <= first, "{fps} fps, {ms} ms: {} dropped", r.dropped);
            }
        }
    }

    #[test]
    fn a_slow_link_gets_less_and_stays_quick() {
        for ms in [5, 60, 150] {
            let r = run(60, ms, 6e6, 25e6, 20);
            assert!(r.congested > 0, "{ms} ms");
            assert!(r.rate < 8e6 && r.rate > 2e6, "{ms} ms: {:.1} Mbit/s", r.rate / 1e6);
            // What `full` lets wait, and the frame itself.
            assert!(r.slowest < Duration::from_millis(ms + 50) + QUEUE * 2, "{ms} ms: {:?}", r.slowest);
            assert!(r.sent > 60 * 20 * 7 / 10, "{ms} ms: {} sent", r.sent);
        }
    }

    #[test]
    fn a_link_that_stops_is_noticed() {
        let f = Flight::new(60);
        let ms = Duration::from_millis;
        f.sent(0, ms(0));
        f.shown(0, ms(20));
        assert!(!f.congested(ms(30)));
        for n in 1..=4 {
            f.sent(n, ms(30 + n * 16));
        }
        assert!(f.full(ms(100)));
        assert!(!f.congested(ms(60)), "still on their way");
        assert!(f.congested(ms(600)));
    }

    #[test]
    fn a_longer_route_is_learned() {
        let f = Flight::new(60);
        let ms = Duration::from_millis;
        for n in 0..3000u64 {
            let at = ms(n * 16);
            f.sent(n, at);
            f.shown(n, at + if n < 600 { ms(10) } else { ms(90) });
        }
        assert!(!f.congested(ms(48_000)) || f.inner().round_trip() == Some(ms(90)));
        assert_eq!(f.inner().round_trip(), Some(ms(90)));
    }
}
