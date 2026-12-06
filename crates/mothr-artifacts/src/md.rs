//! Markdown as a small block tree that the PDF, DOCX and PPTX writers and the native slide view
//! walk, so each one doesn't parse Markdown itself.

use pulldown_cmark::{CodeBlockKind, Event, Options, Parser, Tag, TagEnd};
use std::iter::Peekable;

/// A run of text with one style.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Span {
    pub text: String,
    pub bold: bool,
    pub italic: bool,
    pub code: bool,
    pub strike: bool,
    pub link: Option<String>,
    /// An image that sits in the text: its source (the span's text is the alt text).
    pub image: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Block {
    Heading(u8, Vec<Span>),
    Para(Vec<Span>),
    List { ordered: bool, start: u64, items: Vec<Vec<Block>> },
    Code { lang: String, text: String },
    Quote(Vec<Block>),
    Table { head: Vec<Vec<Span>>, rows: Vec<Vec<Vec<Span>>> },
    Rule,
    /// A paragraph that is only a picture: its source and alt text.
    Image { src: String, alt: String },
}

pub fn options() -> Options {
    Options::ENABLE_TABLES | Options::ENABLE_STRIKETHROUGH | Options::ENABLE_TASKLISTS
}

/// The text of `spans` without styling.
pub fn plain(spans: &[Span]) -> String {
    spans.iter().map(|s| s.text.as_str()).collect()
}

/// Parse Markdown (without front matter) into blocks.
pub fn parse(md: &str) -> Vec<Block> {
    let mut it = Parser::new_ext(md, options()).peekable();
    let mut out = vec![];
    // A stray End at the top level can't happen; the loop still guards against it.
    while it.peek().is_some() {
        out.extend(read_blocks(&mut it));
        it.next();
    }
    out
}

type Events<'a> = Peekable<Parser<'a>>;

fn read_blocks(it: &mut Events) -> Vec<Block> {
    let mut out = vec![];
    while let Some(ev) = it.peek() {
        match ev {
            Event::End(_) => break,
            Event::Start(tag) => match tag.clone() {
                Tag::Paragraph => {
                    it.next();
                    let spans = read_spans(it);
                    it.next();
                    out.extend(paragraph(spans));
                }
                Tag::Heading { level, .. } => {
                    it.next();
                    let spans = read_spans(it);
                    it.next();
                    out.push(Block::Heading(level as u8, spans));
                }
                Tag::BlockQuote(_) => {
                    it.next();
                    let inner = read_blocks(it);
                    it.next();
                    out.push(Block::Quote(inner));
                }
                Tag::CodeBlock(kind) => {
                    it.next();
                    let mut text = String::new();
                    while let Some(Event::Text(t)) = it.peek() {
                        text.push_str(t);
                        it.next();
                    }
                    it.next();
                    let lang = match kind {
                        CodeBlockKind::Fenced(l) => l.split_whitespace().next().unwrap_or("").to_string(),
                        CodeBlockKind::Indented => String::new(),
                    };
                    out.push(Block::Code { lang, text: text.trim_end_matches('\n').to_string() });
                }
                Tag::List(start) => {
                    it.next();
                    let mut items = vec![];
                    while matches!(it.peek(), Some(Event::Start(Tag::Item))) {
                        it.next();
                        items.push(read_blocks(it));
                        it.next();
                    }
                    it.next();
                    out.push(Block::List { ordered: start.is_some(), start: start.unwrap_or(1), items });
                }
                Tag::Table(_) => {
                    it.next();
                    out.push(read_table(it));
                }
                Tag::Item | Tag::TableHead | Tag::TableRow | Tag::TableCell => {
                    // Only reached on malformed streams; skip the start and carry on.
                    it.next();
                }
                Tag::Emphasis | Tag::Strong | Tag::Strikethrough | Tag::Link { .. } | Tag::Image { .. } => {
                    let spans = read_spans(it);
                    out.extend(paragraph(spans));
                }
                _ => {
                    // Raw HTML, footnotes, metadata: not shown outside the HTML export.
                    it.next();
                    skip_to_end(it);
                }
            },
            Event::Rule => {
                it.next();
                out.push(Block::Rule);
            }
            Event::Text(_) | Event::Code(_) | Event::SoftBreak | Event::HardBreak | Event::TaskListMarker(_) | Event::InlineMath(_) | Event::DisplayMath(_) => {
                let spans = read_spans(it);
                out.extend(paragraph(spans));
            }
            _ => {
                it.next();
            }
        }
    }
    out
}

/// Drop events up to the End that matches a Start just consumed.
fn skip_to_end(it: &mut Events) {
    let mut depth = 1;
    for ev in it.by_ref() {
        match ev {
            Event::Start(_) => depth += 1,
            Event::End(_) => {
                depth -= 1;
                if depth == 0 {
                    break;
                }
            }
            _ => {}
        }
    }
}

fn read_table(it: &mut Events) -> Block {
    let (mut head, mut rows) = (vec![], vec![]);
    while let Some(Event::Start(tag)) = it.peek().cloned() {
        it.next();
        match tag {
            Tag::TableHead => head = read_cells(it),
            Tag::TableRow => rows.push(read_cells(it)),
            _ => skip_to_end(it),
        }
        it.next();
    }
    it.next();
    Block::Table { head, rows }
}

