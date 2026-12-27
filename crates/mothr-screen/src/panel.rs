//! The viewer's control panel: who has the keyboard, how the stream is doing, and the buttons.
//! Drawn on the processor into a small picture (only when something on it changes) that
//! [`crate::render`] puts over the stream.

use ab_glyph::{Font as _, FontRef, PxScale, ScaleFont as _, point};

const REGULAR: &[u8] = include_bytes!("../../../apps/desktop/assets/fonts/Geist-400.ttf");
const MEDIUM: &[u8] = include_bytes!("../../../apps/desktop/assets/fonts/Geist-500.ttf");

// The app's dark palette (`ui/tokens.rs`): the panel lies over any picture, so it doesn't follow
// the theme.
const RAISED: [u8; 3] = [0x17, 0x18, 0x1E];
const HOVER: [u8; 3] = [0x2B, 0x2C, 0x35];
const BORDER: [u8; 3] = [0x2B, 0x2C, 0x35];
const TEXT: [u8; 3] = [0xEC, 0xEC, 0xF1];
const MUTED: [u8; 3] = [0x9B, 0x9D, 0xAA];
const FAINT: [u8; 3] = [0x60, 0x62, 0x6E];
const LIVE: [u8; 3] = [0x8B, 0x7C, 0xF6];
const WARNING: [u8; 3] = [0xF5, 0xB5, 0x44];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    /// Take the keyboard and mouse to the other computer, or give them back.
    Control,
    Fullscreen,
    Close,
}

/// Everything the panel shows; it is drawn again when this changes.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Shown {
    /// The other computer.
    pub name: String,
    pub held: bool,
    pub fullscreen: bool,
    /// "60 fps · 12 Mbit/s · 8 ms", once known.
    pub stats: String,
    /// What the other computer doesn't take from here, if anything.
    pub problem: Option<String>,
    /// This system lets the window have its own shortcuts too.
    pub shortcuts: bool,
    /// It takes neither mouse nor keyboard.
    pub watch_only: bool,
    pub hover: Option<Action>,
    /// Hundredths: 100 is one pixel a point.
    pub scale: u32,
    /// The window's width, which it has to fit in.
    pub room: u32,
}

/// A drawn picture, RGBA, premultiplied.
#[derive(Default)]
pub struct Image {
    pub width: u32,
    pub height: u32,
    pub data: Vec<u8>,
}

#[derive(Default)]
pub struct Panel {
    pub image: Image,
    shown: Option<Shown>,
    buttons: Vec<(Action, [f32; 4])>,
}

struct Text<'a> {
    font: &'a FontRef<'a>,
    size: f32,
}

impl Text<'_> {
    fn scale(&self) -> PxScale {
        // Points to ab_glyph's scale (which is of the font's whole height).
        let units = self.font.units_per_em().unwrap_or(1000.0);
        PxScale::from(self.size * self.font.height_unscaled() / units)
    }

    fn width(&self, s: &str) -> f32 {
        let f = self.font.as_scaled(self.scale());
        let mut last = None;
        s.chars()
            .map(|c| {
                let id = f.glyph_id(c);
                let w = f.h_advance(id) + last.map_or(0.0, |l| f.kern(l, id));
                last = Some(id);
                w
            })
            .sum()
    }

    /// `s`, cut to fit `room` with an ellipsis.
    fn fit(&self, s: &str, room: f32) -> String {
        if self.width(s) <= room {
            return s.to_string();
        }
        let mut out: String = s.to_string();
        while out.pop().is_some() {
            let cut = format!("{}…", out.trim_end());
            if self.width(&cut) <= room {
                return cut;
            }
        }
        String::new()
    }
}

impl Image {
    fn new(width: u32, height: u32) -> Self {
        Self { width, height, data: vec![0; (width * height * 4) as usize] }
    }

    fn blend(&mut self, x: i32, y: i32, [r, g, b]: [u8; 3], a: f32) {
        if x < 0 || y < 0 || x >= self.width as i32 || y >= self.height as i32 || a <= 0.0 {
            return;
        }
        let i = ((y as u32 * self.width + x as u32) * 4) as usize;
        let a = a.min(1.0);
        for (p, c) in self.data[i..i + 4].iter_mut().zip([r, g, b, 255]) {
            *p = (c as f32 * a + *p as f32 * (1.0 - a)).round() as u8;
        }
    }

