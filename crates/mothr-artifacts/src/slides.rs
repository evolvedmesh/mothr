//! The slide format (see `mothr_core::slides`) as blocks, for rendering and export.

use crate::md::{self, Block};

#[derive(Debug, Clone, PartialEq)]
pub struct Slide {
    /// The slide's Markdown, without notes.
    pub markdown: String,
    pub blocks: Vec<Block>,
    pub notes: String,
}

impl Slide {
    /// The text of the first heading, if any.
    pub fn title(&self) -> Option<String> {
        self.blocks.iter().find_map(|b| match b {
            Block::Heading(_, s) => Some(md::plain(s)),
            _ => None,
        })
    }

    /// A cover: one big heading and at most one line under it.
    pub fn is_title_slide(&self) -> bool {
        matches!(self.blocks.first(), Some(Block::Heading(1, _))) && self.blocks.len() <= 2 && self.blocks.iter().skip(1).all(|b| matches!(b, Block::Para(_) | Block::Heading(..)))
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Deck {
    pub title: String,
    pub slides: Vec<Slide>,
}

/// Read a deck from its Markdown text.
pub fn parse_deck(text: &str) -> Deck {
    let (front, parts) = mothr_core::split_deck(text);
    let slides: Vec<Slide> = parts.into_iter().map(|p| Slide { blocks: md::parse(&p.markdown), markdown: p.markdown, notes: p.notes }).collect();
    let title = front.or_else(|| slides.first().and_then(|s| s.title())).unwrap_or_else(|| "Slides".into());
    Deck { title, slides }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decks_get_titles_and_covers() {
        let d = parse_deck("# One\nhello\n\n---\n\n## Two\n- a\n");
        assert_eq!((d.title.as_str(), d.slides.len()), ("One", 2));
        assert!(d.slides[0].is_title_slide());
        assert!(!d.slides[1].is_title_slide());
        let d = parse_deck("---\ntitle: Q3\n---\n# Cover\n");
        assert_eq!(d.title, "Q3");
    }
}
