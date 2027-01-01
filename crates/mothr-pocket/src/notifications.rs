//! What this device tells the user about while the app isn't on screen, and how loudly.

use crate::platform::{Kind, Notifications, Permit, platform};
use crate::prefs::{self, prefs};
use crate::host::host;
use crate::hub::Hub;
use crate::shell::{self, Route};
use crate::ui::*;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use mothr_core::{NotifyGroup, NotifyKind, NotifyPrefs, NotifyStyle, SessionId};
use mothr_ui::kit::*;
use mothr_ui::news;
use mothr_ui::tokens::{self, Palette, sz};
use std::rc::Rc;

/// How long a request may wait for an answer from elsewhere before the phone rings.
const WAITS: [(&str, u32); 3] = [("Right away", 0), ("After 30 sec", 30), ("After 2 min", 120)];

pub struct NotificationsPage;

/// Where the lists of notifications lead here.
fn go() -> news::Go {
    news::Go {
        chat: Rc::new(|path, window, cx| {
            shell::close_sheet(window, cx);
            for (i, id) in path.iter().enumerate() {
                if i == 0 { shell::open_only(Route::Chat(*id), window, cx) } else { shell::open(Route::Chat(*id), window, cx) }
            }
        }),
        settings: Rc::new(|window, cx| shell::open(Route::Notifications, window, cx)),
    }
}

/// Everything that is new on the computer.
pub struct NewsPage {
    hub: Entity<Hub>,
    _sub: Subscription,
}

impl NewsPage {
    pub fn new(hub: Entity<Hub>, cx: &mut Context<Self>) -> Self {
        let sub = cx.observe(&hub, |_, _, cx| cx.notify());
        Self { hub, _sub: sub }
    }
}

impl Render for NewsPage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let pal = tokens::p(cx);
        let host = host(&self.hub);
        let new = news::count(&host, None, cx).new;
        let sub = if new > 0 { format!("{new} new") } else { String::new() };
        let list = news::list(&host, None, &go(), cx);
        v_flex()
            .size_full()
            .child(
                title_bar("Notifications", Some(sub), &pal)
                    .when(new > 0, |d| d.child(icon_button("see-all", "check-check").on_click(move |_, window, cx| news::see_all(&host, None, window, cx))))
                    .child(icon_button("news-settings", "settings-2").on_click(|_, window, cx| shell::open(Route::Notifications, window, cx))),
            )
            .child(v_flex().flex_1().min_h_0().px(sz(6.)).pt(sz(6.)).child(list))
    }
}

/// The bell above the chats.
pub fn bell(hub: &Entity<Hub>, cx: &App) -> AnyElement {
    let count = news::count(&host(hub), None, cx);
    div()
        .relative()
        .flex_none()
        .child(icon_button("news", "bell").on_click(|_, window, cx| shell::open_only(Route::News, window, cx)))
        .children(news::badge(count, 3., cx))
        .into_any_element()
}

/// What is new in a chat, at the end of its row; a tap lists it.
pub fn pill(hub: &Entity<Hub>, id: SessionId, cx: &App) -> Option<AnyElement> {
    let count = news::count(&host(hub), Some(id), cx);
    let hub = hub.clone();
    let pill = (count.new > 0).then(|| news::pill(id, count, cx))?.on_click(move |_, window, cx| {
        cx.stop_propagation();
        let (shown, title) = (hub.clone(), hub.read(cx).store.meta(id).map(|m| m.title.clone()).unwrap_or_default());
        let sheet = shell::drawn(cx, move |_, cx| v_flex().p(sz(6.)).child(news::list(&host(&shown), Some(id), &go(), cx)).into_any_element());
        shell::open_sheet(title, sheet, window, cx);
    });
    Some(div().flex_none().on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation()).child(pill).into_any_element())
}

fn style_icon(style: NotifyStyle) -> &'static str {
    match style {
        NotifyStyle::Off => "bell-off",
        NotifyStyle::Notify => "bell",
        NotifyStyle::Ring => "phone-call",
    }
}

/// Nothing is told while the app is closed.
fn muted(cx: &App) -> bool {
    let device = platform(cx);
    device.notifications() != Notifications::On || (device.kind().is_phone() && !prefs(cx).run_in_background)
}

/// An icon and a line for the row that leads here.
pub fn summary(cx: &App) -> (&'static str, String) {
    if let Notifications::Unavailable(_) = platform(cx).notifications() {
        return ("bell-off", "Not available here".into());
    }
    if muted(cx) {
        return ("bell-off", "Off".into());
    }
    let p = &prefs(cx).notifications;
    let on = |k: NotifyKind| p.is_on(k);
    let more = NotifyKind::ALL.into_iter().filter(|k| !k.is_waiting() && on(*k)).count();
    let waiting = NotifyKind::ALL.into_iter().filter(|k| k.is_waiting()).any(on);
    let text = match (waiting, more) {
        (true, 0) => "When an agent needs you".to_string(),
        (true, n) => format!("When an agent needs you, and {n} more"),
        (false, 0) => "Nothing chosen".into(),
        (false, n) => format!("{n} chosen"),
    };
    ("bell", text)
}

