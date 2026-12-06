//! The slide format's text side: where one slide ends and the next begins, front matter and
//! speaker notes. Rendering and export live in `mothr-artifacts`; the phone uses this to page.
//!
//! ```text
//! ---
//! title: Quarterly review      (optional front matter; only `title` is used)
//! ---
//! # Quarterly review
//! A subtitle line
//!
//! ---
//!
//! ## Highlights
//! - Revenue up 12%
//! - Churn down
//!
//! <!-- Speaker notes live in HTML comments. -->
//! ```
//!
//! A line holding only `---` outside a code fence starts the next slide. The first heading of a
//! slide is its title. A leading front matter block is optional, so a file that starts with a
//! `---` separator works too.

/// Split off a leading `---` front matter block: its lines and the rest of the text.
fn front_matter(text: &str) -> (Vec<&str>, &str) {
    let t = text.trim_start_matches('\u{feff}');
    let Some(rest) = t.strip_prefix("---\n").or_else(|| t.strip_prefix("---\r\n")) else { return (vec![], t) };
    let mut lines = vec![];
    let mut used = 0;
    for l in rest.split_inclusive('\n') {
        used += l.len();
        if l.trim_end() == "---" {
            // Front matter is `key: value` lines; anything else means the `---` was a separator.
            if lines.iter().all(|l: &&str| l.trim().is_empty() || l.contains(':')) && !lines.is_empty() {
                return (lines, &rest[used..]);
            }
            return (vec![], t);
        }
        lines.push(l.trim_end());
    }
    (vec![], t)
}

/// Cut `text` into slides at lines holding only `---`, outside code fences.
fn split(text: &str) -> Vec<String> {
    let mut out = vec![String::new()];
    let mut fence: Option<String> = None;
    for line in text.lines() {
        let t = line.trim_start();
        let marker = if t.starts_with("```") { Some("```") } else if t.starts_with("~~~") { Some("~~~") } else { None };
        match (&fence, marker) {
            (None, Some(m)) => fence = Some(m.to_string()),
            (Some(open), Some(m)) if open == m => fence = None,
            _ => {}
        }
        if fence.is_none() && marker.is_none() && line.trim_end() == "---" {
            out.push(String::new());
            continue;
        }
        let cur = out.last_mut().expect("at least one slide");
        cur.push_str(line);
        cur.push('\n');
    }
    out
}

/// Pull `<!-- … -->` comments out of a slide: the slide without them, and their text.
fn take_notes(text: &str) -> (String, String) {
    let (mut body, mut notes) = (String::new(), String::new());
    let (mut fenced, mut in_comment) = (false, false);
    for line in text.split_inclusive('\n') {
        let t = line.trim_start();
        if !in_comment && (t.starts_with("```") || t.starts_with("~~~")) {
            fenced = !fenced;
        }
        if fenced {
            body.push_str(line);
            continue;
        }
        let mut rest = line;
        while !rest.is_empty() {
            if in_comment {
                match rest.find("-->") {
                    Some(end) => {
                        notes.push_str(&rest[..end]);
                        rest = &rest[end + 3..];
                        in_comment = false;
                    }
                    None => {
                        notes.push_str(rest);
                        rest = "";
                    }
                }
            } else {
                match rest.find("<!--") {
                    Some(start) => {
                        body.push_str(&rest[..start]);
                        if !notes.is_empty() && !notes.ends_with('\n') {
                            notes.push('\n');
                        }
                        rest = &rest[start + 4..];
                        in_comment = true;
                    }
                    None => {
                        body.push_str(rest);
                        rest = "";
                    }
                }
            }
        }
    }
    (body, notes.trim().to_string())
}


/// One slide's Markdown (comments removed) and its speaker notes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SlideText {
    pub markdown: String,
    pub notes: String,
}

/// A deck's title from its front matter, if it has one, and its slides; empty ones are dropped.
pub fn split_deck(text: &str) -> (Option<String>, Vec<SlideText>) {
    let (front, body) = front_matter(text);
    let slides = split(body)
        .into_iter()
        .filter_map(|part| {
            let (markdown, notes) = take_notes(&part);
            let markdown = markdown.trim().to_string();
            (!markdown.is_empty()).then_some(SlideText { markdown, notes })
        })
        .collect();
    let title = front
        .iter()
        .find_map(|l| l.strip_prefix("title:"))
        .map(|t| t.trim().trim_matches(['"', '\'']).to_string())
        .filter(|t| !t.is_empty());
    (title, slides)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_on_separator_lines_outside_code() {
        let (title, slides) = split_deck("# One\nhello\n\n---\n\n## Two\n```\n---\nnot a split\n```\n---\n## Three\n<!-- say hi -->\n- a\n");
        assert_eq!((title, slides.len()), (None, 3));
        assert!(slides[1].markdown.contains("not a split"));
        assert_eq!(slides[2].notes, "say hi");
        assert!(!slides[2].markdown.contains("say hi"));
    }

    #[test]
    fn front_matter_gives_the_title_and_a_leading_separator_is_fine() {
        let (title, slides) = split_deck("---\ntitle: \"Q3 review\"\nmarp: true\n---\n# Cover\n---\n# Next\n");
        assert_eq!((title.as_deref(), slides.len()), (Some("Q3 review"), 2));
        // Not front matter: a deck that starts with a separator.
        assert_eq!(split_deck("---\n# A\n---\n# B\n").1.len(), 2);
        // Empty slides are dropped.
        assert_eq!(split_deck("# A\n---\n\n---\n# B").1.len(), 2);
    }
}
