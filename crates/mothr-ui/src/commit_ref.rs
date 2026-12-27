//! Commits dragged from the git graph into a message: the card they show as (while dragged, in
//! the composer and in the sent message), and how they travel in the message's text.
//!
//! In the text a reference is a short block the agent can act on (full hash, so it can `git
//! show` it), which the transcript turns back into cards:
//!
//! ```text
//! Commits referenced (in /home/me/projects/app):
//! - 1f3e…(40 hex) Fix the login redirect — Ann, Dec 03, 2026
//! ```

use super::kit::*;
use super::tokens::{self, sz};
use gpui_kit::component::h_flex;
use gpui_kit::*;
use std::path::PathBuf;

const HEADER: &str = "Commits referenced (in ";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommitRef {
    pub repo: PathBuf,
    pub hash: String,
    pub subject: String,
    pub author: String,
    /// "Dec 03, 2026".
    pub date: String,
}

impl CommitRef {
    pub fn short(&self) -> &str {
        &self.hash[..self.hash.len().min(7)]
    }
}

impl From<CommitRef> for mothr_core::DraftCommit {
    fn from(r: CommitRef) -> Self {
        Self { repo: r.repo, hash: r.hash, subject: r.subject, author: r.author, date: r.date }
    }
}

impl From<mothr_core::DraftCommit> for CommitRef {
    fn from(r: mothr_core::DraftCommit) -> Self {
        Self { repo: r.repo, hash: r.hash, subject: r.subject, author: r.author, date: r.date }
    }
}

/// While dragged: the same card, lifted.
impl Render for CommitRef {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let pal = tokens::p(cx);
        card(self, "commit-drag", &pal).shadow(tokens::shadow_lg(&pal)).border_color(pal.brand.opacity(0.6))
    }
}

/// A commit as a small card: a commit mark, the short hash, the subject, who and when.
pub fn card(r: &CommitRef, id: impl Into<ElementId>, pal: &tokens::Palette) -> Stateful<Div> {
    let repo = r.repo.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    h_flex()
        .id(id)
        .flex_none()
        .max_w(sz(420.))
        .h(sz(34.))
        .pl(sz(4.))
        .pr(sz(10.))
        .gap(sz(8.))
        .items_center()
        .rounded(sz(tokens::radius::MD))
        .border_1()
        .border_color(pal.border_strong)
        .bg(pal.surface_hover)
        .child(
            div()
                .flex_none()
                .size(sz(26.))
                .rounded(sz(tokens::radius::SM))
                .bg(pal.brand_soft)
                .flex()
                .items_center()
                .justify_center()
                .child(icon("git-commit-horizontal").size(sz(14.)).text_color(pal.brand)),
        )
        .child(div().flex_none().font_family(tokens::FONT_MONO).text_size(sz(tokens::text::SM)).text_color(pal.brand).child(r.short().to_string()))
        .child(div().min_w_0().truncate().text_size(sz(tokens::text::SM)).text_color(pal.text).child(r.subject.clone()))
        .child(
            div()
                .flex_none()
                .text_size(sz(tokens::text::XS))
                .text_color(pal.text_faint)
                .child(format!("{repo} · {}", r.date)),
        )
        .tooltip({
            let tip = format!("{}\n{} · {} · {}", r.hash, r.subject, r.author, r.date);
            move |window, cx| gpui_kit::component::tooltip::Tooltip::new(tip.clone()).build(window, cx)
        })
}

/// `text` with the references appended as the agent reads them.
pub fn with_refs(text: &str, refs: &[CommitRef]) -> String {
    if refs.is_empty() {
        return text.to_string();
    }
    let mut out = text.trim_end().to_string();
    let mut repos: Vec<&PathBuf> = vec![];
    for r in refs {
        if !repos.contains(&&r.repo) {
            repos.push(&r.repo);
        }
    }
    for repo in repos {
        if !out.is_empty() {
            out.push_str("\n\n");
        }
        out.push_str(&format!("{HEADER}{}):", repo.display()));
        for r in refs.iter().filter(|r| &r.repo == repo) {
            out.push_str(&format!("\n- {} {} — {}, {}", r.hash, r.subject.replace('\n', " "), r.author, r.date));
        }
    }
    out
}

/// The message without its reference blocks, and the references.
pub fn split(text: &str) -> (String, Vec<CommitRef>) {
    if !text.contains(HEADER) {
        return (text.to_string(), vec![]);
    }
    let mut body: Vec<&str> = vec![];
    let mut refs = vec![];
    let mut repo: Option<PathBuf> = None;
    for line in text.lines() {
        if let Some(rest) = line.strip_prefix(HEADER).and_then(|r| r.strip_suffix("):")) {
            repo = Some(PathBuf::from(rest));
            continue;
        }
        if let (Some(dir), Some(item)) = (&repo, line.strip_prefix("- "))
            && let Some(r) = parse_item(dir, item)
        {
            refs.push(r);
            continue;
        }
        repo = None;
        body.push(line);
    }
    (body.join("\n").trim_end().to_string(), refs)
}

/// `<hash> <subject> — <author>, <date>`.
fn parse_item(repo: &std::path::Path, item: &str) -> Option<CommitRef> {
    let (hash, rest) = item.split_once(' ')?;
    if hash.len() < 7 || !hash.chars().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    let (subject, who) = rest.rsplit_once(" — ").unwrap_or((rest, ""));
    let (author, date) = who.split_once(", ").map(|(a, d)| (a.to_string(), d.to_string())).unwrap_or((who.to_string(), String::new()));
    Some(CommitRef { repo: repo.to_path_buf(), hash: hash.to_string(), subject: subject.to_string(), author, date })
}

/// A row of cards (in the composer each gets a remove button from the caller).
pub fn row() -> Div {
    h_flex().gap(sz(6.)).flex_wrap()
}

/// Whether `refs` already has this commit.
pub fn contains(refs: &[CommitRef], r: &CommitRef) -> bool {
    refs.iter().any(|x| x.hash == r.hash && x.repo == r.repo)
}

#[cfg(test)]
mod tests {
    // Not `super::*`: GPUI's own `test` attribute would shadow the standard one.
    use super::{CommitRef, split, with_refs};

    fn r(repo: &str, hash: &str, subject: &str) -> CommitRef {
        CommitRef { repo: repo.into(), hash: hash.into(), subject: subject.into(), author: "Ann Lee".into(), date: "Dec 03, 2026".into() }
    }

    #[test]
    fn references_round_trip_through_the_message() {
        let a = r("/p/app", &"a".repeat(40), "Fix the login redirect — finally");
        let b = r("/p/app", &"b".repeat(40), "Bump the parser");
        let c = r("/p/lib", &"c".repeat(40), "Tidy up");
        let text = with_refs("Why did this break?\n\nSee these:", &[a.clone(), b.clone(), c.clone()]);
        assert!(text.contains("Commits referenced (in /p/app):\n- aaaa"));
        assert!(text.contains("Commits referenced (in /p/lib):"));
        let (body, refs) = split(&text);
        assert_eq!(body, "Why did this break?\n\nSee these:");
        assert_eq!(refs, vec![a, b, c]);
        // Only references, no words.
        let (body, refs) = split(&with_refs("", &[r("/p/app", &"d".repeat(40), "x")]));
        assert!(body.is_empty() && refs.len() == 1);
        // A message that just mentions the words stays as it is.
        let plain = "Commits referenced (in a sentence) are fine\n- not a hash here";
        assert_eq!(split(plain), (plain.to_string(), vec![]));
        assert_eq!(with_refs("hi", &[]), "hi");
    }
}
