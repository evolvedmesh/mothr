//! The pane that shows a web page in Mothr's web window: a Claude design or artifact, a design's
//! Storybook, its live preview. The page itself is in the window beside Mothr (see
//! `crate::webview`); the pane lists what can be shown, opens, reloads and follows it, and
//! says where things stand (not signed in, Storybook starting).

use crate::ui::kit::*;
use crate::ui::tokens::{self, sz};
use crate::webview;
use gpui_kit::component::{
    Disableable as _, Sizable as _,
    button::{Button, ButtonVariants as _},
    h_flex,
    spinner::Spinner,
    v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::time::Duration;

/// One page the pane can show.
#[derive(Clone, PartialEq)]
pub struct Target {
    pub label: String,
    pub detail: String,
    pub url: String,
    pub icon: &'static str,
}

mod commands;

/// What the pane says about the live views behind its pages.
#[derive(Clone, PartialEq)]
pub enum Note {
    /// Working on it.
    Busy(String),
    /// Something can't be had; says why.
    Problem(String),
}

pub struct WebPane {
    /// The window this pane drives.
    key: String,
    /// The window's title.
    title: String,
    targets: Vec<Target>,
    selected: usize,
    note: Option<Note>,
    /// Open the first page that appears on its own.
    auto_open: bool,
    /// The address the window reported last, and how many pages it has loaded.
    current: Option<String>,
    loads: u64,
    signed_out: bool,
    /// Whether the window was open at the last look, so the pane follows it opening and closing.
    was_open: bool,
    _poll: Task<()>,
}

impl WebPane {
    pub fn new(key: String, title: String, auto_open: bool, cx: &mut Context<Self>) -> Self {
        let poll = cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_millis(600)).await;
                if this.update(cx, |this, cx| this.sync(cx)).is_err() {
                    break;
                }
            }
        });
        Self { key, title, targets: vec![], selected: 0, note: None, auto_open, current: None, loads: 0, signed_out: false, was_open: false, _poll: poll }
    }

    pub fn set_note(&mut self, note: Option<Note>, cx: &mut Context<Self>) {
        if self.note != note {
            self.note = note;
            cx.notify();
        }
    }

    /// The pages to offer. A page that is new shows in the window when it is open (the page the
    /// agent just made or changed), and in a window opened for it the first time.
    pub fn set_targets(&mut self, targets: Vec<Target>, window: &mut Window, cx: &mut Context<Self>) {
        if self.targets == targets {
            return;
        }
        let newest = targets.last().cloned();
        let grew = targets.len() > self.targets.len() || targets.last().map(|t| &t.url) != self.targets.last().map(|t| &t.url);
        self.targets = targets;
        self.selected = self.selected.min(self.targets.len().saturating_sub(1));
        if let Some(t) = newest.filter(|_| grew) {
            self.selected = self.targets.len() - 1;
            let open = webview::seen(cx, &self.key).is_some();
            if open || std::mem::take(&mut self.auto_open) {
                self.show(&t.url, window, cx);
            }
        }
        cx.notify();
    }

    fn show(&mut self, url: &str, window: &mut Window, cx: &mut Context<Self>) {
        let place = webview::place_for(window, cx);
        webview::show(cx, &self.key, url, &self.title, place);
    }

    /// Open the page `index` (or the selected one) in the window.
    pub fn open(&mut self, index: Option<usize>, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(i) = index.filter(|i| *i < self.targets.len()) {
            self.selected = i;
        }
        if let Some(t) = self.targets.get(self.selected).cloned() {
            self.show(&t.url, window, cx);
        }
        cx.notify();
    }

    /// Show the window with claude.ai's sign-in page.
    fn sign_in(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.show("https://claude.ai/login", window, cx);
    }

    /// Close the window (when the design is left).
    pub fn close(&mut self, cx: &mut Context<Self>) {
        webview::close(cx, &self.key);
        self.current = None;
        self.loads = 0;
        cx.notify();
    }

    /// Take in what the window reported, and whether it is open at all.
    fn sync(&mut self, cx: &mut Context<Self>) {
        let seen = webview::seen(cx, &self.key);
        let open = seen.is_some();
        let mut changed = std::mem::replace(&mut self.was_open, open) != open;
        match seen {
            Some(seen) => {
                let signed_out = webview::needs_claude_sign_in(&seen);
                if seen.loads != self.loads || signed_out != self.signed_out {
                    self.loads = seen.loads;
                    self.current = seen.url.clone();
                    self.signed_out = signed_out;
                    changed = true;
                }
            }
            None => {
                if self.current.take().is_some() || std::mem::take(&mut self.signed_out) {
                    changed = true;
                }
                self.loads = 0;
            }
        }
        if changed {
            cx.notify();
        }
    }

    fn render_target(&self, i: usize, t: &Target, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let pal = tokens::p(cx);
        let active = i == self.selected;
        h_flex()
            .id(ElementId::Name(format!("web-target-{i}").into()))
            .h(sz(44.))
            .px(sz(12.))
            .gap(sz(10.))
            .items_center()
            .rounded(sz(tokens::radius::MD))
            .cursor_pointer()
            .when(active, |d| d.bg(pal.surface_hover))
            .hover(|d| d.bg(pal.surface_hover.opacity(0.7)))
            .on_click(cx.listener(move |this, _, window, cx| this.open(Some(i), window, cx)))
            .child(icon(t.icon).flex_none().size(sz(15.)).text_color(if active { pal.brand } else { pal.text_faint }))
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .child(div().truncate().text_size(sz(tokens::text::BASE)).font_weight(FontWeight::MEDIUM).child(t.label.clone()))
                    .child(div().truncate().text_size(sz(tokens::text::XS)).text_color(pal.text_faint).child(t.detail.clone())),
            )
            .child(icon("arrow-up-right").flex_none().size(sz(13.)).text_color(pal.text_faint))
    }
}

