//! A terminal's grid of cells: how it is painted, from whichever screen an app has. The desktop
//! fills a [`Grid`] from its own emulator, the phone and the web from the [`TerminalScreen`]s
//! the hub sends ([`Grid::of_screen`]).

use super::tokens::{self, Palette, sz};
use gpui_kit::*;
use mothr_core::{RGB_FLAG, TermColor, TerminalScreen};

pub const FONT_SIZE: f32 = 13.0;
pub const LINE_HEIGHT: f32 = 1.35;

/// A cell's size.
#[derive(Clone, Copy, PartialEq)]
pub struct CellSize {
    pub w: Pixels,
    pub h: Pixels,
}

/// A cell of the terminal font at `font_size`.
pub fn cell_size(font_size: Pixels, window: &Window) -> CellSize {
    let ts = window.text_system();
    let id = ts.resolve_font(&mono_font());
    let w = ts.advance(id, font_size, 'm').map(|s| s.width).unwrap_or(font_size * 0.6);
    CellSize { w, h: (font_size * LINE_HEIGHT).round() }
}

pub fn mono_font() -> Font {
    font(tokens::FONT_MONO)
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct CellStyle {
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
    pub wavy: bool,
    pub strike: bool,
}

/// Which font a character is drawn in. Geist Mono has ASCII and Latin-1. On a desktop the rest
/// comes from the fonts the user has; phones and browsers have none for a prompt's icons, and
/// theirs for boxes don't meet at the edges, so the app brings its own there
/// ([`super::theme::load_fonts`]). What those lack still comes from the system.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Face {
    Text,
    /// JetBrains Mono: boxes, blocks, arrows, Greek, Cyrillic.
    Box,
    /// The Nerd Fonts symbols, as wide as they are tall.
    Icon,
    /// Powerline's, as tall as a row.
    Separator,
}

impl Face {
    fn of(text: &str) -> Self {
        match text.chars().next().map_or(0, u32::from) {
            _ if !super::theme::BRINGS_TERMINAL_FONTS => Self::Text,
            0xE0B0..=0xE0D7 => Self::Separator,
            0xE000..=0xF8FF | 0xF0000..=0xFFFFD => Self::Icon,
            0x100..=0x2FF | 0x370..=0x52F | 0x2000..=0x2BFF => Self::Box,
            _ => Self::Text,
        }
    }
}

struct Seg {
    col: usize,
    cells: usize,
    text: String,
    fg: Hsla,
    style: CellStyle,
    face: Face,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CursorLook {
    /// Filled by the cell under it ([`Grid::put`] gets its colors swapped).
    Filled,
    Beam,
    Underline,
    /// The terminal doesn't have the keyboard.
    Outline,
}

/// What a terminal shows, ready to paint: runs of text and backgrounds by row.
pub struct Grid {
    segs: Vec<Vec<Seg>>,
    bgs: Vec<(usize, usize, usize, Hsla)>,
    pub cursor: Option<(usize, usize, CursorLook)>,
}

impl Grid {
    pub fn new(rows: usize) -> Self {
        Self { segs: (0..rows).map(|_| vec![]).collect(), bgs: vec![], cursor: None }
    }

    /// Put one character (with what combines with it) in a cell, left to right. `bg` is None for
    /// the terminal's own background.
    #[allow(clippy::too_many_arguments)]
    pub fn put(&mut self, row: usize, col: usize, text: &str, wide: bool, fg: Hsla, bg: Option<Hsla>, style: CellStyle) {
        let width = if wide { 2 } else { 1 };
        if let Some(bg) = bg {
            match self.bgs.last_mut() {
                Some(last) if last.0 == row && last.2 == col && last.3 == bg => last.2 = col + width,
                _ => self.bgs.push((row, col, col + width, bg)),
            }
        }
        let Some(line) = self.segs.get_mut(row) else { return };
        let face = Face::of(text);
        // An icon is placed in its own cell.
        let runs = matches!(face, Face::Text | Face::Box);
        match line.last_mut() {
            Some(last) if !wide && runs && last.face == face && last.cells == last.text.chars().count() && last.col + last.cells == col && last.fg == fg && last.style == style && text.chars().count() == 1 => {
                last.text.push_str(text);
                last.cells += 1;
            }
            _ => line.push(Seg { col, cells: width, text: text.to_string(), fg, style, face }),
        }
    }

