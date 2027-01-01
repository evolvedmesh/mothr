//! Settings: a list of sections on the left, one section's page at a time on the right.
//! Each section's page is in its own file under `settings/`.

mod agents;
mod appearance;
mod chats;
mod commands;
mod notifications;
mod remote;
mod repos;
mod system;

use super::kit::*;
use super::theme::card;
use super::tokens::{self, sz};
use crate::alerts::Alerts;
use crate::remote::{RemoteController, TunnelAvailability, detect_tunnels};
use crate::store::Store;
use crate::update::Updater;
use gpui_kit::component::{
    h_flex,
    input::{InputEvent, InputState},
    switch::Switch,
    v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use mothr_core::*;

/// Below this window width (unscaled) the section list goes above the page instead of beside it.
const NAV_BESIDE_MIN_W: f32 = 960.;

/// One page of Settings.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Section {
    /// What another computer is; only there.
    Computer,
    Appearance,
    Updates,
    Hub,
    Agents,
    NewChats,
    Chats,
    Notifications,
    Repos,
    Remote,
    Screen,
}

impl Section {
    /// The section list, as it is grouped.
    const GROUPS: [(&'static str, &'static [Section]); 3] = [
        ("App", &[Section::Computer, Section::Appearance, Section::Notifications, Section::Updates, Section::Hub]),
        ("Agents and chats", &[Section::Agents, Section::NewChats, Section::Chats, Section::Repos]),
        ("Other devices", &[Section::Remote, Section::Screen]),
    ];

    /// Its name in `MOTHR_OPEN=settings:<id>`.
    fn id(self) -> &'static str {
        match self {
            Section::Computer => "computer",
            Section::Appearance => "appearance",
            Section::Updates => "updates",
            Section::Hub => "hub",
            Section::Agents => "agents",
            Section::NewChats => "new-chats",
            Section::Chats => "chats",
            Section::Notifications => "notifications",
            Section::Repos => "repos",
            Section::Remote => "remote",
            Section::Screen => "screen",
        }
    }

    pub fn from_id(id: &str) -> Option<Self> {
        Self::GROUPS.iter().flat_map(|(_, sections)| sections.iter().copied()).find(|s| s.id() == id)
    }

    fn label(self) -> &'static str {
        match self {
            Section::Computer => "Computer",
            Section::Appearance => "Appearance",
            Section::Updates => "Updates",
            Section::Hub => "Background hub",
            Section::Agents => "Agents",
            Section::NewChats => "New chats",
            Section::Chats => "Chats",
            Section::Notifications => "Notifications",
            Section::Repos => "Repos",
            Section::Remote => "Remote",
            Section::Screen => "Screen sharing",
        }
    }

    fn icon(self) -> &'static str {
        match self {
            Section::Computer => "monitor",
            Section::Appearance => "palette",
            Section::Updates => "circle-arrow-down",
            Section::Hub => "server",
            Section::Agents => "bot",
            Section::NewChats => "square-pen",
            Section::Chats => "messages-square",
            Section::Notifications => "bell",
            Section::Repos => "folder-git-2",
            Section::Remote => "radio-tower",
            Section::Screen => "screen-share",
        }
    }

    /// The line under the page's title.
    fn detail(self) -> &'static str {
        match self {
            Section::Computer => "These settings are another computer's: its agents, repos and phone server.",
            Section::Appearance => "Make Mothr yours: its theme, its colors, and where things sit.",
            Section::Updates => "New versions come from Mothr’s GitHub releases.",
            Section::Hub => "Your chats run in a small background process of their own, so they don’t depend on this window.",
            Section::Agents => "The coding agents Mothr found. It talks to each over its native protocol, with no terminal UI involved.",
            Section::NewChats => "What a new chat starts with. Change it per chat any time.",
            Section::Chats => "What a chat shows, and when Mothr warns about a limit.",
            Section::Notifications => "Choose which notifications this computer shows while you work in other apps. Your phone and browser each have their own list, in their own settings.",
            Section::Repos => "Where Mothr looks for repos, and how chats use git in them.",
            Section::Remote => "Control every chat from your phone or another computer: answer questions, approve tools, start new chats.",
            Section::Screen => "How other computers’ screens look in the viewer. Turn sharing on for a computer on Remote in the sidebar.",
        }
    }

    /// The desktop's own settings are only on this computer; another one says what it is instead.
    fn available(self, local: bool) -> bool {
        match self {
            Section::Computer => !local,
            Section::Appearance | Section::Notifications | Section::Updates | Section::Hub => local,
            _ => true,
        }
    }

    fn first(local: bool) -> Self {
        if local { Section::Appearance } else { Section::Computer }
    }
}

