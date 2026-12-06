//! A small PDF writer and the page layout for documents and slides: text in the app's own fonts
//! (Geist, embedded), headings, lists, code, quotes, tables and rules.
//!
//! Pictures are shown as their alt text; characters the fonts lack (CJK, emoji) print as
//! missing glyphs. Chromium, when installed, prints HTML pages (see `chromium.rs`).

use crate::md::{self, Block, Span};
use crate::slides::Deck;
use flate2::{write::ZlibEncoder, Compression};
use std::collections::BTreeMap;
use std::io::Write;

const REGULAR: &[u8] = include_bytes!("../../../apps/desktop/assets/fonts/Geist-400.ttf");
const BOLD: &[u8] = include_bytes!("../../../apps/desktop/assets/fonts/Geist-700.ttf");
const MONO: &[u8] = include_bytes!("../../../apps/desktop/assets/fonts/GeistMono-400.ttf");

type Rgb = (f32, f32, f32);
const TEXT: Rgb = (0.11, 0.11, 0.12);
const MUTED: Rgb = (0.42, 0.42, 0.46);
const LINK: Rgb = (0.30, 0.22, 0.75);
const CODE_BG: Rgb = (0.955, 0.955, 0.965);
const RULE: Rgb = (0.80, 0.80, 0.83);
const ACCENT: Rgb = (0.43, 0.31, 0.88);

// ---------------------------------------------------------------- fonts

struct FontFace {
    data: &'static [u8],
    face: ttf_parser::Face<'static>,
    /// Glyph id → (character, advance in 1/1000 em) of every glyph drawn.
    used: BTreeMap<u16, (char, u16)>,
}

impl FontFace {
    fn new(data: &'static [u8]) -> Self {
        Self { data, face: ttf_parser::Face::parse(data, 0).expect("bundled font parses"), used: BTreeMap::new() }
    }

    fn per_mille(&self, v: i32) -> i32 {
        v * 1000 / i32::from(self.face.units_per_em())
    }

    /// The glyph for `c` (a stand-in for characters the font lacks) and its advance in 1/1000 em.
    fn glyph(&self, c: char) -> (u16, u16) {
        let c = match c {
            '\u{a0}' | '\t' => ' ',
            c => c,
        };
        let id = self.face.glyph_index(c).or_else(|| self.face.glyph_index('?')).unwrap_or(ttf_parser::GlyphId(0));
        let adv = self.face.glyph_hor_advance(id).unwrap_or(500);
        (id.0, self.per_mille(i32::from(adv)).clamp(0, 3000) as u16)
    }

    fn width(&self, text: &str, size: f32) -> f32 {
        text.chars().filter(|c| !c.is_control() || *c == '\t').map(|c| f32::from(self.glyph(c).1)).sum::<f32>() * size / 1000.0
    }

    /// `text` as the hex glyph string a content stream shows, noting the glyphs for the font file.
    fn encode(&mut self, text: &str) -> String {
        let mut hex = String::new();
        for c in text.chars().filter(|c| !c.is_control() || *c == '\t') {
            let (id, adv) = self.glyph(c);
            self.used.entry(id).or_insert((c, adv));
            hex.push_str(&format!("{id:04X}"));
        }
        hex
    }
}

// ---------------------------------------------------------------- drawing

#[derive(Debug, Clone)]
enum Op {
    Text { font: usize, size: f32, x: f32, y: f32, text: String, color: Rgb, italic: bool },
    Rect { x: f32, y: f32, w: f32, h: f32, color: Rgb },
    Line { x1: f32, y1: f32, x2: f32, y2: f32, width: f32, color: Rgb },
}

impl Op {
    fn shifted(mut self, dx: f32, dy: f32) -> Op {
        match &mut self {
            Op::Text { x, y, .. } => (*x, *y) = (*x + dx, *y + dy),
            Op::Rect { x, y, .. } => (*x, *y) = (*x + dx, *y + dy),
            Op::Line { x1, y1, x2, y2, .. } => (*x1, *y1, *x2, *y2) = (*x1 + dx, *y1 + dy, *x2 + dx, *y2 + dy),
        }
        self
    }
}

