//! How the app looks and behaves on this device. The computer's own settings stay on the computer.

use crate::hub::{Computers, Hub};
use crate::platform::{Kind, Update, platform};
use crate::prefs;
use crate::shell::{self, Route};
use crate::ui::*;
use gpui_kit::component::{button::{Button, ButtonVariants as _}, h_flex, switch::Switch, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use mothr_core::ThemePreference;
use mothr_ui::kit::*;
use mothr_ui::tokens::{self, Palette, sz};

/// The text sizes to choose from.
const SIZES: [(&str, f32); 4] = [("Small", 0.9), ("Normal", 1.0), ("Large", 1.12), ("Larger", 1.25)];

enum News {
    Unknown,
    Looking,
    Latest,
    Found(Update),
    Installing,
    Failed(String),
}

pub struct SettingsPage {
    hub: Entity<Hub>,
    computers: Entity<Computers>,
    news: News,
    _subs: Vec<Subscription>,
}

impl SettingsPage {
    pub fn new(hub: Entity<Hub>, computers: Entity<Computers>, cx: &mut Context<Self>) -> Self {
        let subs = vec![cx.observe(&computers, |_, _, cx| cx.notify())];
        let mut this = Self { hub, computers, news: News::Unknown, _subs: subs };
        if prefs::prefs(cx).auto_update {
            this.look_for_update(cx);
        }
        this
    }

    fn look_for_update(&mut self, cx: &mut Context<Self>) {
        let Some(answer) = platform(cx).check_update() else { return };
        self.news = News::Looking;
        cx.spawn(async move |this, cx| {
            let answer = answer.await;
            let _ = this.update(cx, |this, cx| {
                this.news = match answer {
                    Ok(Ok(Some(u))) => News::Found(u),
                    Ok(Ok(None)) => News::Latest,
                    Ok(Err(e)) => News::Failed(e),
                    Err(_) => News::Unknown,
                };
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn install(&mut self, update: Update, cx: &mut Context<Self>) {
        let answer = platform(cx).install_update(&update);
        self.news = News::Installing;
        cx.spawn(async move |this, cx| {
            let answer = answer.await;
            let _ = this.update(cx, |this, cx| {
                this.news = match answer {
                    Ok(Err(e)) => News::Failed(e),
                    // The system's installer has it from here; closed, it can be asked for again.
                    _ => News::Found(update),
                };
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn render_update(&self, pal: &Palette, cx: &mut Context<Self>) -> Stateful<Div> {
        let version = platform(cx).version();
        let (sub, button) = match &self.news {
            News::Unknown => (String::new(), Some("Check")),
            News::Looking => ("Checking for an update…".into(), None),
            News::Latest => ("Up to date".into(), Some("Check")),
            News::Found(u) => (format!("{} is out · {:.0} MB", u.version, u.size as f64 / 1_048_576.), Some("Update")),
            News::Installing => ("Downloading…".into(), None),
            News::Failed(e) => (e.clone(), Some("Try again")),
        };
        let update = if let News::Found(u) = &self.news { Some(u.clone()) } else { None };
        row("version", Some("smartphone"), format!("Mothr {version}"), Some(sub).filter(|s| !s.is_empty()), pal).when_some(button, |d, label| {
            let b = Button::new("update").tappable().label(label).on_click(cx.listener(move |this, _, _, cx| match update.clone() {
                Some(u) => this.install(u, cx),
                None => this.look_for_update(cx),
            }));
            d.child(if label == "Update" { b.primary() } else { b.outline() })
        })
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
                    self.render_update(&pal, cx).into_any_element(),
                    toggle("auto-update", "refresh-cw", "Look for updates", "When the app opens", p.auto_update, &pal, |on, _, cx| prefs::update(cx, |p| p.auto_update = on)),
                ],
                &pal,
            ));
        } else {
            body = body.child(div().px(sz(4.)).text_size(sz(tokens::text::SM)).text_color(pal.text_faint).child(format!("Mothr {}", device.version())));
        }
        v_flex().size_full().child(tab_bar("Settings")).child(scroll("settings").child(body))
    }
}