/// Another section is on screen.
pub struct SectionChanged;

pub struct SettingsView {
    store: Entity<Store>,
    remote: RemoteController,
    updater: Entity<Updater>,
    alerts: Entity<Alerts>,
    tunnels: TunnelAvailability,
    section: Section,
    show_token: bool,
    scroll: ScrollHandle,
    /// Your own accent, as "#RRGGBB".
    accent_input: Entity<InputState>,
    /// The branches new chats should start from, separated by commas.
    base_input: Entity<InputState>,
    accounts: Entity<super::accounts::Accounts>,
    _subs: Vec<Subscription>,
}

impl EventEmitter<SectionChanged> for SettingsView {}

impl SettingsView {
    pub fn new(store: Entity<Store>, remote: RemoteController, updater: Entity<Updater>, alerts: Entity<Alerts>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let custom = store.read(cx).hub.settings().appearance.custom_accent.unwrap_or_default();
        let accent_input = cx.new(|cx| InputState::new(window, cx).placeholder("#8B7CF6").default_value(custom));
        let base = store.read(cx).hub.settings().base_branches.join(", ");
        let base_input = cx.new(|cx| InputState::new(window, cx).placeholder("main, dev").default_value(base));
        let subs = vec![
            cx.subscribe(&base_input, |this, input, ev: &InputEvent, cx| {
                if let InputEvent::Change = ev {
                    let list: Vec<String> = input.read(cx).value().split(',').map(|b| b.trim().to_string()).filter(|b| !b.is_empty()).collect();
                    this.update(cx, |s| s.base_branches = list);
                }
            }),
            cx.observe(&store, |_, _, cx| cx.notify()),
            cx.observe(&updater, |_, _, cx| cx.notify()),
            cx.subscribe(&accent_input, |this, input, ev: &InputEvent, cx| {
                if let InputEvent::Change = ev {
                    let text = input.read(cx).value().trim().to_string();
                    // Applied as soon as it reads as a color.
                    if let Some(hex) = parse_hex_color(&text) {
                        this.edit_appearance(cx, |a| {
                            a.accent = Accent::Custom;
                            a.custom_accent = Some(format!("#{hex:06X}"));
                        });
                    }
                }
            }),
        ];
        let hub = store.read(cx).hub.clone();
        let local = hub.is_local();
        let tunnels = if local { detect_tunnels() } else { hub.get::<TunnelAvailability>("/api/hub/tunnels", &[]).unwrap_or_default() };
        let accounts = cx.new(|cx| super::accounts::Accounts::new(store.clone(), cx));
        Self { accounts, store, remote, updater, alerts, tunnels, section: Section::first(local), show_token: false, scroll: ScrollHandle::new(), accent_input, base_input, _subs: subs }
    }

    pub fn section(&self) -> Section {
        self.section
    }

    /// Show `section`, or the first one when this computer doesn't have it.
    pub fn show(&mut self, section: Section, cx: &mut Context<Self>) {
        let local = self.store.read(cx).hub.is_local();
        let section = if section.available(local) { section } else { Section::first(local) };
        if section == self.section {
            return;
        }
        self.section = section;
        // A token shown on Remote doesn't stay readable for the next visit.
        self.show_token = false;
        self.scroll.set_offset(point(px(0.), px(0.)));
        cx.emit(SectionChanged);
        cx.notify();
    }

    fn settings(&self, cx: &App) -> Settings {
        self.store.read(cx).hub.settings()
    }

