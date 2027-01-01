//! What is new: the requests that wait for the user, and what happened outside the chats (workflow
//! runs, pull requests, GitHub, limits). One list for everything, and the part of it that belongs
//! to a chat, behind a pill on the chat's row.

use super::host::HostRef;
use super::kit::*;
use super::tokens::{self, Palette, sz};
use gpui_kit::component::{
    Sizable as _,
    button::{Button, ButtonVariants as _},
    h_flex,
    popover::Popover,
    v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use mothr_core::*;
use std::rc::Rc;

pub type OpenChats = Rc<dyn Fn(&[SessionId], &mut Window, &mut App)>;
pub type Act = Rc<dyn Fn(&mut Window, &mut App)>;

/// What the list leads to in the app it is in. Each closes the list, where it floats.
#[derive(Clone)]
pub struct Go {
    /// The chats to open, outermost first.
    pub chat: OpenChats,
    /// Where the user says what they want to hear about.
    pub settings: Act,
}

/// What is new in a chat or everywhere, counted for a badge.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Count {
    /// Not looked at yet.
    pub new: usize,
    /// One of them is bad news.
    pub bad: bool,
}

impl Count {
    fn of<'a>(alerts: impl Iterator<Item = &'a Alert>) -> Self {
        alerts.filter(|a| !a.seen).fold(Self::default(), |c, a| Self { new: c.new + 1, bad: c.bad || a.kind.level() != NoticeLevel::Info })
    }

    fn label(self) -> String {
        if self.new > 9 { "9+".into() } else { self.new.to_string() }
    }
}

/// The chat in the list that an alert of `id` shows at: a subagent's is its orchestrator's.
fn root(host: &HostRef, mut id: SessionId, cx: &App) -> SessionId {
    for _ in 0..8 {
        match host.session(id, cx).and_then(|s| s.meta.parent) {
            Some(parent) => id = parent,
            None => break,
        }
    }
    id
}

/// What is listed, the newest first: everything, or what belongs to a chat.
pub fn alerts(host: &HostRef, chat: Option<SessionId>, cx: &App) -> Vec<Alert> {
    let prefs = host.notify_prefs(cx);
    let all = host.alerts(cx).iter().rev().filter(|a| prefs.lists(a));
    all.filter(|a| chat.is_none_or(|c| a.chat.is_some_and(|id| root(host, id, cx) == c))).cloned().collect()
}

pub fn count(host: &HostRef, chat: Option<SessionId>, cx: &App) -> Count {
    Count::of(alerts(host, chat, cx).iter())
}

/// Everything that is listed as new was looked at.
pub fn see_all(host: &HostRef, chat: Option<SessionId>, window: &mut Window, cx: &mut App) {
    let ids: Vec<String> = alerts(host, chat, cx).into_iter().filter(|a| !a.seen).map(|a| a.id).collect();
    if !ids.is_empty() {
        host.dispatch(AppCommand::SeeAlerts { ids }, window, cx);
    }
}

fn tone(count: Count, pal: &Palette) -> Hsla {
    if count.bad { pal.danger } else { pal.brand }
}

/// What is new in a chat, at the end of its row. It opens the chat's list; the row under it stays
/// as it is.
pub fn pill(id: SessionId, count: Count, cx: &App) -> Button {
    let pal = tokens::p(cx);
    let (touch, color) = (tokens::touch(), tone(count, &pal));
    let tip = if count.new == 1 { "1 new notification".to_string() } else { format!("{} new notifications", count.new) };
    Button::new(SharedString::from(format!("news-{id}")))
        .ghost()
        .xsmall()
        .h(sz(if touch { 28. } else { 18. }))
        .px(sz(if touch { 9. } else { 5. }))
        .rounded_full()
        .bg(color.opacity(0.14))
        .tooltip(tip)
        .child(
            h_flex()
                .gap(sz(3.))
                .items_center()
                .text_size(sz(if touch { tokens::text::SM } else { tokens::text::XS }))
                .font_weight(FontWeight::MEDIUM)
                .text_color(color)
                .child(icon("bell").size(sz(if touch { 13. } else { 10. })))
                .child(count.label()),
        )
}