fn set(cx: &mut App, change: impl FnOnce(&mut NotifyPrefs)) {
    prefs::update(cx, |p| change(&mut p.notifications));
}

/// Off, a notification, or a ring.
fn choose(kind: NotifyKind, window: &mut Window, cx: &mut App) {
    let sheet = shell::drawn(cx, move |_, cx| {
        let pal = tokens::p(cx);
        let now = prefs(cx).notifications.style(kind);
        let rows = [
            (NotifyStyle::Off, "You won't hear about this on this phone."),
            (NotifyStyle::Notify, "A normal notification with your usual notification sound."),
            (NotifyStyle::Ring, "Your phone rings like an incoming call, even when it is locked. Answer to open the chat, or decline to leave it for later."),
        ]
        .map(|(style, about)| {
            row(style.label(), Some(style_icon(style)), style.label(), Some(about.into()), &pal)
                .cursor_pointer()
                .when(style == now, |d| d.child(icon("check").size(sz(17.)).text_color(pal.brand)))
                .on_click(move |_, window, cx| {
                    set(cx, |p| p.set(kind, style));
                    shell::close_sheet(window, cx);
                })
                .into_any_element()
        });
        div().p(sz(14.)).child(group(None, rows.into(), &pal)).into_any_element()
    });
    shell::open_sheet(kind.label(), sheet, window, cx);
}

fn kind_row(kind: NotifyKind, p: &NotifyPrefs, can_ring: bool, pal: &Palette) -> AnyElement {
    let style = p.style(kind);
    if !can_ring {
        return toggle(kind.id(), None, kind.label(), kind.detail(), style.is_on(), pal, move |on, _, cx| set(cx, |p| p.switch(kind, on)));
    }
    let hover = pal.surface_hover;
    let color = if style.is_on() { pal.text } else { pal.text_faint };
    row(kind.id(), None, kind.label(), Some(kind.detail().into()), pal)
        .cursor_pointer()
        .active(move |d| d.bg(hover))
        .on_click(move |_, window, cx| choose(kind, window, cx))
        .child(
            h_flex()
                .flex_none()
                .gap(sz(6.))
                .items_center()
                .text_size(sz(tokens::text::BASE))
                .text_color(color)
                .child(icon(style_icon(style)).size(sz(14.)))
                .child(style.label())
                .child(icon("chevrons-up-down").size(sz(14.)).text_color(pal.text_faint)),
        )
        .into_any_element()
}

/// Above the chats in a browser that could tell but wasn't asked to: browsers only ask when the
/// user wants them to.
pub fn offer(cx: &App) -> Option<AnyElement> {
    let device = platform(cx);
    if device.kind() != Kind::Web || device.notifications() != Notifications::Off || prefs(cx).notifications_offered {
        return None;
    }
    let pal = tokens::p(cx);
    let done = |cx: &mut App| prefs::update(cx, |p| p.notifications_offered = true);
    Some(
        h_flex()
            .flex_none()
            .mx(sz(12.))
            .mb(sz(8.))
            .pl(sz(14.))
            .pr(sz(8.))
            .py(sz(8.))
            .min_h(sz(56.))
            .gap(sz(8.))
            .items_center()
            .rounded(sz(tokens::radius::LG))
            .border_1()
            .border_color(pal.border)
            .bg(pal.surface)
            .child(icon("bell").flex_none().size(sz(18.)).text_color(pal.text_muted))
            .child(div().flex_1().min_w_0().text_size(sz(tokens::text::BASE)).child("Get a notification when an agent needs you"))
            .child(Button::new("offer-later").ghost().tappable().label("Not now").on_click(move |_, window, cx| {
                done(cx);
                window.refresh();
            }))
            .child(Button::new("offer-on").outline().tappable().label("Turn on").on_click(move |_, window, cx| {
                done(cx);
                platform(cx).ask_notifications();
                window.refresh();
            }))
            .into_any_element(),
    )
}

/// A sentence in place of a control.
fn note(text: &'static str, pal: &Palette) -> AnyElement {
    div().px(sz(14.)).py(sz(12.)).text_size(sz(tokens::text::BASE)).text_color(pal.text_muted).child(text).into_any_element()
}

/// Whether the device shows any at all.
fn device_rows(kind: Kind, state: Notifications, background: bool, pal: &Palette) -> Vec<AnyElement> {
    let mut rows = vec![];
    if kind.is_phone() {
        let sub = if kind == Kind::Ios { "iOS only lets Mothr check for news now and then, so notifications can arrive late." } else { "Keeps Mothr connected to your computer after you close the app. With this off, you get no notifications or calls until you open it again." };
        rows.push(toggle("background", "plug-zap", "Stay connected in the background", sub, background, pal, |on, _, cx| {
            prefs::update(cx, |p| p.run_in_background = on);
            platform(cx).stay_connected(on);
            if on && platform(cx).notifications() == Notifications::Off {
                platform(cx).ask_notifications();
            }
        }));
        if state != Notifications::On {
            let ask = |_: &ClickEvent, _: &mut Window, cx: &mut App| platform(cx).ask_notifications();
            rows.push(link_row("allow", Some("bell-off"), "Notifications are blocked", Some("Your phone doesn't let Mothr show notifications. Tap to allow them.".into()), pal, ask).into_any_element());
        }
        return rows;
    }
    match state {
        Notifications::Unavailable(why) => rows.push(note(why, pal)),
        Notifications::Blocked => rows.push(note("This browser blocks Mothr's notifications. Allow them in its settings for this site, then reload the page.", pal)),
        Notifications::On | Notifications::Off => rows.push(toggle("browser", "bell", "Notifications in this browser", "You get them even when this page is closed, as long as the browser is running.", state == Notifications::On, pal, |on, _, cx| {
            if on { platform(cx).ask_notifications() } else { platform(cx).stop_notifications() }
        })),
    }
    rows
}

