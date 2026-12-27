//! Which keys go to the other computer, and the way out: Escape five times in a row.

use std::time::{Duration, Instant};
use winit::keyboard::KeyCode;

/// This many presses of Escape, with nothing between them, give the keyboard back.
pub const ESCAPES: u32 = 5;
/// The longest pause between two of them.
const PAUSE: Duration = Duration::from_millis(700);

/// Counts presses of Escape in a row.
#[derive(Default)]
pub struct Escapes {
    count: u32,
    last: Option<Instant>,
}

impl Escapes {
    /// A key was pressed (repeats of a held key don't count); true at the fifth Escape.
    pub fn press(&mut self, code: KeyCode, now: Instant) -> bool {
        if code != KeyCode::Escape {
            *self = Self::default();
            return false;
        }
        if self.last.is_some_and(|l| now.saturating_duration_since(l) > PAUSE) {
            self.count = 0;
        }
        self.count += 1;
        self.last = Some(now);
        if self.count >= ESCAPES {
            *self = Self::default();
            return true;
        }
        false
    }
}

/// The keys held down in the viewer, whoever they go to.
#[derive(Default)]
pub struct Down(Vec<KeyCode>);

impl Down {
    /// True when the key wasn't down already (false: it repeats).
    pub fn press(&mut self, code: KeyCode) -> bool {
        let new = !self.0.contains(&code);
        if new {
            self.0.push(code);
        }
        new
    }

    pub fn release(&mut self, code: KeyCode) {
        self.0.retain(|c| *c != code);
    }

    pub fn clear(&mut self) {
        self.0.clear();
    }

    /// Ctrl, Alt and Shift: what the viewer's own shortcuts start with.
    pub fn ours(&self) -> bool {
        let any = |a, b| self.0.contains(&a) || self.0.contains(&b);
        any(KeyCode::ControlLeft, KeyCode::ControlRight) && any(KeyCode::AltLeft, KeyCode::AltRight) && any(KeyCode::ShiftLeft, KeyCode::ShiftRight)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn five_escapes_in_a_row() {
        let (mut e, t) = (Escapes::default(), Instant::now());
        let at = |ms| t + Duration::from_millis(ms);
        assert_eq!((0..5).map(|i| e.press(KeyCode::Escape, at(i * 200))).collect::<Vec<_>>(), [false, false, false, false, true]);
        assert!(!e.press(KeyCode::Escape, at(1000)), "it starts over");
    }

    #[test]
    fn another_key_or_a_pause_starts_over() {
        let (mut e, t) = (Escapes::default(), Instant::now());
        let at = |ms| t + Duration::from_millis(ms);
        for i in 0..4 {
            assert!(!e.press(KeyCode::Escape, at(i * 100)));
        }
        assert!(!e.press(KeyCode::KeyA, at(450)));
        for i in 5..9 {
            assert!(!e.press(KeyCode::Escape, at(i * 100)));
        }
        assert!(!e.press(KeyCode::Escape, at(3000)), "too long after the fourth");
    }

    #[test]
    fn shortcuts_need_all_three() {
        let mut d = Down::default();
        assert!(d.press(KeyCode::ControlRight) && d.press(KeyCode::AltLeft));
        assert!(!d.ours());
        assert!(d.press(KeyCode::ShiftLeft) && !d.press(KeyCode::ShiftLeft));
        assert!(d.ours());
        d.release(KeyCode::AltLeft);
        assert!(!d.ours());
    }
}