struct Page {
    w: f32,
    h: f32,
    ops: Vec<Op>,
}

struct Writer {
    fonts: [FontFace; 3],
    pages: Vec<Page>,
    title: String,
}

fn color_ops(c: Rgb, stroke: bool) -> String {
    format!("{:.3} {:.3} {:.3} {}\n", c.0, c.1, c.2, if stroke { "RG" } else { "rg" })
}

impl Writer {
    fn new(title: &str) -> Self {
        Self { fonts: [FontFace::new(REGULAR), FontFace::new(BOLD), FontFace::new(MONO)], pages: vec![], title: title.into() }
    }

    fn content(&mut self, page: usize) -> String {
        let (h, ops) = (self.pages[page].h, std::mem::take(&mut self.pages[page].ops));
        let mut s = String::new();
        for op in &ops {
            match op {
                Op::Rect { x, y, w, h: rh, color } => {
                    s.push_str(&color_ops(*color, false));
                    s.push_str(&format!("{x:.2} {:.2} {w:.2} {rh:.2} re f\n", h - y - rh));
                }
                Op::Line { x1, y1, x2, y2, width, color } => {
                    s.push_str(&color_ops(*color, true));
                    s.push_str(&format!("{width:.2} w {x1:.2} {:.2} m {x2:.2} {:.2} l S\n", h - y1, h - y2));
                }
                Op::Text { font, size, x, y, text, color, italic } => {
                    let hex = self.fonts[*font].encode(text);
                    s.push_str(&color_ops(*color, false));
                    let shear = if *italic { 0.2 } else { 0.0 };
                    s.push_str(&format!("BT /F{font} {size:.2} Tf 1 0 {shear} 1 {x:.2} {:.2} Tm <{hex}> Tj ET\n", h - y));
                }
            }
        }
        s
    }