    /// A screen the hub sent. The cursor is filled while the terminal has the keyboard.
    pub fn of_screen(screen: &TerminalScreen, focused: bool, pal: &Palette) -> Self {
        let mut grid = Self::new(usize::from(screen.rows).max(screen.lines.len()));
        let cursor = screen.cursor.map(|[r, c]| (usize::from(r), usize::from(c)));
        let mut under_cursor = false;
        for (row, line) in screen.lines.iter().enumerate() {
            let mut col = 0;
            for span in line {
                let mut fg = span.fg.map_or(pal.text, |c| term_color(c, pal));
                let mut bg = span.bg.map(|c| term_color(c, pal));
                if span.inverse {
                    (fg, bg) = (bg.unwrap_or(pal.code_bg), Some(fg));
                }
                if span.dim {
                    fg = fg.opacity(0.66);
                }
                let style = CellStyle { bold: span.bold, italic: span.italic, underline: span.underline, ..Default::default() };
                for c in span.text.chars() {
                    // A wide character takes two cells; the snapshot leaves out the second.
                    let wide = is_wide(c);
                    let here = focused && cursor == Some((row, col));
                    under_cursor |= here;
                    let (fg, bg) = if here { (pal.code_bg, Some(pal.text)) } else { (fg, bg) };
                    grid.put(row, col, c.encode_utf8(&mut [0; 4]), wide, fg, bg, style);
                    col += if wide { 2 } else { 1 };
                }
            }
        }
        if let Some((row, col)) = cursor {
            if focused && !under_cursor {
                // Past the end of the line's text.
                grid.put(row, col, " ", false, pal.code_bg, Some(pal.text), CellStyle::default());
            }
            grid.cursor = Some((row, col, if focused { CursorLook::Filled } else { CursorLook::Outline }));
        }
        grid
    }