impl Render for WebPane {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let pal = tokens::p(cx);
        let available = webview::available();
        let open = webview::seen(cx, &self.key).is_some();
        let selected = self.targets.get(self.selected).cloned();
        let has_target = selected.is_some();
        let url = selected.as_ref().map(|t| t.url.clone()).unwrap_or_default();
        let status = if !available {
            "The Mothr web window isn't installed, so pages open in your browser.".to_string()
        } else if open {
            match &self.current {
                Some(u) => format!("Showing in the Mothr window · {}", short(u)),
                None => "Showing in the Mothr window".into(),
            }
        } else if has_target {
            "Not open yet.".into()
        } else {
            "Nothing to show yet.".into()
        };
        let list = self.targets.iter().enumerate().rev().map(|(i, t)| self.render_target(i, t, cx).into_any_element()).collect::<Vec<_>>();
        let browser_url = url.clone();
        div().id("web-pane").size_full().overflow_y_scroll().child(
            v_flex()
                .w_full()
                .max_w(sz(560.))
                .mx_auto()
                .px(sz(24.))
                .py(sz(48.))
                .gap(sz(18.))
                .child(
                    v_flex()
                        .gap(sz(6.))
                        .child(
                            h_flex()
                                .gap(sz(10.))
                                .items_center()
                                .child(icon(selected.as_ref().map_or("app-window", |t| t.icon)).size(sz(20.)).text_color(pal.brand))
                                .child(
                                    div()
                                        .min_w_0()
                                        .truncate()
                                        .text_size(sz(tokens::text::XL))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .child(selected.as_ref().map_or("Nothing to show yet".to_string(), |t| t.label.clone())),
                                ),
                        )
                        .child(h_flex().gap(sz(8.)).items_center().text_size(sz(tokens::text::SM)).text_color(pal.text_muted).child(if open { pulse_dot("web-open", pal.brand).into_any_element() } else { div().into_any_element() }).child(status)),
                )
                .when(self.signed_out, |d| {
                    d.child(
                        v_flex()
                            .gap(sz(10.))
                            .p(sz(14.))
                            .rounded(sz(tokens::radius::LG))
                            .border_1()
                            .border_color(pal.warning.opacity(0.35))
                            .bg(pal.warning.opacity(0.08))
                            .child(div().text_size(sz(tokens::text::BASE)).font_weight(FontWeight::MEDIUM).child("Sign in to Claude"))
                            .child(div().text_size(sz(tokens::text::SM)).text_color(pal.text_muted).child("Do this once in the window. It keeps you signed in for the next designs and artifacts."))
                            .child(h_flex().child(Button::new("web-sign-in").small().primary().icon(icon("log-in")).label("Sign in to Claude").on_click(cx.listener(|this, _, window, cx| this.sign_in(window, cx))))),
                    )
                })
                .when_some(self.note.clone(), |d, note| {
                    d.child(match note {
                        Note::Busy(text) => h_flex().gap(sz(10.)).items_center().text_size(sz(tokens::text::SM)).text_color(pal.text_muted).child(Spinner::new().small()).child(text).into_any_element(),
                        Note::Problem(text) => v_flex()
                            .gap(sz(4.))
                            .p(sz(12.))
                            .rounded(sz(tokens::radius::MD))
                            .border_1()
                            .border_color(pal.border)
                            .bg(pal.surface)
                            .text_size(sz(tokens::text::SM))
                            .text_color(pal.text_muted)
                            .children(text.lines().map(|l| div().child(l.to_string())))
                            .into_any_element(),
                    })
                })
                .child(
                    h_flex()
                        .gap(sz(8.))
                        .flex_wrap()
                        .child(
                            Button::new("web-open")
                                .primary()
                                .small()
                                .icon(icon("app-window"))
                                .label(if open { "Show window" } else { "Open in Mothr window" })
                                .disabled(!has_target)
                                .on_click(cx.listener(|this, _, window, cx| this.open(None, window, cx))),
                        )
                        .child(Button::new("web-reload").small().icon(icon("refresh-cw")).label("Reload").disabled(!open).on_click(cx.listener(|this, _, _, cx| {
                            webview::reload(cx, &this.key);
                        })))
                        .child(Button::new("web-browser").small().ghost().icon(icon("external-link")).label("Open in browser").disabled(!has_target).on_click(move |_, _, cx| cx.open_url(&browser_url)))
                        .when(open, |d| d.child(Button::new("web-close").small().ghost().label("Close window").on_click(cx.listener(|this, _, _, cx| this.close(cx))))),
                )
                .when(!list.is_empty(), |d| {
                    d.child(
                        v_flex()
                            .gap(sz(2.))
                            .child(div().pb(sz(4.)).text_size(sz(tokens::text::XS)).font_weight(FontWeight::MEDIUM).text_color(pal.text_faint).child("Pages"))
                            .children(list),
                    )
                }),
        )
    }
}

/// An address without its scheme, for one line.
fn short(url: &str) -> String {
    url.split_once("://").map_or(url, |(_, rest)| rest).trim_end_matches('/').to_string()
}

#[cfg(test)]
mod tests {
    use super::short;

    #[test]
    fn addresses_lose_their_scheme() {
        assert_eq!(short("https://claude.ai/artifact/x/"), "claude.ai/artifact/x");
        assert_eq!(short("http://127.0.0.1:6006/"), "127.0.0.1:6006");
    }
}