/// How many are new, `inset` from the top right corner of a bell.
pub fn badge(count: Count, inset: f32, cx: &App) -> Option<Div> {
    let pal = tokens::p(cx);
    (count.new > 0).then(|| {
        h_flex()
            .absolute()
            .top(sz(inset))
            .right(sz(inset))
            .h(sz(15.))
            .min_w(sz(15.))
            .px(sz(3.5))
            .justify_center()
            .items_center()
            .rounded_full()
            .border_2()
            .border_color(pal.chrome)
            .bg(tone(count, &pal))
            .text_size(sz(9.))
            .line_height(relative(1.))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(pal.on_brand)
            .child(count.label())
    })
}

pub fn kind_icon(kind: NotifyKind) -> &'static str {
    match kind {
        NotifyKind::Question => "message-circle-question-mark",
        NotifyKind::Permission => "shield-alert",
        NotifyKind::Finished | NotifyKind::RunPassed => "circle-check",
        NotifyKind::Failed | NotifyKind::RunFailed => "circle-x",
        NotifyKind::PullRequest => "git-pull-request",
        NotifyKind::GithubInbox => "github",
        NotifyKind::LimitNear => "gauge",
        NotifyKind::LimitReset => "timer-reset",
    }
}

fn kind_color(kind: NotifyKind, pal: &Palette) -> Hsla {
    match kind {
        NotifyKind::Question | NotifyKind::Permission | NotifyKind::LimitNear => pal.warning,
        NotifyKind::Failed | NotifyKind::RunFailed => pal.danger,
        NotifyKind::Finished | NotifyKind::RunPassed | NotifyKind::LimitReset => pal.success,
        NotifyKind::PullRequest | NotifyKind::GithubInbox => pal.text_muted,
    }
}

/// One line of the list: what happened, where, and when.
struct Line<'a> {
    id: SharedString,
    kind: NotifyKind,
    title: &'a str,
    text: &'a str,
    place: String,
    at: chrono::DateTime<chrono::Utc>,
    new: bool,
}

fn line(l: Line, buttons: Vec<AnyElement>, pal: &Palette) -> Stateful<Div> {
    let touch = tokens::touch();
    let hover = pal.surface_hover;
    let (read, small) = if touch { (tokens::text::READ, tokens::text::SM) } else { (tokens::text::BASE, tokens::text::XS) };
    h_flex()
        .id(l.id)
        .group("news")
        .w_full()
        .items_start()
        .gap(sz(10.))
        .px(sz(if touch { 14. } else { 8. }))
        .py(sz(if touch { 11. } else { 7. }))
        .rounded(sz(tokens::radius::MD))
        .cursor_pointer()
        .hover(move |d| d.bg(hover))
        .active(move |d| d.bg(hover))
        .child(div().flex_none().pt(sz(2.)).child(icon(kind_icon(l.kind)).size(sz(if touch { 18. } else { 15. })).text_color(if l.new { kind_color(l.kind, pal) } else { pal.text_faint })))
        .child(
            v_flex()
                .flex_1()
                .min_w_0()
                .gap(sz(1.))
                .child(
                    h_flex()
                        .gap(sz(6.))
                        .items_start()
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .text_size(sz(read))
                                .text_color(if l.new { pal.text } else { pal.text_muted })
                                .when(l.new, |d| d.font_weight(FontWeight::MEDIUM))
                                .child(SharedString::from(l.title.to_string())),
                        )
                        .child(
                            h_flex()
                                .flex_none()
                                .h(sz(18.))
                                .gap(sz(6.))
                                .items_center()
                                .text_size(sz(small))
                                .text_color(pal.text_faint)
                                .child(relative_time(l.at))
                                .when(l.new, |d| d.child(div().size(sz(6.)).rounded_full().bg(pal.brand))),
                        ),
                )
                .when(!l.text.is_empty(), |d| d.child(div().line_clamp(2).text_size(sz(tokens::text::SM)).text_color(if l.new { pal.text_muted } else { pal.text_faint }).child(SharedString::from(l.text.to_string()))))
                .when(!l.place.is_empty(), |d| d.child(div().truncate().text_size(sz(small)).text_color(pal.text_faint).child(l.place)))
                .when(!buttons.is_empty(), |d| d.child(h_flex().pt(sz(5.)).gap(sz(6.)).flex_wrap().children(buttons))),
        )
}