    pub fn paint(self, bounds: Bounds<Pixels>, cell: CellSize, font_size: Pixels, pal: &Palette, window: &mut Window, cx: &mut App) {
        window.paint_quad(fill(bounds, pal.code_bg));
        let rows = self.segs.len();
        let origin = bounds.origin;
        let at = |row: usize, col: usize| point(origin.x + cell.w * col as f32, origin.y + cell.h * row as f32);
        for (row, start, end, color) in self.bgs {
            window.paint_quad(fill(Bounds::new(at(row, start), size(cell.w * (end - start) as f32, cell.h)), color));
        }
        let base = mono_font();
        for (row, line) in self.segs.into_iter().enumerate() {
            for seg in line {
                let decorated = seg.style.underline || seg.style.strike;
                if !decorated && seg.text.trim().is_empty() {
                    continue;
                }
                let mut font = match seg.face {
                    Face::Text => base.clone(),
                    Face::Box => font("JetBrains Mono"),
                    Face::Icon | Face::Separator => font("Symbols Nerd Font Mono"),
                };
                if seg.style.bold {
                    font.weight = FontWeight::BOLD;
                }
                if seg.style.italic {
                    font.style = FontStyle::Italic;
                }
                let run = TextRun {
                    len: seg.text.len(),
                    font,
                    color: seg.fg,
                    background_color: None,
                    underline: seg.style.underline.then_some(UnderlineStyle { thickness: px(1.), color: Some(seg.fg), wavy: seg.style.wavy }),
                    strikethrough: seg.style.strike.then_some(StrikethroughStyle { thickness: px(1.), color: Some(seg.fg) }),
                };
                if matches!(seg.face, Face::Icon | Face::Separator) {
                    // Drawn from the left of its cell; an icon is a little wider, as the space after it allows.
                    let em = if seg.face == Face::Separator { cell.h } else { cell.w * 1.5 };
                    let shaped = window.text_system().shape_line(seg.text.clone().into(), em, &[run], None);
                    // The font sets the caps that open to the left against the right of their box.
                    let opens_left = matches!(
                        seg.text.chars().next(),
                        Some('\u{e0b2}' | '\u{e0b3}' | '\u{e0b6}' | '\u{e0b7}' | '\u{e0ba}' | '\u{e0bb}' | '\u{e0be}' | '\u{e0bf}' | '\u{e0c2}' | '\u{e0c3}' | '\u{e0c5}' | '\u{e0c7}' | '\u{e0ca}' | '\u{e0d4}')
                    );
                    let mut o = at(row, seg.col);
                    if seg.face == Face::Icon {
                        o.x -= (em - cell.w) / 2.;
                    } else if opens_left {
                        o.x -= em - cell.w;
                    }
                    let _ = shaped.paint(o, cell.h, TextAlign::Left, None, window, cx);
                    continue;
                }
                let per_glyph = if seg.cells > seg.text.chars().count() { cell.w * 2. } else { cell.w };
                let shaped = window.text_system().shape_line(seg.text.into(), font_size, &[run], Some(per_glyph));
                let _ = shaped.paint(at(row, seg.col), cell.h, TextAlign::Left, None, window, cx);
            }
        }
        // The cursor, when it isn't the filled block painted with the text.
        if let Some((row, col, look)) = self.cursor.filter(|(r, _, look)| *r < rows && *look != CursorLook::Filled) {
            let o = at(row, col);
            let thin = px(2.);
            window.paint_quad(match look {
                CursorLook::Beam => fill(Bounds::new(o, size(thin, cell.h)), pal.text),
                CursorLook::Underline => fill(Bounds::new(point(o.x, o.y + cell.h - thin), size(cell.w, thin)), pal.text),
                _ => outline(Bounds::new(o, size(cell.w, cell.h)), pal.text_muted, BorderStyle::Solid),
            });
        }
    }
}

/// A screen the hub sent, as an element that keeps its rows in view.
pub fn screen(shown: std::sync::Arc<TerminalScreen>, focused: bool, font_size: Pixels, pal: &Palette) -> impl IntoElement + use<> {
    let pal = *pal;
    canvas(
        move |_, window, _| cell_size(font_size, window),
        move |bounds, cell, window, cx| {
            window.with_content_mask(Some(ContentMask { bounds }), |window| Grid::of_screen(&shown, focused, &pal).paint(bounds, cell, font_size, &pal, window, cx));
        },
    )
    .size_full()
}

pub fn rgb_hsla(r: u8, g: u8, b: u8) -> Hsla {
    gpui_kit::rgb((u32::from(r) << 16) | (u32::from(g) << 8) | u32::from(b)).into()
}

/// A color of the 256-color table; the first 16 are the theme's.
pub fn table_color(i: usize, pal: &Palette) -> Hsla {
    match i {
        0..16 => pal.ansi[i],
        16..232 => {
            let i = i - 16;
            let v = |n: usize| if n == 0 { 0 } else { (55 + n * 40) as u8 };
            rgb_hsla(v(i / 36), v((i / 6) % 6), v(i % 6))
        }
        232..256 => {
            let g = (8 + (i - 232) * 10) as u8;
            rgb_hsla(g, g, g)
        }
        _ => pal.text,
    }
}

fn term_color(c: TermColor, pal: &Palette) -> Hsla {
    if c & RGB_FLAG != 0 { rgb_hsla((c >> 16) as u8, (c >> 8) as u8, c as u8) } else { table_color(c as usize, pal) }
}

/// Whether a character takes two cells: CJK, full-width forms and emoji.
fn is_wide(c: char) -> bool {
    matches!(c as u32,
        0x1100..=0x115F | 0x2E80..=0x303E | 0x3041..=0x33FF | 0x3400..=0x4DBF | 0x4E00..=0x9FFF | 0xA000..=0xA4CF | 0xAC00..=0xD7A3
        | 0xF900..=0xFAFF | 0xFE30..=0xFE6F | 0xFF00..=0xFF60 | 0xFFE0..=0xFFE6 | 0x1F300..=0x1F64F | 0x1F680..=0x1F6FF | 0x1F900..=0x1F9FF | 0x20000..=0x3FFFD)
}

/// The grid that fits in `room`: columns and rows for the shell.
pub fn fits(room: Size<Pixels>, cell: CellSize) -> (u16, u16) {
    (((room.width / cell.w).floor() as u16).max(2), ((room.height / cell.h).floor() as u16).max(1))
}

/// The terminal's own text size, on the app's scale.
pub fn font_size() -> Pixels {
    sz(FONT_SIZE)
}

/// The bytes a terminal sends for a keystroke. `app_cursor`: the program asked for application
/// cursor keys.
pub fn key_bytes(ks: &Keystroke, app_cursor: bool) -> Option<Vec<u8>> {
    let m = &ks.modifiers;
    // xterm's modifier parameter: 1 + shift + 2·alt + 4·ctrl.
    let modp = 1 + m.shift as u8 + 2 * m.alt as u8 + 4 * m.control as u8;
    let csi = |final_: &str| -> Vec<u8> {
        if modp > 1 { format!("\x1b[1;{modp}{final_}").into_bytes() } else if app_cursor { format!("\x1bO{final_}").into_bytes() } else { format!("\x1b[{final_}").into_bytes() }
    };
    let tilde = |n: u8| -> Vec<u8> { if modp > 1 { format!("\x1b[{n};{modp}~").into_bytes() } else { format!("\x1b[{n}~").into_bytes() } };
    let alt = |mut b: Vec<u8>| -> Vec<u8> {
        if m.alt {
            b.insert(0, 0x1b);
        }
        b
    };
    let bytes = match ks.key.as_str() {
        "enter" => alt(b"\r".to_vec()),
        "backspace" if m.control => alt(vec![0x08]),
        "backspace" => alt(vec![0x7f]),
        "tab" if m.shift => b"\x1b[Z".to_vec(),
        "tab" => alt(b"\t".to_vec()),
        "escape" => alt(vec![0x1b]),
        "up" => csi("A"),
        "down" => csi("B"),
        "right" => csi("C"),
        "left" => csi("D"),
        "home" => csi("H"),
        "end" => csi("F"),
        "insert" => tilde(2),
        "delete" => tilde(3),
        "pageup" => tilde(5),
        "pagedown" => tilde(6),
        "f1" => csi("P"),
        "f2" => csi("Q"),
        "f3" => csi("R"),
        "f4" => csi("S"),
        "f5" => tilde(15),
        "f6" => tilde(17),
        "f7" => tilde(18),
        "f8" => tilde(19),
        "f9" => tilde(20),
        "f10" => tilde(21),
        "f11" => tilde(23),
        "f12" => tilde(24),
        "space" if m.control => vec![0],
        key if m.control && !m.platform => {
            let c = key.chars().next().filter(|_| key.chars().count() == 1)?;
            let code = match c.to_ascii_lowercase() {
                c @ 'a'..='z' => c as u8 - b'a' + 1,
                '@' | '2' => 0,
                '[' | '3' => 0x1b,
                '\\' | '4' => 0x1c,
                ']' | '5' => 0x1d,
                '^' | '6' => 0x1e,
                '_' | '-' | '7' => 0x1f,
                '/' => 0x1f,
                '8' => 0x7f,
                _ => return None,
            };
            alt(vec![code])
        }
        _ if m.platform => return None,
        _ => {
            let text = ks.key_char.clone().or_else(|| (ks.key.chars().count() == 1).then(|| ks.key.clone()))?;
            alt(text.into_bytes())
        }
    };
    Some(bytes)
}

#[cfg(test)]
mod tests {
    // Not `super::*`: GPUI's glob brings its own `test` attribute.
    use super::{Grid, key_bytes};
    use gpui_kit::Keystroke;
    use mothr_core::{TermSpan, TerminalScreen};