    fn update(&mut self, cx: &mut Context<Self>, f: impl FnOnce(&mut Settings)) {
        // The hub saves the settings, and starts or stops the phone server to match them.
        let hub = self.store.read(cx).hub.clone();
        let mut s = hub.settings();
        f(&mut s);
        hub.update_settings(s);
        cx.notify();
    }

    /// A row with a switch for one setting.
    fn toggle(&self, id: &'static str, title: &'static str, detail: &'static str, on: bool, set: fn(&mut Settings, bool), cx: &mut Context<Self>) -> AnyElement {
        let switch = Switch::new(id).checked(on).on_change(cx.listener(move |this, v: &bool, _, cx| {
            let v = *v;
            this.update(cx, |s| set(s, v))
        }));
        row(title, detail, switch, cx)
    }

    fn nav_item(&self, section: Section, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let pal = tokens::p(cx);
        let active = self.section == section;
        h_flex()
            .id(SharedString::from(format!("settings-{}", section.id())))
            .relative()
            .flex_none()
            .h(sz(30.))
            .px(sz(10.))
            .gap(sz(9.))
            .items_center()
            .rounded(sz(tokens::radius::MD))
            .cursor_pointer()
            .text_size(sz(tokens::text::BASE))
            .when(active, |d| d.bg(pal.surface_hover).text_color(pal.text).font_weight(FontWeight::MEDIUM))
            .when(!active, |d| d.text_color(pal.text_muted).hover(|d| d.bg(pal.surface_hover.opacity(0.6)).text_color(pal.text)))
            .on_click(cx.listener(move |this, _, _, cx| this.show(section, cx)))
            .child(icon(section.icon()).flex_none().size(sz(14.)).text_color(if active { pal.text } else { pal.text_faint }))
            .child(section.label())
    }

    /// The sections: a column beside the page, or in a narrow window rows above it.
    fn render_nav(&self, local: bool, beside: bool, cx: &mut Context<Self>) -> AnyElement {
        let pal = tokens::p(cx);
        let groups = Section::GROUPS.map(|(title, sections)| (title, sections.iter().copied().filter(|s| s.available(local)).collect::<Vec<_>>()));
        if !beside {
            let mut bar = h_flex().flex_none().flex_wrap().gap(sz(2.)).p(sz(8.)).border_b_1().border_color(pal.border);
            for section in groups.into_iter().flat_map(|(_, sections)| sections) {
                bar = bar.child(self.nav_item(section, cx));
            }
            return bar.into_any_element();
        }
        let mut list = v_flex().px(sz(8.)).pb(sz(16.)).gap(sz(1.));
        for (title, sections) in groups {
            list = list.child(div().px(sz(10.)).pt(sz(16.)).pb(sz(4.)).text_size(sz(tokens::text::XS)).font_weight(FontWeight::MEDIUM).text_color(pal.text_faint).child(title));
            for section in sections {
                list = list.child(self.nav_item(section, cx));
            }
        }
        v_flex()
            .flex_none()
            .w(sz(200.))
            .h_full()
            .border_r_1()
            .border_color(pal.border)
            .child(div().px(sz(18.)).pt(sz(20.)).text_size(sz(tokens::text::XL)).font_weight(FontWeight::SEMIBOLD).child("Settings"))
            .child(div().id("settings-nav").flex_1().min_h_0().overflow_y_scroll().child(list))
            .into_any_element()
    }
}