    fn finish(mut self) -> Vec<u8> {
        let streams: Vec<String> = (0..self.pages.len()).map(|i| self.content(i)).collect();
        let mut out = PdfOut::new();
        let catalog = out.reserve();
        let pages_id = out.reserve();
        let info = out.reserve();
        // Fonts: Type0 wrapper → CID font → descriptor → file, plus a ToUnicode map.
        let mut font_ids = vec![];
        for f in &self.fonts {
            let (wrapper, cid, desc, file, uni) = (out.reserve(), out.reserve(), out.reserve(), out.reserve(), out.reserve());
            let cff = f.data.starts_with(b"OTTO");
            let base = if cff { "Geist" } else { "GeistMono" };
            let name = format!("MOTHRA+{base}{}", font_ids.len());
            out.set(wrapper, format!("<< /Type /Font /Subtype /Type0 /BaseFont /{name} /Encoding /Identity-H /DescendantFonts [{cid} 0 R] /ToUnicode {uni} 0 R >>"));
            let mut w = String::from("[");
            for (id, (_, adv)) in &f.used {
                w.push_str(&format!("{id} [{adv}] "));
            }
            w.push(']');
            out.set(
                cid,
                format!(
                    "<< /Type /Font /Subtype /{} /BaseFont /{name} /CIDSystemInfo << /Registry (Adobe) /Ordering (Identity) /Supplement 0 >> /FontDescriptor {desc} 0 R /DW 600 /W {w} {} >>",
                    if cff { "CIDFontType0" } else { "CIDFontType2" },
                    if cff { "" } else { "/CIDToGIDMap /Identity" }
                ),
            );
            let bb = f.face.global_bounding_box();
            out.set(
                desc,
                format!(
                    "<< /Type /FontDescriptor /FontName /{name} /Flags 4 /FontBBox [{} {} {} {}] /ItalicAngle 0 /Ascent {} /Descent {} /CapHeight {} /StemV 80 /{} {file} 0 R >>",
                    f.per_mille(i32::from(bb.x_min)),
                    f.per_mille(i32::from(bb.y_min)),
                    f.per_mille(i32::from(bb.x_max)),
                    f.per_mille(i32::from(bb.y_max)),
                    f.per_mille(i32::from(f.face.ascender())),
                    f.per_mille(i32::from(f.face.descender())),
                    f.per_mille(i32::from(f.face.capital_height().unwrap_or(700))),
                    if cff { "FontFile3" } else { "FontFile2" },
                ),
            );
            let extra = if cff { " /Subtype /OpenType".to_string() } else { format!(" /Length1 {}", f.data.len()) };
            out.set_stream(file, &extra, f.data);
            let mut cmap = String::from("/CIDInit /ProcSet findresource begin 12 dict begin begincmap /CMapName /Adobe-Identity-UCS def /CMapType 2 def 1 begincodespacerange <0000> <FFFF> endcodespacerange\n");
            let entries: Vec<_> = f.used.iter().collect();
            for chunk in entries.chunks(100) {
                cmap.push_str(&format!("{} beginbfchar\n", chunk.len()));
                for (id, (c, _)) in chunk {
                    let mut units = [0u16; 2];
                    let hex: String = c.encode_utf16(&mut units).iter().map(|u| format!("{u:04X}")).collect();
                    cmap.push_str(&format!("<{id:04X}> <{hex}>\n"));
                }
                cmap.push_str("endbfchar\n");
            }
            cmap.push_str("endcmap CMapName currentdict /CMap defineresource pop end end\n");
            out.set_stream(uni, "", cmap.as_bytes());
            font_ids.push(wrapper);
        }
        let font_res: String = font_ids.iter().enumerate().map(|(i, id)| format!("/F{i} {id} 0 R ")).collect();
        let mut kids = String::new();
        for (page, stream) in self.pages.iter().zip(&streams) {
            let (pid, cid) = (out.reserve(), out.reserve());
            out.set_stream(cid, "", stream.as_bytes());
            out.set(
                pid,
                format!("<< /Type /Page /Parent {pages_id} 0 R /MediaBox [0 0 {:.2} {:.2}] /Resources << /Font << {font_res}>> >> /Contents {cid} 0 R >>", page.w, page.h),
            );
            kids.push_str(&format!("{pid} 0 R "));
        }
        out.set(pages_id, format!("<< /Type /Pages /Kids [{kids}] /Count {} >>", self.pages.len()));
        out.set(catalog, format!("<< /Type /Catalog /Pages {pages_id} 0 R >>"));
        out.set(info, format!("<< /Title <{}> /Producer (Mothr) >>", utf16_hex(&self.title)));
        out.finish(catalog, info)
    }
}

fn utf16_hex(s: &str) -> String {
    let mut h = String::from("FEFF");
    for u in s.encode_utf16() {
        h.push_str(&format!("{u:04X}"));
    }
    h
}

/// Numbered objects written to a PDF file.
struct PdfOut {
    objs: Vec<Vec<u8>>,
}

impl PdfOut {
    fn new() -> Self {
        Self { objs: vec![] }
    }
    fn reserve(&mut self) -> usize {
        self.objs.push(vec![]);
        self.objs.len()
    }
    fn set(&mut self, id: usize, body: String) {
        self.objs[id - 1] = body.into_bytes();
    }
    fn set_stream(&mut self, id: usize, dict_extra: &str, data: &[u8]) {
        let mut z = ZlibEncoder::new(Vec::new(), Compression::default());
        let _ = z.write_all(data);
        let packed = z.finish().unwrap_or_default();
        let mut o = format!("<< /Filter /FlateDecode /Length {}{dict_extra} >>\nstream\n", packed.len()).into_bytes();
        o.extend_from_slice(&packed);
        o.extend_from_slice(b"\nendstream");
        self.objs[id - 1] = o;
    }
    fn finish(self, root: usize, info: usize) -> Vec<u8> {
        let mut out = b"%PDF-1.6\n%\xE2\xE3\xCF\xD3\n".to_vec();
        let mut offsets = vec![];
        for (i, o) in self.objs.iter().enumerate() {
            offsets.push(out.len());
            out.extend_from_slice(format!("{} 0 obj\n", i + 1).as_bytes());
            out.extend_from_slice(o);
            out.extend_from_slice(b"\nendobj\n");
        }
        let xref = out.len();
        out.extend_from_slice(format!("xref\n0 {}\n0000000000 65535 f \n", self.objs.len() + 1).as_bytes());
        for off in offsets {
            out.extend_from_slice(format!("{off:010} 00000 n \n").as_bytes());
        }
        out.extend_from_slice(format!("trailer\n<< /Size {} /Root {root} 0 R /Info {info} 0 R >>\nstartxref\n{xref}\n%%EOF\n", self.objs.len() + 1).as_bytes());
        out
    }
}