    fn ks(s: &'static str) -> Keystroke {
        Keystroke::parse(s).unwrap()
    }

    #[test]
    fn keys_become_terminal_bytes() {
        assert_eq!(key_bytes(&ks("ctrl-c"), false), Some(vec![3]));
        assert_eq!(key_bytes(&ks("enter"), false), Some(b"\r".to_vec()));
        assert_eq!(key_bytes(&ks("up"), false), Some(b"\x1b[A".to_vec()));
        assert_eq!(key_bytes(&ks("up"), true), Some(b"\x1bOA".to_vec()));
        assert_eq!(key_bytes(&ks("ctrl-left"), false), Some(b"\x1b[1;5D".to_vec()));
        assert_eq!(key_bytes(&ks("alt-b"), false), Some(b"\x1bb".to_vec()));
        assert_eq!(key_bytes(&ks("delete"), false), Some(b"\x1b[3~".to_vec()));
    }

    #[test]
    fn a_wide_character_takes_two_cells() {
        let pal = super::Palette::dark();
        let line = vec![TermSpan { text: "a漢b".into(), ..Default::default() }];
        let grid = Grid::of_screen(&TerminalScreen { rows: 1, cols: 10, lines: vec![line], cursor: Some([0, 9]), ..Default::default() }, false, &pal);
        let at: Vec<_> = grid.segs[0].iter().map(|s| (s.col, s.cells, s.text.clone())).collect();
        assert_eq!(at, [(0, 1, "a".into()), (1, 2, "漢".into()), (3, 1, "b".into())]);
    }
}