impl Render for NotificationsPage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let pal = tokens::p(cx);
        let p = prefs(cx).clone();
        let device = platform(cx);
        let (kind, state) = (device.kind(), device.notifications());
        let mut body = v_flex().w_full().max_w(sz(680.)).mx_auto().px(sz(14.)).pt(sz(14.)).pb(sz(28.)).gap(sz(20.));
        body = body.child(group(None, device_rows(kind, state, p.run_in_background, &pal), &pal));

        // The preview has none of its own, but is for looking at the screen.
        if matches!(state, Notifications::Unavailable(_)) && kind != Kind::Preview {
            return v_flex().size_full().child(title_bar("Notifications", None, &pal)).child(scroll("notifications").child(body));
        }
        let can_ring = kind.can_ring();
        for g in NotifyGroup::ALL {
            let rows = g.kinds().map(|k| kind_row(k, &p.notifications, can_ring, &pal)).collect();
            body = body.child(group(Some(g.label()), rows, &pal));
        }
        if can_ring && NotifyKind::ALL.into_iter().any(|k| p.notifications.style(k) == NotifyStyle::Ring) {
            body = body.child(group(Some("Ringing"), ring_rows(&p, &device.missing_permits(), &pal), &pal));
        }
        if !muted(cx) {
            let mut rows = vec![try_row("try", "bell", "Send a test notification", NotifyStyle::Notify, &pal)];
            if can_ring {
                rows.push(try_row("try-ring", "phone-call", "Make a test call", NotifyStyle::Ring, &pal));
            }
            body = body.child(group(Some("Test"), rows, &pal));
        }
        v_flex().size_full().child(title_bar("Notifications", None, &pal)).child(scroll("notifications").child(body))
    }
}

fn try_row(id: &'static str, icon_name: &'static str, title: &'static str, style: NotifyStyle, pal: &Palette) -> AnyElement {
    link_row(id, Some(icon_name), title, None, pal, move |_, _, cx| platform(cx).try_notification(style)).into_any_element()
}

fn ring_rows(p: &prefs::Prefs, missing: &[Permit], pal: &Palette) -> Vec<AnyElement> {
    let mut rows: Vec<AnyElement> = missing
        .iter()
        .map(|permit| {
            let permit = *permit;
            let (id, icon_name, title, sub) = match permit {
                Permit::FullScreen => ("full-screen", "lock", "Allow calls on the lock screen", "Without this permission your phone still rings, but you have to unlock it to see who is calling."),
                Permit::Battery => ("battery", "battery-warning", "Turn off battery saving for Mothr", "Android may close Mothr in the background to save power, and then your phone won't ring."),
            };
            link_row(id, Some(icon_name), title, Some(sub.into()), pal, move |_, _, cx| platform(cx).ask_permit(permit)).into_any_element()
        })
        .collect();
    let mut waits = segment_track(pal);
    for (label, secs) in WAITS {
        waits = waits.child(segment(label, label, p.ring_after == secs, pal).on_click(move |_, window, cx| {
            prefs::update(cx, |p| p.ring_after = secs);
            window.refresh();
        }));
    }
    rows.push(
        v_flex()
            .w_full()
            .px(sz(14.))
            .py(sz(12.))
            .gap(sz(10.))
            .child(
                h_flex().gap(sz(12.)).items_center().child(icon("timer").flex_none().size(sz(18.)).text_color(pal.text_muted)).child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .child(div().text_size(sz(tokens::text::READ)).child("Start ringing"))
                        .child(div().text_size(sz(tokens::text::SM)).text_color(pal.text_muted).child("You get a notification right away. Choose a delay if you want time to answer on your computer before the phone rings.")),
                ),
            )
            .child(h_flex().child(waits))
            .into_any_element(),
    );
    rows.push(toggle("on-silent", "volume-x", "Ring when the phone is on silent", "Calls from Mothr use your alarm volume, so you hear them with the ringer off.", p.ring_on_silent, pal, |on, _, cx| prefs::update(cx, |p| p.ring_on_silent = on)));
    let on_silent = p.ring_on_silent;
    rows.push(link_row("ringtone", Some("music"), "Ringtone and vibration", Some("Opens Android's settings for Mothr's calls.".into()), pal, move |_, _, cx| platform(cx).choose_ringtone(on_silent)).into_any_element());
    rows
}
