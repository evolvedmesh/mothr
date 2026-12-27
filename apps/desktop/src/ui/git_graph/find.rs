//! Finding commits: by subject, author, hash, date, branch, tag or stash.

use super::super::kit::*;
use super::super::tokens::{self, sz};
use super::rows::{day, labels};
use super::{GitGraph, text};
use gpui_kit::component::{
    Disableable as _, Selectable as _, Sizable as _,
    button::{Button, ButtonVariants as _},
    h_flex,
    input::{Input, InputEvent, InputState},
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use regex::{Regex, RegexBuilder};
use std::ops::Range;

pub struct Finder {
    input: Entity<InputState>,
    case: bool,
    regex: bool,
    /// Open the details of what is found.
    details: bool,
    pattern: Option<Regex>,
    /// It isn't a regular expression (yet).
    bad: bool,
    /// Rows with a match, from the top.
    rows: Vec<usize>,
    at: usize,
    _sub: Subscription,
}

/// What to look for, or `Err` for an expression that isn't one. Nothing to look for is `Ok(None)`.
fn pattern(query: &str, regex: bool, case: bool) -> Result<Option<Regex>, ()> {
    if query.is_empty() {
        return Ok(None);
    }
    let source = if regex { query.to_string() } else { regex::escape(query) };
    let built = RegexBuilder::new(&source).case_insensitive(!case).build().map_err(|_| ())?;
    // One that matches nothing at all matches everywhere: no use.
    if built.is_match("") { Err(()) } else { Ok(Some(built)) }
}

impl Finder {
    /// The row that is the current match.
    pub fn at_row(&self) -> Option<usize> {
        self.rows.get(self.at).copied()
    }

    pub fn ranges(&self, text: &str) -> Vec<Range<usize>> {
        self.pattern.as_ref().map(|p| p.find_iter(text).map(|m| m.range()).filter(|r| !r.is_empty()).collect()).unwrap_or_default()
    }
}

impl GitGraph {
    pub fn open_find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.find.is_none() {
            let input = cx.new(|cx| InputState::new(window, cx).placeholder("Subject, author, hash, branch…"));
            let sub = cx.subscribe(&input, |this, _, ev: &InputEvent, cx| match ev {
                InputEvent::Change => this.search(true, cx),
                InputEvent::PressEnter { shift, .. } => this.step_match(if *shift { -1 } else { 1 }, cx),
                _ => {}
            });
            self.find = Some(Finder { input, case: false, regex: false, details: false, pattern: None, bad: false, rows: vec![], at: 0, _sub: sub });
        }
        if let Some(f) = &self.find {
            f.input.update(cx, |i, cx| i.focus(window, cx));
        }
        cx.notify();
    }

    pub fn close_find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.find = None;
        self.focus.focus(window, cx);
        cx.notify();
    }

    /// Look again: something was typed (`jump` to the first match from what is on screen), or the
    /// history changed.
    pub fn search(&mut self, jump: bool, cx: &mut Context<Self>) {
        let Some(f) = &self.find else { return };
        let query = f.input.read(cx).value().to_string();
        let was = f.at_row();
        let built = pattern(&query, f.regex, f.case);
        let mut rows = vec![];
        if let Ok(Some(p)) = &built {
            let offset = self.offset();
            for (i, c) in self.snap.commits.iter().enumerate() {
                let hit = c.hash.to_lowercase().starts_with(&query.to_lowercase())
                    || p.is_match(&text::rich(&c.subject, None, &|_| None).text)
                    || p.is_match(&c.author)
                    || p.is_match(&day(c.time))
                    || labels(c, &self.snap.remotes).iter().any(|l| p.is_match(&l.name) || l.remotes.iter().any(|r| p.is_match(&format!("{r}/{}", l.name))))
                    || self.snap.stash_of(&c.hash).is_some_and(|s| p.is_match(&s.name));
                if hit {
                    rows.push(i + offset);
                }
            }
        }
        let first = if jump { self.first_row() } else { was.unwrap_or(0) };
        let at = rows.iter().position(|r| *r >= first).unwrap_or(0);
        if let Some(f) = &mut self.find {
            (f.bad, f.pattern) = (built.is_err(), built.ok().flatten());
            (f.rows, f.at) = (rows, at);
        }
        if jump {
            self.show_match(cx);
        }
        cx.notify();
    }

    pub fn step_match(&mut self, by: isize, cx: &mut Context<Self>) {
        if let Some(f) = self.find.as_mut().filter(|f| !f.rows.is_empty()) {
            f.at = (f.at as isize + by).rem_euclid(f.rows.len() as isize) as usize;
            self.show_match(cx);
        }
    }

    fn show_match(&mut self, cx: &mut Context<Self>) {
        let Some((row, details)) = self.find.as_ref().and_then(|f| f.at_row().map(|r| (r, f.details))) else { return };
        if let Some(sel) = self.sel_at(row) {
            if details {
                self.open_details(sel, cx);
            } else {
                self.reveal(&sel, cx);
            }
        }
        cx.notify();
    }

    pub fn render_find(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let f = self.find.as_ref()?;
        let pal = tokens::p(cx);
        let empty = f.input.read(cx).value().is_empty();
        let said = if f.bad {
            "Not a regular expression".to_string()
        } else if empty {
            String::new()
        } else if f.rows.is_empty() {
            if self.snap.more { format!("None in the {} loaded", self.snap.commits.len()) } else { "No matches".into() }
        } else {
            format!("{} of {}", f.at + 1, f.rows.len())
        };
        let none = f.rows.is_empty();
        Some(
            h_flex()
                .id("gg-find")
                .occlude()
                .absolute()
                .top(sz(34.))
                .right(sz(14.))
                .max_w(relative(0.96))
                .p(sz(6.))
                .gap(sz(4.))
                .items_center()
                .rounded(sz(tokens::radius::MD))
                .bg(pal.raised)
                .border_1()
                .border_color(pal.border_strong)
                .shadow(tokens::shadow_md(&pal))
                .child(div().w(sz(230.)).flex_shrink_1().min_w(sz(110.)).child(Input::new(&f.input).small().prefix(icon("search").small())))
                .child(
                    div()
                        .min_w(sz(56.))
                        .px(sz(4.))
                        .text_size(sz(tokens::text::XS))
                        .text_color(if f.bad || (none && !empty) { pal.danger } else { pal.text_muted })
                        .when(!said.is_empty(), |d| d.child(said)),
                )
                .child(Button::new("gg-find-case").ghost().xsmall().selected(f.case).icon(icon("case-sensitive")).tooltip("Match case").on_click(cx.listener(|this, _, _, cx| {
                    if let Some(f) = &mut this.find {
                        f.case = !f.case;
                    }
                    this.search(true, cx);
                })))
                .child(Button::new("gg-find-regex").ghost().xsmall().selected(f.regex).icon(icon("regex")).tooltip("Regular expression").on_click(cx.listener(|this, _, _, cx| {
                    if let Some(f) = &mut this.find {
                        f.regex = !f.regex;
                    }
                    this.search(true, cx);
                })))
                .child(Button::new("gg-find-prev").ghost().xsmall().disabled(none).icon(icon("chevron-up")).tooltip("Previous (Shift Enter)").on_click(cx.listener(|this, _, _, cx| this.step_match(-1, cx))))
                .child(Button::new("gg-find-next").ghost().xsmall().disabled(none).icon(icon("chevron-down")).tooltip("Next (Enter)").on_click(cx.listener(|this, _, _, cx| this.step_match(1, cx))))
                .child(Button::new("gg-find-details").ghost().xsmall().selected(f.details).icon(icon("panel-bottom-open")).tooltip("Open the details of each match").on_click(cx.listener(
                    |this, _, _, cx| {
                        if let Some(f) = &mut this.find {
                            f.details = !f.details;
                        }
                        this.show_match(cx);
                        cx.notify();
                    },
                )))
                .child(Button::new("gg-find-close").ghost().xsmall().icon(icon("x")).tooltip("Close (Esc)").on_click(cx.listener(|this, _, window, cx| this.close_find(window, cx))))
                .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::pattern;

    #[test]
    fn plain_text_is_not_an_expression() {
        let hit = |q: &str, regex, case, t: &str| pattern(q, regex, case).unwrap().unwrap().is_match(t);
        assert!(hit("fix(", false, false, "Fix(hub): x"));
        assert!(!hit("fix(", false, true, "Fix(hub): x"));
        assert!(hit("^fix.*x$", true, false, "Fix(hub): x"));
        assert!(pattern("fix(", true, false).is_err() && pattern("x*", true, false).is_err());
        assert!(pattern("", false, false).unwrap().is_none());
    }
}