/// The cells of a head or row, up to (not including) its End.
fn read_cells(it: &mut Events) -> Vec<Vec<Span>> {
    let mut cells = vec![];
    while matches!(it.peek(), Some(Event::Start(Tag::TableCell))) {
        it.next();
        cells.push(read_spans(it));
        it.next();
    }
    cells
}

/// A paragraph, or a picture block if the paragraph is nothing else.
fn paragraph(spans: Vec<Span>) -> Option<Block> {
    match spans.as_slice() {
        [] => None,
        [one] if one.image.is_some() => Some(Block::Image { src: one.image.clone().unwrap_or_default(), alt: one.text.clone() }),
        _ => Some(Block::Para(spans)),
    }
}

/// Inline events up to the first one that isn't inline (left unread).
fn read_spans(it: &mut Events) -> Vec<Span> {
    let mut out: Vec<Span> = vec![];
    let (mut bold, mut italic, mut strike) = (0, 0, 0);
    let mut links: Vec<String> = vec![];
    // The alt text of an image being read: its source and the text so far.
    let mut image: Option<(String, String)> = None;
    while let Some(ev) = it.peek() {
        let ev = ev.clone();
        match ev {
            Event::Text(t) | Event::InlineMath(t) | Event::DisplayMath(t) => match &mut image {
                Some((_, alt)) => alt.push_str(&t),
                None => out.push(Span { text: t.to_string(), bold: bold > 0, italic: italic > 0, strike: strike > 0, link: links.last().cloned(), ..Default::default() }),
            },
            Event::Code(t) => match &mut image {
                Some((_, alt)) => alt.push_str(&t),
                None => out.push(Span { text: t.to_string(), bold: bold > 0, code: true, link: links.last().cloned(), ..Default::default() }),
            },
            Event::SoftBreak => match &mut image {
                Some((_, alt)) => alt.push(' '),
                None => out.push(Span { text: " ".into(), bold: bold > 0, italic: italic > 0, ..Default::default() }),
            },
            Event::HardBreak => out.push(Span { text: "\n".into(), ..Default::default() }),
            Event::TaskListMarker(done) => out.push(Span { text: if done { "[x] " } else { "[ ] " }.into(), ..Default::default() }),
            Event::Start(Tag::Strong) => bold += 1,
            Event::End(TagEnd::Strong) => bold -= 1,
            Event::Start(Tag::Emphasis) => italic += 1,
            Event::End(TagEnd::Emphasis) => italic -= 1,
            Event::Start(Tag::Strikethrough) => strike += 1,
            Event::End(TagEnd::Strikethrough) => strike -= 1,
            Event::Start(Tag::Link { dest_url, .. }) => links.push(dest_url.to_string()),
            Event::End(TagEnd::Link) => {
                links.pop();
            }
            Event::Start(Tag::Image { dest_url, .. }) => image = Some((dest_url.to_string(), String::new())),
            Event::End(TagEnd::Image) => {
                if let Some((src, alt)) = image.take() {
                    out.push(Span { text: alt, image: Some(src), ..Default::default() });
                }
            }
            _ => break,
        }
        it.next();
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_the_common_blocks() {
        let md = "# Title\n\nSome **bold** and *it* and `code` and [a link](https://x.y).\n\n- one\n- two\n  - nested\n\n1. a\n2. b\n\n> quoted\n\n```rust\nfn main() {}\n```\n\n| A | B |\n|---|---|\n| 1 | 2 |\n\n---\n\n![alt text](pic.png)\n";
        let b = parse(md);
        assert!(matches!(&b[0], Block::Heading(1, s) if plain(s) == "Title"));
        let Block::Para(p) = &b[1] else { panic!("{b:?}") };
        assert!(p.iter().any(|s| s.bold && s.text == "bold"));
        assert!(p.iter().any(|s| s.italic && s.text == "it"));
        assert!(p.iter().any(|s| s.code && s.text == "code"));
        assert!(p.iter().any(|s| s.link.as_deref() == Some("https://x.y")));
        let Block::List { ordered: false, items, .. } = &b[2] else { panic!("{b:?}") };
        assert_eq!(items.len(), 2);
        // A tight item holds its text directly, and a nested list after it.
        assert!(matches!(&items[1][0], Block::Para(_)) && matches!(&items[1][1], Block::List { .. }));
        assert!(matches!(&b[3], Block::List { ordered: true, start: 1, .. }));
        assert!(matches!(&b[4], Block::Quote(q) if q.len() == 1));
        assert!(matches!(&b[5], Block::Code { lang, text } if lang == "rust" && text == "fn main() {}"));
        assert!(matches!(&b[6], Block::Table { head, rows } if head.len() == 2 && rows.len() == 1));
        assert!(matches!(&b[7], Block::Rule));
        assert!(matches!(&b[8], Block::Image { src, alt } if src == "pic.png" && alt == "alt text"));
    }
}
