//! Painting the graph's lines and dots. The whole visible part is one canvas behind the rows, so
//! a line is one unbroken path however many rows it passes.

use super::super::tokens::{self, sz};
use gpui_kit::*;
use mothr_git::lanes::Lanes;
use std::ops::Range;
use std::rc::Rc;

pub const ROW_H: f32 = 26.;
pub const LANE_W: f32 = 15.;
/// From the left edge to the middle of the first lane.
pub const PAD: f32 = 16.;
const DOT: f32 = 4.;
const LINE: f32 = 2.;

/// Where things are, from the top of the first row.
#[derive(Clone, Copy, PartialEq, Debug, Default)]
pub struct Rows {
    pub row_h: Pixels,
    /// The row with details open below it, and how tall those are.
    pub open: Option<(usize, Pixels)>,
}

impl Rows {
    pub fn top(&self, row: usize) -> Pixels {
        self.row_h * row as f32 + self.open.filter(|(r, _)| row > *r).map(|o| o.1).unwrap_or_default()
    }

    pub fn mid(&self, row: usize) -> Pixels {
        self.top(row) + self.row_h / 2.
    }

    /// The rows between two heights, with one more on either side.
    pub fn between(&self, from: Pixels, to: Pixels, rows: usize) -> Range<usize> {
        let at = |y: Pixels| {
            let y = y.max(px(0.));
            match self.open {
                Some((r, h)) if y > self.row_h * (r + 1) as f32 => ((y - h).max(self.row_h * r as f32) / self.row_h) as usize,
                _ => (y / self.row_h) as usize,
            }
        };
        at(from).saturating_sub(1)..(at(to) + 2).min(rows)
    }
}

/// How a dot is drawn.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Dot {
    Commit,
    /// What is checked out.
    Head,
    Stash,
    /// The uncommitted changes: nothing is recorded yet.
    Open,
}

pub struct Scene {
    pub lanes: Rc<Lanes>,
    pub rows: Rows,
    pub visible: Range<usize>,
    /// The dots of the visible rows.
    pub dots: Vec<Dot>,
    /// Rows above this one on the first line are the uncommitted changes' way to HEAD.
    pub pending: usize,
    /// The row under the pointer: its line stands out.
    pub hover: Option<usize>,
}

pub fn lane_x(col: usize) -> Pixels {
    sz(PAD + LANE_W * col as f32)
}

pub fn lane_color(pal: &tokens::Palette, color: usize) -> Hsla {
    pal.lanes[color % pal.lanes.len()]
}

pub fn paint(scene: &Scene, bounds: Bounds<Pixels>, pal: &tokens::Palette, window: &mut Window) {
    let at = |col: usize, y: Pixels| point(bounds.origin.x + lane_x(col), bounds.origin.y + y);
    let steps_from = scene.visible.start.saturating_sub(1);
    let hot = scene.hover.and_then(|r| scene.lanes.nodes.get(r)).map(|n| n.line);
    let own = scene.lanes.nodes.first().map(|n| n.line);
    for (i, line) in scene.lanes.lines.iter().enumerate() {
        let shown = || line.steps.iter().filter(|s| (steps_from..scene.visible.end).contains(&s.row));
        if shown().next().is_none() {
            continue;
        }
        let pending = |row: usize| Some(i) == own && row < scene.pending;
        let width = if Some(i) == hot { LINE + 1. } else { LINE };
        for grey in [true, false] {
            // A wider line of the background's color below each one keeps crossings readable.
            for under in [true, false] {
                let mut path = PathBuilder::stroke(sz(if under { width + 2. } else { width }));
                if grey && !under {
                    path = path.dash_array(&[sz(3.), sz(3.)]);
                }
                let mut pen = None;
                for s in shown().filter(|s| pending(s.row) == grey) {
                    let (y1, y2) = (scene.rows.mid(s.row), scene.rows.mid(s.row + 1));
                    let (from, to) = (at(s.from, y1), at(s.to, y2));
                    if pen != Some(from) {
                        path.move_to(from);
                    }
                    if s.from == s.to {
                        path.line_to(to);
                    } else {
                        // Across one row's height, whatever is open between the two.
                        let h = scene.rows.row_h;
                        let (a, b) = if s.early { (from, at(s.to, y1 + h)) } else { (at(s.from, y2 - h), to) };
                        if a != from {
                            path.line_to(a);
                        }
                        path.cubic_bezier_to(b, point(a.x, a.y + h * 0.75), point(b.x, b.y - h * 0.75));
                        if b != to {
                            path.line_to(to);
                        }
                    }
                    pen = Some(to);
                }
                if pen.is_some() && let Ok(p) = path.build() {
                    let color = if under { pal.bg.opacity(0.8) } else if grey { pal.text_faint } else { lane_color(pal, line.color) };
                    window.paint_path(p, color);
                }
            }
        }
    }
    let disc = |window: &mut Window, c: Point<Pixels>, r: Pixels, color: Hsla| {
        window.paint_quad(fill(Bounds::new(point(c.x - r, c.y - r), size(r * 2., r * 2.)), color).corner_radii(r));
    };
    for (row, dot) in scene.visible.clone().zip(&scene.dots) {
        let Some(n) = scene.lanes.nodes.get(row) else { continue };
        let c = at(n.col, scene.rows.mid(row));
        let color = if *dot == Dot::Open { pal.text_muted } else { lane_color(pal, n.color) };
        let r = sz(if scene.hover == Some(row) { DOT + 1. } else { DOT });
        disc(window, c, r + sz(1.), pal.bg);
        match dot {
            Dot::Commit => disc(window, c, r, color),
            Dot::Head => {
                disc(window, c, r + sz(2.5), pal.bg);
                disc(window, c, r + sz(1.5), color);
                disc(window, c, r - sz(0.3), pal.bg);
                disc(window, c, r - sz(1.8), color);
            }
            Dot::Stash => {
                let square = |window: &mut Window, r: Pixels, color: Hsla| {
                    window.paint_quad(fill(Bounds::new(point(c.x - r, c.y - r), size(r * 2., r * 2.)), color).corner_radii(sz(1.5)));
                };
                square(window, r + sz(0.5), color);
                square(window, r - sz(1.), pal.bg);
                square(window, r - sz(2.4), color);
            }
            Dot::Open => {
                disc(window, c, r + sz(0.5), color);
                disc(window, c, r - sz(1.2), pal.bg);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::Rows;
    use gpui_kit::px;

    #[test]
    fn rows_make_room_for_the_open_details() {
        let r = Rows { row_h: px(20.), open: Some((2, px(100.))) };
        assert_eq!((r.top(2), r.top(3), r.mid(3)), (px(40.), px(160.), px(170.)));
        // Inside the details, above them and below them.
        assert_eq!(r.between(px(100.), px(110.), 50), 1..4);
        assert_eq!(r.between(px(0.), px(39.), 50), 0..3);
        assert_eq!(r.between(px(165.), px(205.), 50), 2..7);
        assert_eq!(r.between(px(165.), px(2000.), 9), 2..9);
    }
}