fn act(id: String, name: &'static str, label: &'static str, run: impl Fn(&mut Window, &mut App) + 'static) -> AnyElement {
    Button::new(SharedString::from(id))
        .outline()
        .xsmall()
        .tappable()
        .icon(icon(name))
        .label(label)
        .on_click(move |_, window, cx| {
            // The line under it does something else.
            cx.stop_propagation();
            run(window, cx);
        })
        .into_any_element()
}

/// Something that happened. A click opens its page, or the chat it is about, and that it was read.
fn alert_line(host: &HostRef, a: &Alert, of_chat: bool, go: &Go, cx: &App) -> AnyElement {
    let pal = tokens::p(cx);
    let chat = a.chat.filter(|id| host.session(*id, cx).is_some());
    let title = chat.and_then(|id| host.session(id, cx)).map(|s| s.meta.title.as_str()).unwrap_or_default();
    let place = if of_chat { a.context.clone() } else { join_context(&[&a.context, title]) };
    let page = a.page().map(String::from);
    let see = {
        let (host, id, seen) = (host.clone(), a.id.clone(), a.seen);
        Rc::new(move |window: &mut Window, cx: &mut App| {
            if !seen {
                host.dispatch(AppCommand::SeeAlerts { ids: vec![id.clone()] }, window, cx);
            }
        })
    };
    let open_chat = chat.map(|id| {
        let (go, see) = (go.clone(), see.clone());
        Rc::new(move |window: &mut Window, cx: &mut App| {
            see(window, cx);
            (go.chat)(&[id], window, cx);
        })
    });
    let open_page = page.map(|url| {
        let see = see.clone();
        Rc::new(move |window: &mut Window, cx: &mut App| {
            see(window, cx);
            cx.open_url(&url);
        })
    });
    let mut buttons = vec![];
    if let Some(open) = open_page.clone() {
        buttons.push(act(format!("link-{}", a.id), "external-link", a.kind.link_label(), move |window, cx| open(window, cx)));
    }
    if let Some(open) = open_chat.clone() {
        buttons.push(act(format!("chat-{}", a.id), "message-square", if of_chat { "Go to the chat" } else { "Open chat" }, move |window, cx| open(window, cx)));
    }
    // One place to go needs no button: the line is one.
    if buttons.len() < 2 {
        buttons.clear();
    }
    let place_line = Line { id: SharedString::from(format!("alert-{}", a.id)), kind: a.kind, title: &a.title, text: &a.text, place, at: a.at, new: !a.seen };
    line(place_line, buttons, &pal)
        .on_click(move |_, window, cx| match (&open_page, &open_chat) {
            (Some(open), _) => open(window, cx),
            (None, Some(open)) => open(window, cx),
            (None, None) => see(window, cx),
        })
        .into_any_element()
}

/// A request that waits. The chat has everything needed to answer it.
fn request_line(a: &Attention, go: &Go, pal: &Palette) -> AnyElement {
    let (path, go) = (a.open_path.clone(), go.clone());
    let text = a.text.lines().next().unwrap_or_default();
    line(Line { id: SharedString::from(format!("waits-{}", a.key)), kind: a.kind, title: &a.title, text, place: join_context(&[&a.project, &a.chat_title]), at: a.at, new: true }, vec![], pal)
        .on_click(move |_, window, cx| (go.chat)(&path, window, cx))
        .into_any_element()
}