// ---------------------------------------------------------------- layout

/// Sizes of a page design, in points.
struct Design {
    page: (f32, f32),
    margin: (f32, f32, f32, f32), // top, right, bottom, left
    body: f32,
    mono: f32,
    heads: [f32; 6],
    leading: f32,
    gap: f32,
}

impl Design {
    fn document() -> Self {
        Self { page: (595.0, 842.0), margin: (64.0, 60.0, 64.0, 60.0), body: 10.5, mono: 9.0, heads: [24.0, 18.5, 15.0, 12.5, 11.0, 10.5], leading: 1.5, gap: 8.0 }
    }

    fn slide(scale: f32) -> Self {
        let s = scale;
        Self { page: (960.0, 540.0), margin: (52.0, 70.0, 44.0, 70.0), body: 27.0 * s, mono: 20.0 * s, heads: [46.0 * s, 38.0 * s, 31.0 * s, 28.0 * s, 27.0 * s, 27.0 * s], leading: 1.4, gap: 12.0 * s }
    }

    fn content_width(&self) -> f32 {
        self.page.0 - self.margin.1 - self.margin.3
    }
}

/// One unit of vertical flow: it is never split across pages.
struct Item {
    h: f32,
    ops: Vec<Op>,
    /// Stays on the page of the item after it (a heading).
    keep: bool,
}

#[derive(Clone, Copy)]
struct Style {
    font: usize,
    size: f32,
    italic: bool,
    color: Rgb,
    underline: bool,
    strike: bool,
}

struct Ctx<'a> {
    d: &'a Design,
    center: bool,
}

