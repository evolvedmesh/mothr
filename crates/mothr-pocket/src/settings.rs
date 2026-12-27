//! How the app looks and behaves on this device. The computer's own settings stay on the computer.

use crate::hub::{Computers, Hub};
use crate::platform::{Kind, platform};
use crate::prefs;
use crate::shell::{self, Route};
use crate::ui::*;
use crate::updates;
use gpui_kit::component::{h_flex, switch::Switch, v_flex};
use gpui_kit::*;
use mothr_core::ThemePreference;
use mothr_ui::kit::*;
use mothr_ui::tokens::{self, Palette, sz};

/// The text sizes to choose from.
const SIZES: [(&str, f32); 4] = [("Small", 0.9), ("Normal", 1.0), ("Large", 1.12), ("Larger", 1.25)];

pub struct SettingsPage {
    hub: Entity<Hub>,
    computers: Entity<Computers>,
    _subs: Vec<Subscription>,
}

impl SettingsPage {
    pub fn new(hub: Entity<Hub>, computers: Entity<Computers>, cx: &mut Context<Self>) -> Self {
        let subs = vec![cx.observe(&computers, |_, _, cx| cx.notify()), cx.observe(&updates::updates(cx), |_, _, cx| cx.notify())];
        Self { hub, computers, _subs: subs }
    }
}

/// A row with a switch; the whole row takes the tap.
fn toggle(id: &'static str, icon_name: &'static str, title: &'static str, sub: &'static str, on: bool, pal: &Palette, set: impl Fn(bool, &mut Window, &mut App) + 'static) -> AnyElement {
    row(id, Some(icon_name), title, Some(sub.into()), pal)
        .cursor_pointer()
        .on_click(move |_, window, cx| {
            set(!on, window, cx);
            window.refresh();
        })
        .child(Switch::new(SharedString::from(format!("{id}-switch"))).checked(on))
        .into_any_element()
}

impl Render for SettingsPage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let pal = tokens::p(cx);
        let p = prefs::prefs(cx).clone();
        let device = platform(cx);
        let kind = device.kind();

        let mut themes = segment_track(&pal);
        for (id, label, t) in [("light", "Light", ThemePreference::Light), ("dark", "Dark", ThemePreference::Dark), ("system", "System", ThemePreference::System)] {
            themes = themes.child(segment(id, label, p.theme == t, &pal).on_click(move |_, window, cx| {
                prefs::update(cx, |p| p.theme = t);
                shell::apply_look(window, cx);
            }));
        }
        let mut sizes = segment_track(&pal);
        for (label, scale) in SIZES {
            sizes = sizes.child(segment(label, label, (p.scale - scale).abs() < 0.01, &pal).on_click(move |_, window, cx| {
                prefs::update(cx, |p| p.scale = scale);
                shell::apply_look(window, cx);
            }));
        }
        let look = |icon_name: &'static str, title: &'static str, control: Div| {
            v_flex()
                .w_full()
                .px(sz(14.))
                .py(sz(12.))
                .gap(sz(10.))
                .child(h_flex().gap(sz(12.)).items_center().child(icon(icon_name).size(sz(18.)).text_color(pal.text_muted)).child(div().text_size(sz(tokens::text::READ)).child(title)))
                .child(h_flex().child(control))
                .into_any_element()
        };
        let mut body = v_flex().w_full().max_w(sz(680.)).mx_auto().px(sz(14.)).pt(sz(4.)).pb(sz(28.)).gap(sz(20.));

        if kind != Kind::Web {
            let n = self.computers.read(cx).list.len();
            let sub = format!("{} · {}", self.hub.read(cx).name(), if n == 1 { "1 paired".to_string() } else { format!("{n} paired") });
            body = body.child(group(None, vec![link_row("computers", Some("monitor"), "Computers", Some(sub), &pal, |_, window, cx| shell::open(Route::Computers, window, cx)).into_any_element()], &pal));
        }
        body = body.child(group(Some("Appearance"), vec![look("sun-moon", "Theme", themes), look("a-large-small", "Text size", sizes)], &pal)).child(group(
            Some("Chats"),
            vec![
                toggle("compact", "list-collapse", "Compact chats", "Fold a turn's tool calls into one line", p.compact_chats, &pal, |on, _, cx| prefs::update(cx, |p| p.compact_chats = on)),
                toggle("thinking", "brain", "Show thinking", "What the agent thought before it answered", p.show_thinking, &pal, |on, _, cx| prefs::update(cx, |p| p.show_thinking = on)),
                link_row("past", Some("rotate-ccw-clock"), "Past chats", Some("Pick up a conversation started outside Mothr".into()), &pal, |_, window, cx| shell::open(Route::PastChats, window, cx)).into_any_element(),
            ],
            &pal,
        ));
        if kind.is_phone() {
            let allowed = device.notifications_allowed();
            let sub = if kind == Kind::Ios { "iOS lets the app check in now and then" } else { "Stay connected, and tell you when a chat needs you" };
            let mut rows = vec![toggle("background", "bell", "Run in background", sub, p.run_in_background, &pal, |on, _, cx| {
                prefs::update(cx, |p| p.run_in_background = on);
                platform(cx).stay_connected(on);
                if on && !platform(cx).notifications_allowed() {
                    platform(cx).ask_notifications();
                }
            })];
            if p.run_in_background && !allowed {
                rows.push(link_row("notifications", Some("bell-off"), "Notifications are off", Some("Allow them to hear when a chat needs you".into()), &pal, |_, _, cx| platform(cx).ask_notifications()).into_any_element());
            }
            body = body.child(group(Some("Notifications"), rows, &pal));
        }
        if kind == Kind::Android {
            body = body.child(group(
                Some("App"),
                vec![
                    updates::version_row(&pal, cx),
                    toggle("auto-update", "download", "Download updates", "Have new versions ready to install", p.auto_update, &pal, |on, _, cx| updates::updates(cx).update(cx, |u, cx| u.set_automatic(on, cx))),
                ],
                &pal,
            ));
        } else {
            body = body.child(div().px(sz(4.)).text_size(sz(tokens::text::SM)).text_color(pal.text_faint).child(format!("Mothr {}", device.version())));
        }
        v_flex().size_full().child(tab_bar("Settings")).child(scroll("settings").child(body))
    }
}