fn heading(text: &'static str, pal: &Palette) -> Div {
    div().px(sz(if tokens::touch() { 14. } else { 8. })).pt(sz(8.)).pb(sz(2.)).text_size(sz(tokens::text::XS)).font_weight(FontWeight::MEDIUM).text_color(pal.text_faint).child(text)
}

/// Over a list that floats; `new` says that there is something to mark as read.
fn head(host: &HostRef, chat: Option<SessionId>, new: bool, go: &Go) -> Div {
    let (host, go) = (host.clone(), go.clone());
    h_flex()
        .flex_none()
        .pl(sz(8.))
        .pb(sz(4.))
        .gap(sz(2.))
        .items_center()
        .child(div().flex_1().font_weight(FontWeight::MEDIUM).child("Notifications"))
        .when(new, |d| d.child(Button::new("news-see-all").ghost().small().tappable().icon(icon("check-check")).tooltip("Mark all read").on_click(move |_, window, cx| see_all(&host, chat, window, cx))))
        .child(Button::new("news-settings").ghost().small().tappable().icon(icon("settings-2")).tooltip("Notification settings").on_click(move |_, window, cx| (go.settings)(window, cx)))
}

/// The list itself: of everything, or of one chat. Its height is up to where it is put.
pub fn list(host: &HostRef, chat: Option<SessionId>, go: &Go, cx: &App) -> AnyElement {
    let pal = tokens::p(cx);
    let waiting: Vec<Attention> = host.attention(cx).into_iter().filter(|a| a.kind.is_waiting() && chat.is_none_or(|c| root(host, a.chat, cx) == c)).collect();
    let alerts = alerts(host, chat, cx);
    if waiting.is_empty() && alerts.is_empty() {
        return v_flex().w_full().py(sz(22.)).child(empty_state("bell", "Nothing new", "Questions from agents, failed workflow runs and replies to your pull requests show up here.", cx)).into_any_element();
    }
    let split = !waiting.is_empty() && !alerts.is_empty();
    v_flex()
        .id("news")
        .flex_1()
        .min_h_0()
        .w_full()
        .overflow_y_scroll()
        .gap(sz(1.))
        .when(split, |d| d.child(heading("Needs you", &pal)))
        .children(waiting.iter().map(|a| request_line(a, go, &pal)))
        .when(split, |d| d.child(heading("News", &pal)))
        .children(alerts.iter().map(|a| alert_line(host, a, chat.is_some(), go, cx)))
        .into_any_element()
}

/// The list with its own head, as it floats beside what opened it.
pub fn panel(host: &HostRef, chat: Option<SessionId>, go: &Go, cx: &App) -> Div {
    v_flex().w(sz(380.)).max_h(sz(460.)).child(head(host, chat, count(host, chat, cx).new > 0, go)).child(list(host, chat, go, cx))
}

/// The list, floating beside `trigger` once it is clicked. Going somewhere closes it.
pub fn popover(id: impl Into<ElementId>, trigger: Button, anchor: Anchor, host: HostRef, chat: Option<SessionId>, go: Go) -> Popover {
    Popover::new(id).anchor(anchor).p(sz(8.)).trigger(trigger).content(move |_, _, cx| {
        let list = cx.entity().downgrade();
        let close = Rc::new(move |window: &mut Window, cx: &mut App| _ = list.update(cx, |p, cx| p.dismiss(window, cx)));
        let (chat_go, settings_go, closes) = (go.clone(), go.clone(), close.clone());
        let go = Go {
            chat: Rc::new(move |path, window, cx| {
                closes(window, cx);
                (chat_go.chat)(path, window, cx);
            }),
            settings: Rc::new(move |window, cx| {
                close(window, cx);
                (settings_go.settings)(window, cx);
            }),
        };
        panel(&host, chat, &go, cx)
    })
}

/// The words on a bell with [`badge`].
pub fn tip(count: Count) -> String {
    if count.new == 0 { "Notifications".to_string() } else { format!("Notifications · {} new", count.new) }
}