impl Render for SettingsView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let pal = tokens::p(cx);
        let s = self.settings(cx);
        let local = self.store.read(cx).hub.is_local();
        let beside = window.viewport_size().width >= sz(NAV_BESIDE_MIN_W);
        let section = self.section;
        let body = match section {
            Section::Computer => self.render_computer(cx),
            Section::Appearance => self.render_appearance(&s, cx),
            Section::Updates => self.render_updates(&s, cx),
            Section::Hub => self.render_hub(&s, cx),
            Section::Agents => self.render_agents(&s, cx),
            Section::NewChats => self.render_new_chats(&s, cx),
            Section::Chats => self.render_chats(&s, cx),
            Section::Notifications => self.render_notifications(&s, cx),
            Section::Repos => self.render_repos(&s, cx),
            Section::Remote => self.render_remote(&s, cx),
            Section::Screen => self.render_screen(&s, cx),
        };
        let page = v_flex()
            .w_full()
            .max_w(sz(780.))
            .mx_auto()
            .px(sz(if beside { 32. } else { 16. }))
            .py(sz(20.))
            .gap(sz(24.))
            .child(
                v_flex()
                    .gap(sz(2.))
                    .child(div().text_size(sz(tokens::text::XL)).font_weight(FontWeight::SEMIBOLD).child(section.label()))
                    .child(div().text_size(sz(tokens::text::BASE)).text_color(pal.text_muted).child(section.detail())),
            )
            .child(body);
        div()
            .size_full()
            .flex()
            .when(!beside, |d| d.flex_col())
            .child(self.render_nav(local, beside, cx))
            .child(div().id("settings-scroll").flex_1().min_w_0().min_h_0().overflow_y_scroll().track_scroll(&self.scroll).child(page))
    }
}

/// The groups of a section's page, one under the other.
fn groups() -> Div {
    v_flex().gap(sz(24.))
}

/// A titled part of a section's page. `detail` may be empty.
fn group(title: &'static str, detail: impl Into<SharedString>, body: impl IntoElement, cx: &App) -> Div {
    let pal = tokens::p(cx);
    let detail: SharedString = detail.into();
    v_flex()
        .gap(sz(8.))
        .child(
            v_flex()
                .child(div().text_size(sz(tokens::text::BASE)).font_weight(FontWeight::SEMIBOLD).child(title))
                .when(!detail.is_empty(), |d| d.child(div().text_size(sz(tokens::text::SM)).text_color(pal.text_muted).child(detail))),
        )
        .child(body)
}

/// A card of settings with a hairline between them.
fn rows(items: impl IntoIterator<Item = AnyElement>, cx: &App) -> Div {
    let pal = tokens::p(cx);
    card(cx).children(
        items
            .into_iter()
            .enumerate()
            .map(move |(i, item)| div().px(sz(16.)).py(sz(12.)).when(i > 0, |d| d.border_t_1().border_color(pal.border)).child(item)),
    )
}

/// What a setting is called, and what it does. `detail` may be empty.
fn label(title: impl Into<SharedString>, detail: impl Into<SharedString>, cx: &App) -> Div {
    let pal = tokens::p(cx);
    let detail: SharedString = detail.into();
    v_flex()
        .child(div().text_size(sz(tokens::text::BASE)).child(title.into()))
        .when(!detail.is_empty(), |d| d.child(div().text_size(sz(tokens::text::SM)).text_color(pal.text_muted).child(detail)))
}

/// One setting: its label on the left, its control on the right (below when there's no room).
fn row(title: impl Into<SharedString>, detail: impl Into<SharedString>, control: impl IntoElement, cx: &App) -> AnyElement {
    row_with(label(title, detail, cx), control)
}

/// Like [`row`], with a left side of its own.
fn row_with(left: impl IntoElement, control: impl IntoElement) -> AnyElement {
    h_flex()
        .flex_wrap()
        .items_center()
        .gap_x(sz(16.))
        .gap_y(sz(8.))
        .child(div().flex_1().min_w(sz(200.)).child(left))
        .child(div().flex_none().max_w_full().child(control))
        .into_any_element()
}

/// One setting whose control needs the whole width.
fn wide_row(title: &'static str, detail: &'static str, control: impl IntoElement, cx: &App) -> AnyElement {
    v_flex().gap(sz(10.)).child(label(title, detail, cx)).child(control).into_any_element()
}

#[cfg(test)]
mod tests {
    use super::Section;

    #[test]
    fn every_listed_section_opens_by_its_id() {
        for section in Section::GROUPS.iter().flat_map(|(_, sections)| sections.iter().copied()) {
            assert_eq!(Section::from_id(section.id()), Some(section));
        }
        assert_eq!(Section::from_id("nope"), None);
    }

    #[test]
    fn the_first_section_is_one_the_computer_has() {
        for local in [true, false] {
            assert!(Section::first(local).available(local));
        }
    }
}