/// Words of `spans` set into lines no wider than `width`.
#[allow(clippy::too_many_arguments)]
fn flow(ctx: &Ctx, fonts: &[FontFace; 3], spans: &[Span], size: f32, bold: bool, color: Rgb, x0: f32, width: f32) -> Vec<Item> {
    #[derive(Clone)]
    struct Run {
        style: Style,
        text: String,
        x: f32,
    }
    let lh = size * ctx.d.leading;
    let mut lines: Vec<Vec<Run>> = vec![vec![]];
    let mut x = 0.0f32;
    let mut pending_space: Option<(Style, f32)> = None;
    let push = |lines: &mut Vec<Vec<Run>>, style: Style, text: &str, x: f32| {
        let line = lines.last_mut().expect("a line");
        match line.last_mut() {
            Some(r) if same(&r.style, &style) && (r.x + fonts[r.style.font].width(&r.text, r.style.size) - x).abs() < 0.01 => r.text.push_str(text),
            _ => line.push(Run { style, text: text.into(), x }),
        }
    };
    for sp in spans {
        let (font, fsize) = if sp.code { (2, size * 0.9) } else if bold || sp.bold { (1, size) } else { (0, size) };
        let style = Style { font, size: fsize, italic: sp.italic, color: if sp.link.is_some() { LINK } else if sp.code { (0.35, 0.18, 0.55) } else { color }, underline: sp.link.is_some(), strike: sp.strike };
        let text = if sp.image.is_some() { format!("[image: {}]", sp.text) } else { sp.text.clone() };
        let style = if sp.image.is_some() { Style { italic: true, color: MUTED, ..style } } else { style };
        let f = &fonts[font];
        let mut word = String::new();
        let flush = |word: &mut String, lines: &mut Vec<Vec<Run>>, x: &mut f32, pending: &mut Option<(Style, f32)>| {
            if word.is_empty() {
                return;
            }
            let mut w = f.width(word, fsize);
            let space = pending.take().map_or(0.0, |(_, sw)| if *x > 0.0 { sw } else { 0.0 });
            if *x > 0.0 && *x + space + w > width {
                lines.push(vec![]);
                *x = 0.0;
            } else if space > 0.0 {
                *x += space;
            }
            // A word wider than the line breaks where it must.
            while w > width {
                let mut cut = String::new();
                for c in word.chars() {
                    if f.width(&format!("{cut}{c}"), fsize) > width - *x && !cut.is_empty() {
                        break;
                    }
                    cut.push(c);
                }
                push(lines, style, &cut, *x);
                lines.push(vec![]);
                *x = 0.0;
                *word = word[cut.len()..].to_string();
                w = f.width(word, fsize);
            }
            push(lines, style, word, *x);
            *x += w;
            word.clear();
        };
        for c in text.chars() {
            if c == '\n' {
                flush(&mut word, &mut lines, &mut x, &mut pending_space);
                lines.push(vec![]);
                x = 0.0;
                pending_space = None;
            } else if c == ' ' || c == '\t' {
                flush(&mut word, &mut lines, &mut x, &mut pending_space);
                pending_space = Some((style, f.width(" ", fsize)));
            } else {
                word.push(c);
            }
        }
        flush(&mut word, &mut lines, &mut x, &mut pending_space);
    }
    // Spaces between runs of different style were advanced in `x` but belong in the text: runs
    // keep their own x, so nothing more is needed.
    let n = lines.len();
    lines
        .into_iter()
        .enumerate()
        .map(|(i, runs)| {
            let end = runs.last().map_or(0.0, |r| r.x + fonts[r.style.font].width(&r.text, r.style.size));
            let shift = if ctx.center { ((width - end) / 2.0).max(0.0) } else { 0.0 };
            let base = lh * 0.5 + size * 0.34;
            let mut ops = vec![];
            for r in runs {
                let (rx, tw) = (x0 + shift + r.x, fonts[r.style.font].width(&r.text, r.style.size));
                if r.style.font == 2 {
                    ops.push(Op::Rect { x: rx - 1.0, y: base - r.style.size * 0.9, w: tw + 2.0, h: r.style.size * 1.2, color: CODE_BG });
                }
                ops.push(Op::Text { font: r.style.font, size: r.style.size, x: rx, y: base, text: r.text.clone(), color: r.style.color, italic: r.style.italic });
                if r.style.underline {
                    ops.push(Op::Line { x1: rx, y1: base + 1.6, x2: rx + tw, y2: base + 1.6, width: 0.5, color: r.style.color });
                }
                if r.style.strike {
                    ops.push(Op::Line { x1: rx, y1: base - r.style.size * 0.3, x2: rx + tw, y2: base - r.style.size * 0.3, width: 0.6, color: r.style.color });
                }
            }
            Item { h: lh + if i + 1 == n { ctx.d.gap } else { 0.0 }, ops, keep: false }
        })
        .collect()
}

fn same(a: &Style, b: &Style) -> bool {
    a.font == b.font && a.size == b.size && a.italic == b.italic && a.color == b.color && a.underline == b.underline && a.strike == b.strike
}

