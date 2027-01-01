//! How screens and sheets come and go: a page slides over the one it was opened from and back off
//! it, and a sheet rises, follows the finger that pulls it down, and leaves.

use gpui_kit::*;
use std::time::Duration;
use web_time::Instant;

/// A page or a sheet on its way in, and on its way out: leaving is quicker than arriving.
pub const IN: Duration = Duration::from_millis(320);
pub const OUT: Duration = Duration::from_millis(240);

/// Something moving from 0 to 1. The clock starts with the first frame that shows it, so building
/// a heavy screen doesn't use up the time it had to arrive in.
#[derive(Debug, Clone, Copy)]
pub struct Moving {
    began: Option<Instant>,
    takes: Duration,
}

impl Moving {
    pub fn new(takes: Duration) -> Self {
        Self { began: None, takes }
    }

    /// How far it is now, eased, and `None` once it has arrived. Asks for the next frame.
    pub fn step(&mut self, window: &mut Window, cx: &App) -> Option<f32> {
        if cx.reduce_motion() {
            return None;
        }
        let began = *self.began.get_or_insert_with(Instant::now);
        let t = progress(began.elapsed(), self.takes)?;
        window.request_animation_frame();
        Some(t)
    }
}

/// Starts fast and settles gently, the way both phone systems move their screens.
fn progress(elapsed: Duration, takes: Duration) -> Option<f32> {
    let t = elapsed.as_secs_f32() / takes.as_secs_f32();
    (t < 1.).then(|| 1. - (1. - t).powi(3))
}

/// A sheet under a finger: how far it was pulled down, and whether to let it go.
#[derive(Debug, Clone, Copy, Default)]
pub struct Pull {
    pub by: f32,
    /// How far it goes with each movement, evened out: a flick closes a sheet that was hardly moved.
    speed: f32,
    /// A finger is down. What a flick leaves gliding comes in the same events, and pulls nothing.
    held: bool,
}

impl Pull {
    /// The finger came down.
    pub fn grab(&mut self) {
        self.held = true;
    }

    /// The finger moved. Returns whether the sheet took it (and not what is in it).
    pub fn drag(&mut self, dy: f32, at_top: bool) -> bool {
        if !self.held || (self.by <= 0. && !(dy > 0. && at_top)) {
            return false;
        }
        self.by = (self.by + dy).max(0.);
        self.speed = (self.speed + dy) / 2.;
        true
    }

    /// The finger is gone: whether the sheet goes too. Otherwise it returns to its place.
    pub fn release(&mut self) -> bool {
        self.held = false;
        self.by > 120. || (self.by > 24. && self.speed > 6.)
    }
}

#[cfg(test)]
mod tests {
    // Not `super::*`: GPUI's `test` attribute would shadow the standard one.
    use super::{IN, Pull, progress};
    use std::time::Duration;

    #[test]
    fn it_settles_and_ends() {
        assert_eq!(progress(Duration::ZERO, IN), Some(0.));
        let half = progress(IN / 2, IN).unwrap();
        assert!(half > 0.8 && half < 1.);
        assert_eq!(progress(IN, IN), None);
    }

    #[test]
    fn a_sheet_only_follows_a_pull_from_its_top() {
        let mut p = Pull::default();
        assert!(!p.drag(10., true), "nobody holds it");
        p.grab();
        assert!(!p.drag(10., false), "the content scrolls");
        assert!(!p.drag(-10., true));
        assert!(p.drag(30., true));
        // Once it moves it has the finger, whatever the content is at.
        assert!(p.drag(-50., false));
        assert_eq!(p.by, 0.);
    }

    #[test]
    fn a_long_pull_or_a_flick_closes_it() {
        let mut slow = Pull::default();
        slow.grab();
        for _ in 0..30 {
            slow.drag(2., true);
        }
        assert!(!slow.release());
        slow.grab();
        for _ in 0..35 {
            slow.drag(2., true);
        }
        assert!(slow.release());
        let mut flick = Pull::default();
        flick.grab();
        flick.drag(12., true);
        flick.drag(20., true);
        assert!(flick.release());
    }
}