    /// A filled rectangle with round corners, smooth at the edges.
    fn round(&mut self, [x, y, w, h]: [f32; 4], radius: f32, color: [u8; 3], alpha: f32) {
        let (cx, cy, r) = (x + w / 2.0, y + h / 2.0, radius.min(w / 2.0).min(h / 2.0));
        for py in y.floor() as i32..(y + h).ceil() as i32 {
            for px in x.floor() as i32..(x + w).ceil() as i32 {
                let (dx, dy) = (((px as f32 + 0.5 - cx).abs() - w / 2.0 + r), ((py as f32 + 0.5 - cy).abs() - h / 2.0 + r));
                let d = dx.max(0.0).hypot(dy.max(0.0)) + dx.max(dy).min(0.0) - r;
                self.blend(px, py, color, (0.5 - d).clamp(0.0, 1.0) * alpha);
            }
        }
    }

    /// `s` from `x`, centred on `mid` by its capitals.
    fn text(&mut self, t: &Text, s: &str, x: f32, mid: f32, color: [u8; 3]) {
        let scale = t.scale();
        let f = t.font.as_scaled(scale);
        let capitals = t.font.outline_glyph(f.glyph_id('H').with_scale(scale)).map_or(t.size * 0.7, |o| -o.px_bounds().min.y);
        let (mut x, base, mut last) = (x, (mid + capitals / 2.0).round(), None);
        for c in s.chars() {
            let id = f.glyph_id(c);
            x += last.map_or(0.0, |l| f.kern(l, id));
            if let Some(o) = t.font.outline_glyph(id.with_scale_and_position(scale, point(x, base))) {
                let b = o.px_bounds();
                o.draw(|gx, gy, a| self.blend(b.min.x as i32 + gx as i32, b.min.y as i32 + gy as i32, color, a));
            }
            x += f.h_advance(id);
            last = Some(id);
        }
    }
}

impl Panel {
    /// Draw it if it changed; true when it did.
    pub fn show(&mut self, shown: &Shown) -> bool {
        if self.shown.as_ref() == Some(shown) {
            return false;
        }
        let regular = FontRef::try_from_slice(REGULAR).expect("a font that ships with Mothr");
        let medium = FontRef::try_from_slice(MEDIUM).expect("a font that ships with Mothr");
        let u = shown.scale.max(50) as f32 / 100.0;
        let strong = Text { font: &medium, size: 13.0 * u };
        let small = Text { font: &regular, size: 12.0 * u };

        let title = match (shown.watch_only, shown.held) {
            (true, _) => format!("Watching {}", shown.name),
            (false, true) => format!("Controlling {}", shown.name),
            (false, false) => shown.name.clone(),
        };
        let (hint, hint_color) = match (&shown.problem, shown.held) {
            (Some(why), _) => (why.clone(), WARNING),
            (None, true) if shown.shortcuts => ("Every key goes there. Press Esc 5 times to get the keyboard back.".to_string(), MUTED),
            (None, true) => ("Keys go there, except system shortcuts. Press Esc 5 times to get them back.".to_string(), MUTED),
            (None, false) => ("Your keyboard is on this computer. Click the picture to control it.".to_string(), MUTED),
        };
        let labels = [
            (Action::Control, if shown.held { "Release keyboard" } else { "Take control" }),
            (Action::Fullscreen, if shown.fullscreen { "Window" } else { "Full screen" }),
            (Action::Close, "Close"),
        ];
        let (pad, gap, button_pad) = (14.0 * u, 6.0 * u, 11.0 * u);
        let buttons: Vec<(Action, &str, f32)> = labels.into_iter().filter(|(a, _)| *a != Action::Control || !shown.watch_only).map(|(a, l)| (a, l, strong.width(l) + button_pad * 2.0)).collect();
        let buttons_width = buttons.iter().map(|b| b.2 + gap).sum::<f32>();
        let dot = 14.0 * u;
        // Room for numbers that grow, so the panel doesn't twitch every second.
        let stats_width = if shown.stats.is_empty() { 0.0 } else { small.width(&shown.stats).max(small.width("120 fps · 60 Mbit/s · 100 ms")) + pad };
        let most = (shown.room as f32 - 16.0 * u).max(120.0 * u);
        let lines = (dot + strong.width(&title) + pad + stats_width).max(small.width(&hint));
        let width = (pad + lines + pad + buttons_width + pad - gap).min(most);
        // What the text may take beside the buttons; a small window shows less of it.
        let lines = (width - pad * 3.0 - buttons_width + gap).max(0.0);
        let height = 54.0 * u;
        let (w, h) = (width.ceil() as u32, height.ceil() as u32);

        let mut image = Image::new(w, h);
        image.round([0.0, 0.0, w as f32, h as f32], 12.0 * u, BORDER, 1.0);
        image.round([u, u, w as f32 - 2.0 * u, h as f32 - 2.0 * u], 11.0 * u, RAISED, 1.0);
        let (first, second) = (height * 0.34, height * 0.68);
        let live = if shown.held { LIVE } else { FAINT };
        image.round([pad, first - 3.5 * u, 7.0 * u, 7.0 * u], 3.5 * u, live, 1.0);
        let title_room = lines - dot;
        let show_stats = stats_width > 0.0 && title_room > strong.width(&title) + stats_width;
        image.text(&strong, &strong.fit(&title, title_room), pad + dot, first, TEXT);
        if show_stats {
            image.text(&small, &shown.stats, pad + lines - small.width(&shown.stats), first, FAINT);
        }
        image.text(&small, &small.fit(&hint, lines), pad, second, hint_color);

        self.buttons.clear();
        let (mut x, bh) = (width - pad - buttons_width + gap, 30.0 * u);
        for (action, label, bw) in buttons {
            let at = [x, (height - bh) / 2.0, bw, bh];
            let main = action == Action::Control && !shown.held;
            // The one thing to do next stands out, in monochrome, as in the app.
            let (back, front) = match (main, shown.hover == Some(action)) {
                (true, false) => (Some(TEXT), RAISED),
                (true, true) => (Some([0xFF, 0xFF, 0xFF]), RAISED),
                (false, true) => (Some(HOVER), TEXT),
                (false, false) => (None, TEXT),
            };
            if let Some(back) = back {
                image.round(at, 8.0 * u, back, 1.0);
            }
            image.text(&strong, label, x + button_pad, height / 2.0, front);
            self.buttons.push((action, at));
            x += bw + gap;
        }
        self.image = image;
        self.shown = Some(shown.clone());
        true
    }