fn layout(ctx: &Ctx, fonts: &[FontFace; 3], blocks: &[Block], color: Rgb, x0: f32, width: f32, out: &mut Vec<Item>) {
    let d = ctx.d;
    for block in blocks {
        match block {
            Block::Para(spans) => out.extend(flow(ctx, fonts, spans, d.body, false, color, x0, width)),
            Block::Image { alt, .. } => {
                let span = Span { text: alt.clone(), image: Some(String::new()), ..Default::default() };
                out.extend(flow(ctx, fonts, &[span], d.body, false, color, x0, width));
            }
            Block::Heading(level, spans) => {
                let size = d.heads[usize::from(*level).clamp(1, 6) - 1];
                let before = if out.is_empty() { 0.0 } else { size * 0.7 };
                out.push(Item { h: before, ops: vec![], keep: true });
                let mut lines = flow(ctx, fonts, spans, size, true, color, x0, width);
                for l in &mut lines {
                    l.keep = true;
                    l.h -= d.gap * 0.4;
                }
                out.extend(lines);
            }
            Block::Rule => out.push(Item { h: 18.0, ops: vec![Op::Line { x1: x0, y1: 8.0, x2: x0 + width, y2: 8.0, width: 0.8, color: RULE }], keep: false }),
            Block::Quote(inner) => {
                let mut items = vec![];
                layout(ctx, fonts, inner, MUTED, x0 + 16.0, width - 16.0, &mut items);
                for mut it in items {
                    it.ops.push(Op::Rect { x: x0 + 2.0, y: 0.0, w: 2.5, h: it.h, color: RULE });
                    out.push(it);
                }
            }
            Block::List { ordered, start, items } => {
                let indent = d.body * if *ordered { 2.1 } else { 1.5 };
                for (n, item) in items.iter().enumerate() {
                    let mut sub = vec![];
                    layout(ctx, fonts, item, color, x0 + indent, width - indent, &mut sub);
                    let mark = if *ordered { format!("{}.", start + n as u64) } else { "\u{2022}".to_string() };
                    if let Some(first) = sub.first_mut() {
                        let lh = d.body * d.leading;
                        let mw = fonts[0].width(&mark, d.body);
                        first.ops.push(Op::Text { font: 0, size: d.body, x: x0 + indent - mw - d.body * 0.45, y: lh * 0.5 + d.body * 0.34, text: mark, color: MUTED, italic: false });
                    }
                    // Items of a list sit closer than paragraphs.
                    if let Some(last) = sub.last_mut() {
                        last.h = (last.h - d.gap * 0.6).max(0.0);
                    }
                    out.extend(sub);
                }
                if let Some(last) = out.last_mut() {
                    last.h += d.gap * 0.6;
                }
            }
            Block::Code { text, .. } => {
                let size = d.mono;
                let lh = size * 1.35;
                let pad = size * 0.6;
                let inner = width - pad * 2.0;
                let mut lines: Vec<String> = vec![];
                for raw in text.lines() {
                    let mut cur = String::new();
                    for c in raw.replace('\t', "    ").chars() {
                        if fonts[2].width(&format!("{cur}{c}"), size) > inner && !cur.is_empty() {
                            lines.push(std::mem::take(&mut cur));
                        }
                        cur.push(c);
                    }
                    lines.push(cur);
                }
                let n = lines.len();
                for (i, l) in lines.into_iter().enumerate() {
                    let top = if i == 0 { pad } else { 0.0 };
                    let bottom = if i + 1 == n { pad } else { 0.0 };
                    let h = top + lh + bottom;
                    let mut ops = vec![Op::Rect { x: x0, y: 0.0, w: width, h, color: CODE_BG }];
                    ops.push(Op::Text { font: 2, size, x: x0 + pad, y: top + lh * 0.5 + size * 0.34, text: l, color: TEXT, italic: false });
                    out.push(Item { h: h + if i + 1 == n { d.gap } else { 0.0 }, ops, keep: false });
                }
            }
            Block::Table { head, rows } => layout_table(ctx, fonts, head, rows, color, x0, width, out),
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn layout_table(ctx: &Ctx, fonts: &[FontFace; 3], head: &[Vec<Span>], rows: &[Vec<Vec<Span>>], color: Rgb, x0: f32, width: f32, out: &mut Vec<Item>) {
    let d = ctx.d;
    let cols = head.len().max(rows.iter().map(Vec::len).max().unwrap_or(0));
    if cols == 0 {
        return;
    }
    let weight = |c: usize| -> f32 {
        let longest = std::iter::once(head).chain(rows.iter().map(|r| r.as_slice())).filter_map(|r| r.get(c)).map(|cell| md::plain(cell).chars().count()).max().unwrap_or(1);
        (longest as f32).clamp(4.0, 40.0)
    };
    let total: f32 = (0..cols).map(weight).sum();
    let widths: Vec<f32> = (0..cols).map(|c| width * weight(c) / total).collect();
    let pad = d.body * 0.45;
    let mut all: Vec<(&[Vec<Span>], bool)> = vec![(head, true)];
    all.extend(rows.iter().map(|r| (r.as_slice(), false)));
    for (cells, is_head) in all {
        if cells.is_empty() {
            continue;
        }
        let flat = Ctx { d, center: false };
        let laid: Vec<Vec<Item>> = (0..cols)
            .map(|c| match cells.get(c) {
                Some(cell) => {
                    let mut ls = flow(&flat, fonts, cell, d.body * 0.95, is_head, color, 0.0, widths[c] - pad * 2.0);
                    if let Some(l) = ls.last_mut() {
                        l.h -= d.gap;
                    }
                    ls
                }
                None => vec![],
            })
            .collect();
        let inner_h = laid.iter().map(|ls| ls.iter().map(|l| l.h).sum::<f32>()).fold(d.body * d.leading, f32::max);
        let h = inner_h + pad * 2.0;
        let mut ops = vec![];
        if is_head {
            ops.push(Op::Rect { x: x0, y: 0.0, w: width, h, color: CODE_BG });
        }
        let mut cx = x0;
        for (c, ls) in laid.into_iter().enumerate() {
            let mut y = pad;
            for l in ls {
                ops.extend(l.ops.into_iter().map(|o| o.shifted(cx + pad, y)));
                y += l.h;
            }
            cx += widths[c];
            ops.push(Op::Line { x1: cx, y1: 0.0, x2: cx, y2: h, width: 0.5, color: RULE });
        }
        ops.push(Op::Line { x1: x0, y1: 0.0, x2: x0, y2: h, width: 0.5, color: RULE });
        ops.push(Op::Line { x1: x0, y1: h, x2: x0 + width, y2: h, width: 0.5, color: RULE });
        ops.push(Op::Line { x1: x0, y1: 0.0, x2: x0 + width, y2: 0.0, width: 0.5, color: RULE });
        out.push(Item { h, ops, keep: false });
    }
    if let Some(last) = out.last_mut() {
        last.h += d.gap;
    }
}

// ---------------------------------------------------------------- pages

/// A Markdown document on A4 pages with page numbers.
pub fn document(markdown: &str, title: &str) -> Vec<u8> {
    let mut w = Writer::new(title);
    let d = Design::document();
    let blocks = md::parse(markdown);
    let mut items = vec![];
    layout(&Ctx { d: &d, center: false }, &w.fonts, &blocks, TEXT, 0.0, d.content_width(), &mut items);
    let (top, bottom) = (d.margin.0, d.page.1 - d.margin.2);
    let mut page = Page { w: d.page.0, h: d.page.1, ops: vec![] };
    let mut y = top;
    let mut i = 0;
    while i < items.len() {
        let it = &items[i];
        // A heading brings the line after it along.
        let need = it.h + if it.keep { items.get(i + 1).map_or(0.0, |n| n.h) } else { 0.0 };
        if y + need > bottom && y > top {
            w.pages.push(std::mem::replace(&mut page, Page { w: d.page.0, h: d.page.1, ops: vec![] }));
            y = top;
        }
        let it = &items[i];
        if !(y == top && it.ops.is_empty()) {
            page.ops.extend(it.ops.iter().cloned().map(|o| o.shifted(d.margin.3, y)));
            y += it.h;
        }
        i += 1;
    }
    w.pages.push(page);
    let n = w.pages.len();
    for (i, p) in w.pages.iter_mut().enumerate() {
        let label = format!("{} / {n}", i + 1);
        let tw = w.fonts[0].width(&label, 8.0);
        p.ops.push(Op::Text { font: 0, size: 8.0, x: (p.w - tw) / 2.0, y: p.h - 30.0, text: label, color: MUTED, italic: false });
    }
    w.finish()
}

/// A deck as landscape 16:9 pages, one per slide; a slide too full for its page is shrunk.
pub fn deck(deck: &Deck) -> Vec<u8> {
    let mut w = Writer::new(&deck.title);
    let n = deck.slides.len().max(1);
    for (i, slide) in deck.slides.iter().enumerate() {
        let cover = slide.is_title_slide();
        let mut chosen = None;
        for scale in [1.0, 0.88, 0.76, 0.66, 0.56, 0.48] {
            let mut d = Design::slide(scale);
            if cover {
                d.heads[0] = 60.0 * scale;
                d.body = 30.0 * scale;
            }
            let mut items = vec![];
            layout(&Ctx { d: &d, center: cover }, &w.fonts, &slide.blocks, TEXT, 0.0, d.content_width(), &mut items);
            let total: f32 = items.iter().map(|it| it.h).sum();
            let avail = d.page.1 - d.margin.0 - d.margin.2;
            chosen = Some((d, items, total, avail));
            if total <= avail {
                break;
            }
        }
        let Some((d, items, total, avail)) = chosen else { continue };
        let mut page = Page { w: d.page.0, h: d.page.1, ops: vec![Op::Rect { x: 0.0, y: 0.0, w: d.page.0, h: 6.0, color: ACCENT }] };
        let mut y = d.margin.0 + if cover { ((avail - total) / 2.0).max(0.0) } else { 0.0 };
        for it in items {
            page.ops.extend(it.ops.into_iter().map(|o| o.shifted(d.margin.3, y)));
            y += it.h;
        }
        let label = format!("{} / {n}", i + 1);
        let tw = w.fonts[0].width(&label, 10.0);
        page.ops.push(Op::Text { font: 0, size: 10.0, x: d.page.0 - d.margin.1 + 20.0 - tw, y: d.page.1 - 20.0, text: label, color: MUTED, italic: false });
        w.pages.push(page);
    }
    if w.pages.is_empty() {
        w.pages.push(Page { w: 960.0, h: 540.0, ops: vec![] });
    }
    w.finish()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pages(pdf: &[u8]) -> usize {
        String::from_utf8_lossy(pdf).matches("/Type /Page /Parent").count()
    }

    #[test]
    fn a_short_document_is_one_valid_page() {
        let pdf = document("# Title\n\nSome **bold** text with a [link](https://x.y).\n\n- one\n- two\n\n```\ncode\n```\n\n| A | B |\n|---|---|\n| 1 | 2 |\n", "Title");
        assert!(pdf.starts_with(b"%PDF-1.6"));
        assert!(pdf.ends_with(b"%%EOF\n"));
        assert_eq!(pages(&pdf), 1);
    }

    #[test]
    fn long_documents_break_into_pages() {
        let md: String = (0..120).map(|i| format!("## Part {i}\n\nA paragraph of words that goes on for a while so that the page fills up and the next one begins. {}\n\n", "More text. ".repeat(20))).collect();
        assert!(pages(&document(&md, "Long")) > 3);
    }

    #[test]
    fn decks_have_a_landscape_page_per_slide() {
        let d = crate::slides::parse_deck("# Cover\nsub\n---\n## One\n- a\n- b\n---\n## Two\ntext\n");
        let pdf = deck(&d);
        assert_eq!(pages(&pdf), 3);
        assert!(String::from_utf8_lossy(&pdf).contains("/MediaBox [0 0 960.00 540.00]"));
    }

    #[test]
    fn a_crowded_slide_still_fits_one_page() {
        let bullets: String = (0..30).map(|i| format!("- item number {i} with some more words in it\n")).collect();
        let d = crate::slides::parse_deck(&format!("## Many\n{bullets}"));
        assert_eq!(pages(&deck(&d)), 1);
    }
}