    /// Where it goes in a window this wide: its left edge and its top.
    pub fn place(&self, window: u32) -> (u32, u32) {
        let u = self.shown.as_ref().map_or(1.0, |s| s.scale as f32 / 100.0);
        (window.saturating_sub(self.image.width) / 2, (8.0 * u) as u32)
    }

    /// Whether a window position is on the panel.
    pub fn contains(&self, window: u32, x: f64, y: f64) -> bool {
        let (px, py) = self.place(window);
        x >= px as f64 && y >= py as f64 && x < (px + self.image.width) as f64 && y < (py + self.image.height) as f64
    }

    /// The button at a window position.
    pub fn hit(&self, window: u32, x: f64, y: f64) -> Option<Action> {
        let (px, py) = self.place(window);
        let (x, y) = (x as f32 - px as f32, y as f32 - py as f32);
        self.buttons.iter().find(|(_, [bx, by, bw, bh])| x >= *bx && y >= *by && x < bx + bw && y < by + bh).map(|(a, _)| *a)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shown(held: bool, room: u32) -> Shown {
        Shown { name: "studio".into(), held, stats: "60 fps · 12 Mbit/s · 8 ms".into(), scale: 100, room, ..Default::default() }
    }

    #[test]
    fn buttons_are_where_they_are_drawn() {
        for (room, scale) in [(1280, 100), (2560, 200), (640, 100)] {
            let mut p = Panel::default();
            assert!(p.show(&Shown { scale, ..shown(true, room) }));
            assert!(p.image.width <= room, "{} in {room}", p.image.width);
            let (px, py) = p.place(room);
            for (action, [x, y, w, h]) in p.buttons.clone() {
                assert!(x >= 0.0 && x + w <= p.image.width as f32, "{action:?} in {room}");
                let (cx, cy) = ((px as f32 + x + w / 2.0) as f64, (py as f32 + y + h / 2.0) as f64);
                assert_eq!(p.hit(room, cx, cy), Some(action));
                assert!(p.contains(room, cx, cy));
            }
            assert_eq!(p.hit(room, 0.0, 0.0), None);
        }
    }

    #[test]
    fn it_is_drawn_again_only_when_it_changes() {
        let mut p = Panel::default();
        assert!(p.show(&shown(true, 1280)));
        assert!(!p.show(&shown(true, 1280)));
        assert!(p.show(&shown(false, 1280)));
    }

    #[test]
    fn a_screen_that_cant_be_controlled_offers_no_control() {
        let mut p = Panel::default();
        p.show(&Shown { problem: Some("It takes no keyboard or mouse.".into()), watch_only: true, ..shown(false, 1280) });
        assert!(p.buttons.iter().all(|(a, _)| *a != Action::Control));
    }
}
