//! The frame around the screens: tabs, the screens opened on top of each other, sheets, Back,
//! and the wide layout, where the list stays beside what was opened from it.

use crate::chat::ChatPage;
use crate::hub::{Computers, ComputersEvent, Hub, HubEvent};
use crate::motion::{IN, Moving, OUT, Pull};
use crate::platform::{self, DeviceEvent, Insets};
use crate::prefs;
use crate::ui::*;
use crate::{artifact, chats, computers, files, new_chat, notifications, pair, projects, settings, side, terminal};
use gpui_kit::component::{Root, Theme, WindowExt as _, button::ButtonVariants as _, h_flex, notification::Notification, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use mothr_client::ConnectionState;
use mothr_core::*;
use mothr_ui::kit::*;
use mothr_ui::lightbox::{Lightbox, LightboxEvent, ViewImage};
use mothr_ui::tokens::{self, sz};
use std::collections::HashSet;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::Duration;

/// From this width on the list stays beside the screen opened from it, and from the second one a
/// chat's changes, terminal and the like open beside the chat.
const WIDE: f32 = 820.;
const WIDER: f32 = 1240.;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tab {
    Chats,
    Projects,
    Usage,
    Settings,
}

impl Tab {
    const ALL: [Self; 4] = [Self::Chats, Self::Projects, Self::Usage, Self::Settings];

    fn look(self) -> (&'static str, &'static str) {
        match self {
            Self::Chats => ("Chats", "message-square"),
            Self::Projects => ("Projects", "folder"),
            Self::Usage => ("Usage", "gauge"),
            Self::Settings => ("Settings", "settings-2"),
        }
    }
}

/// A screen that opens on top of a tab.
#[derive(Debug, Clone, PartialEq)]
pub enum Route {
    Chat(SessionId),
    New(new_chat::Start),
    Changes(SessionId),
    Files(SessionId),
    PullRequest(SessionId),
    Terminal(SessionId),
    Artifact(SessionId, EntryId),
    Subagents(SessionId),
    Project(PathBuf),
    Folder(PathBuf, String),
    File(PathBuf, String),
    PastChats,
    Computers,
    Notifications,
    News,
    Pair,
    /// A message written full screen.
    Editor,
}

impl Route {
    /// The chat whose transcript it needs.
    fn chat(&self) -> Option<SessionId> {
        match self {
            Self::Chat(id) | Self::Changes(id) | Self::Files(id) | Self::PullRequest(id) | Self::Terminal(id) | Self::Artifact(id, _) | Self::Subagents(id) => Some(*id),
            _ => None,
        }
    }

    /// It belongs beside its chat where there is room.
    fn is_side(&self) -> bool {
        matches!(self, Self::Changes(_) | Self::Files(_) | Self::PullRequest(_) | Self::Terminal(_) | Self::Artifact(..) | Self::Subagents(_))
    }
}

struct Page {
    route: Route,
    view: AnyView,
    /// Tells one opening from the next, so each eases in once.
    seq: usize,
}

struct Sheet {
    title: SharedString,
    view: AnyView,
    /// On its way in, or out once it was closed.
    moving: Option<Moving>,
    closing: bool,
    pull: Pull,
    /// Where it was let go of, while it returns to its place.
    from: f32,
    scroll: ScrollHandle,
}

/// What fills the screen of a phone: a page, or the tabs under all of them.
#[derive(Clone)]
enum Layer {
    Tabs,
    Page { view: AnyView, seq: usize },
}

impl Layer {
    fn seq(&self) -> usize {
        match self {
            Self::Tabs => 0,
            Self::Page { seq, .. } => *seq,
        }
    }
}

/// One layer giving way to another.
struct Turn {
    /// What was on screen.
    was: Layer,
    /// The new one comes over it; otherwise it goes off the new one.
    forward: bool,
    moving: Moving,
}

pub struct Shell {
    pub computers: Entity<Computers>,
    tab: Tab,
    /// The tabs of the computer on screen; made again for another one.
    tabs: Option<Tabs>,
    pages: Vec<Page>,
    /// What is on top, and how it got there while that is still to be seen.
    top: Layer,
    turn: Option<Turn>,
    /// Counts the times another tab was picked, so each one eases in.
    tab_seq: usize,
    sheet: Option<Sheet>,
    lightbox: Option<(Entity<Lightbox>, Subscription)>,
    insets: Insets,
    seq: usize,
    /// The chats whose transcripts were last asked for.
    open_chats: Vec<SessionId>,
    /// The open chats the computer has told of.
    listed: HashSet<SessionId>,
    _subs: Vec<Subscription>,
    _hub: Vec<Subscription>,
    _device: Task<()>,
}

struct Tabs {
    hub: Entity<Hub>,
    chats: Entity<chats::ChatsPage>,
    projects: Entity<projects::ProjectsPage>,
    usage: AnyView,
    settings: AnyView,
}

struct Nav(WeakEntity<Shell>);
impl Global for Nav {}

/// Do something with the shell once what is happening now is over.
fn with_shell(window: &mut Window, cx: &mut App, f: impl FnOnce(&mut Shell, &mut Window, &mut Context<Shell>) + 'static) {
    let shell = cx.global::<Nav>().0.clone();
    window.defer(cx, move |window, cx| {
        let _ = shell.update(cx, |s, cx| f(s, window, cx));
    });
}

/// The paired computers, while the app is up.
pub fn computers(cx: &App) -> Option<Entity<Computers>> {
    cx.global::<Nav>().0.upgrade().map(|s| s.read(cx).computers.clone())
}

pub fn open(route: Route, window: &mut Window, cx: &mut App) {
    with_shell(window, cx, move |s, window, cx| s.open(route, window, cx));
}

/// Open something from a tab: what was open from there goes.
pub fn open_only(route: Route, window: &mut Window, cx: &mut App) {
    with_shell(window, cx, move |s, window, cx| {
        s.pages.clear();
        s.open(route, window, cx);
    });
}

/// Put `route` in the place of the screen that is on top (a new chat becomes the chat).
pub fn replace(route: Route, window: &mut Window, cx: &mut App) {
    with_shell(window, cx, move |s, window, cx| {
        s.pages.pop();
        s.open(route, window, cx);
    });
}

/// Open a view made elsewhere, such as the full-screen editor of a composer.
pub fn open_view(route: Route, view: AnyView, window: &mut Window, cx: &mut App) {
    with_shell(window, cx, move |s, _, cx| s.push(route, view, cx));
}

pub fn back(window: &mut Window, cx: &mut App) {
    with_shell(window, cx, |s, window, cx| {
        s.go_back(window, cx);
    });
}

/// Close everything about a chat that is gone.
pub fn close_chat(id: SessionId, window: &mut Window, cx: &mut App) {
    with_shell(window, cx, move |s, _, cx| {
        s.pages.retain(|p| p.route.chat() != Some(id));
        s.pages_changed(cx);
    });
}

pub fn show_tab(tab: Tab, window: &mut Window, cx: &mut App) {
    with_shell(window, cx, move |s, _, cx| {
        s.pick_tab(tab);
        s.pages.clear();
        s.pages_changed(cx);
    });
}

pub fn open_sheet(title: impl Into<SharedString>, view: impl Into<AnyView>, window: &mut Window, cx: &mut App) {
    let (title, view) = (title.into(), view.into());
    with_shell(window, cx, move |s, window, cx| {
        window.blur(cx);
        s.sheet = Some(Sheet { title, view, moving: Some(Moving::new(IN)), closing: false, pull: Pull::default(), from: 0., scroll: ScrollHandle::new() });
        cx.notify();
    });
}

pub fn close_sheet(window: &mut Window, cx: &mut App) {
    with_shell(window, cx, |s, _, cx| {
        s.dismiss_sheet();
        cx.notify();
    });
}

/// A sheet that is only something to draw.
pub struct Drawn(Draw);

type Draw = Rc<dyn Fn(&mut Window, &mut App) -> AnyElement>;

pub fn drawn(cx: &mut App, f: impl Fn(&mut Window, &mut App) -> AnyElement + 'static) -> Entity<Drawn> {
    cx.new(|_| Drawn(Rc::new(f)))
}

impl Render for Drawn {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        (self.0)(window, cx)
    }
}

impl Shell {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let computers = cx.new(Computers::new);
        cx.set_global(Nav(cx.weak_entity()));
        let subs = vec![
            cx.observe(&computers, |_, _, cx| cx.notify()),
            cx.subscribe_in(&computers, window, |this, _, ev, window, cx| match ev {
                ComputersEvent::Switched => this.switched(window, cx),
            }),
            cx.observe_window_appearance(window, |_, window, cx| apply_look(window, cx)),
        ];
        let rx = platform::events();
        let device = cx.spawn_in(window, async move |this, cx| {
            while let Ok(ev) = rx.recv().await {
                if this.update_in(cx, |this, window, cx| this.on_device(ev, window, cx)).is_err() {
                    return;
                }
            }
        });
        let mut this = Self {
            computers,
            tab: Tab::Chats,
            tabs: None,
            pages: vec![],
            top: Layer::Tabs,
            turn: None,
            tab_seq: 0,
            sheet: None,
            lightbox: None,
            insets: Insets::default(),
            seq: 0,
            open_chats: vec![],
            listed: HashSet::new(),
            _subs: subs,
            _hub: vec![],
            _device: device,
        };
        this.switched(window, cx);
        this
    }

    fn hub(&self) -> Option<&Entity<Hub>> {
        self.tabs.as_ref().map(|t| &t.hub)
    }

    /// Another computer is on screen: its own tabs, and nothing open from the last one.
    fn switched(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.pages.clear();
        self.top = Layer::Tabs;
        self.turn = None;
        self.sheet = None;
        self.lightbox = None;
        self.open_chats.clear();
        self.listed.clear();
        self._hub.clear();
        self.tabs = self.computers.read(cx).current().map(|hub| {
            self._hub = vec![
                cx.observe(&hub, |this, hub, cx| {
                    // A chat deleted anywhere closes here. One that isn't there yet, opened from a
                    // notification before the computer answered, stays.
                    let store = &hub.read(cx).store;
                    if store.loaded {
                        let before = this.pages.len();
                        let listed = &mut this.listed;
                        this.pages.retain(|p| {
                            let Some(id) = p.route.chat() else { return true };
                            let here = store.sessions.contains_key(&id);
                            if here {
                                listed.insert(id);
                            }
                            here || !listed.contains(&id)
                        });
                        if this.pages.len() != before {
                            this.pages_changed(cx);
                        }
                    }
                    cx.notify();
                }),
                cx.subscribe_in(&hub, window, |_, _, ev, window, cx| {
                    if let HubEvent::Toasts(toasts) = ev {
                        for t in toasts {
                            let text = t.text.clone();
                            window.push_notification(
                                match t.level {
                                    NoticeLevel::Info => Notification::info(text),
                                    NoticeLevel::Warning => Notification::warning(text),
                                    NoticeLevel::Error => Notification::error(text),
                                },
                                cx,
                            );
                        }
                    }
                }),
            ];
            Tabs {
                chats: cx.new(|cx| chats::ChatsPage::new(hub.clone(), window, cx)),
                projects: cx.new(|cx| projects::ProjectsPage::new(hub.clone(), window, cx)),
                usage: cx.new(|cx| side::UsagePage::new(hub.clone(), cx)).into(),
                settings: cx.new(|cx| settings::SettingsPage::new(hub.clone(), self.computers.clone(), cx)).into(),
                hub,
            }
        });
        cx.notify();
    }

    fn on_device(&mut self, ev: DeviceEvent, window: &mut Window, cx: &mut Context<Self>) {
        match ev {
            DeviceEvent::Insets(insets) => {
                if self.insets != insets {
                    self.insets = insets;
                    Theme::update(cx, |t| t.notification.margins.top = px(insets.top + 12.));
                    cx.notify();
                }
            }
            DeviceEvent::Back => {
                self.go_back(window, cx);
            }
            DeviceEvent::Link(link) => crate::pair::ask(link, self.computers.clone(), window, cx),
            DeviceEvent::OpenChat { computer, chat } => {
                if !computer.is_empty() {
                    self.computers.update(cx, |c, cx| c.switch(&computer, cx));
                }
                // The switch, if there was one, is told of after this.
                if let Ok(id) = chat.parse::<SessionId>() {
                    self.tab = Tab::Chats;
                    open_only(Route::Chat(id), window, cx);
                }
            }
            DeviceEvent::Resumed => {
                self.computers.read(cx).resume(cx);
                crate::updates::updates(cx).update(cx, |u, cx| u.resumed(cx));
                cx.notify();
            }
            DeviceEvent::Watched => {
                if let Some(t) = &self.tabs {
                    t.hub.update(cx, |_, cx| cx.notify());
                }
            }
            DeviceEvent::Paused => {
                if let Some(t) = &self.tabs {
                    t.hub.update(cx, |_, cx| cx.notify());
                }
                new_chat::save_all(cx);
                self.computers.read(cx).pause(cx);
            }
            DeviceEvent::Notifications => {
                if let Some(t) = &self.tabs {
                    t.chats.update(cx, |_, cx| cx.notify());
                }
                cx.notify();
            }
            DeviceEvent::Failed(why) => crate::hub::fail(why, window, cx),
            DeviceEvent::FontScale(scale) => {
                cx.set_global(FontScale(scale));
                apply_look(window, cx);
            }
        }
    }

    fn pick_tab(&mut self, tab: Tab) {
        if self.tab != tab {
            self.tab = tab;
            self.tab_seq += 1;
        }
    }

    /// Have the sheet leave. Returns whether there was one to close.
    fn dismiss_sheet(&mut self) -> bool {
        let Some(sheet) = self.sheet.as_mut().filter(|s| !s.closing) else { return false };
        sheet.closing = true;
        sheet.from = sheet.pull.by;
        sheet.moving = Some(Moving::new(OUT));
        true
    }

    fn push(&mut self, route: Route, view: AnyView, cx: &mut Context<Self>) {
        self.seq += 1;
        self.sheet = None;
        self.pages.push(Page { route, view, seq: self.seq });
        self.pages_changed(cx);
    }

    fn open(&mut self, route: Route, window: &mut Window, cx: &mut Context<Self>) {
        // Already open: go back to it.
        if let Some(i) = self.pages.iter().position(|p| p.route == route) {
            self.pages.truncate(i + 1);
            self.sheet = None;
            self.pages_changed(cx);
            return;
        }
        // Beside a chat there is room for one thing.
        if route.is_side() && wider(window) && self.pages.last().is_some_and(|p| p.route.is_side()) {
            self.pages.pop();
        }
        let view: AnyView = match (&route, self.hub().cloned()) {
            (Route::Pair, _) => cx.new(|cx| pair::PairPage::new(self.computers.clone(), window, cx)).into(),
            (Route::Computers, _) => cx.new(|cx| computers::ComputersPage::new(self.computers.clone(), cx)).into(),
            (Route::Notifications, _) => cx.new(|_| notifications::NotificationsPage).into(),
            (_, None) => return,
            (Route::Chat(id), Some(hub)) => cx.new(|cx| ChatPage::new(*id, hub, window, cx)).into(),
            (Route::New(start), Some(hub)) => cx.new(|cx| new_chat::NewChatPage::new(start.clone(), hub, window, cx)).into(),
            (Route::Changes(id), Some(hub)) => cx.new(|cx| side::ChangesPage::new(*id, hub, window, cx)).into(),
            (Route::Files(id), Some(hub)) => cx.new(|cx| side::FilesPage::new(*id, hub, window, cx)).into(),
            (Route::PullRequest(id), Some(hub)) => cx.new(|cx| side::PrPage::new(*id, hub, window, cx)).into(),
            (Route::Terminal(id), Some(hub)) => cx.new(|cx| terminal::TerminalPage::new(*id, hub, window, cx)).into(),
            (Route::Artifact(id, entry), Some(hub)) => cx.new(|cx| artifact::ArtifactPage::new(*id, entry.clone(), hub, cx)).into(),
            (Route::Subagents(id), Some(hub)) => cx.new(|cx| side::SubagentsPage::new(*id, hub, cx)).into(),
            (Route::Project(path), Some(hub)) => cx.new(|cx| projects::ProjectPage::new(path.clone(), hub, window, cx)).into(),
            (Route::Folder(project, dir), Some(hub)) => cx.new(|cx| files::FolderPage::new(project.clone(), dir.clone(), hub, window, cx)).into(),
            (Route::File(project, path), Some(hub)) => cx.new(|cx| files::FilePage::new(project.clone(), path.clone(), hub, window, cx)).into(),
            (Route::News, Some(hub)) => cx.new(|cx| notifications::NewsPage::new(hub, cx)).into(),
            (Route::PastChats, Some(hub)) => cx.new(|cx| side::PastPage::new(hub, window, cx)).into(),
            (Route::Editor, _) => return,
        };
        self.push(route, view, cx);
    }

    /// Ask for the transcripts of the chats that are on screen, and turn to what is on top now.
    fn pages_changed(&mut self, cx: &mut Context<Self>) {
        let top = self.pages.last().map_or(Layer::Tabs, |p| Layer::Page { view: p.view.clone(), seq: p.seq });
        if top.seq() != self.top.seq() {
            // Pages are numbered as they open, so a lower number was there before.
            let forward = top.seq() > self.top.seq();
            let was = std::mem::replace(&mut self.top, top);
            self.turn = Some(Turn { was, forward, moving: Moving::new(if forward { IN } else { OUT }) });
        }
        let mut ids: Vec<SessionId> = vec![];
        for id in self.pages.iter().filter_map(|p| p.route.chat()) {
            if !ids.contains(&id) {
                ids.push(id);
            }
        }
        if ids != self.open_chats {
            self.open_chats = ids.clone();
            if let Some(hub) = self.hub().cloned() {
                hub.update(cx, |h, cx| {
                    h.client.open_chats(ids);
                    h.refresh(cx);
                });
            }
        }
        cx.notify();
    }

    /// Whether there was somewhere to go.
    fn go_back(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if window.has_active_dialog(cx) {
            window.close_dialog(cx);
        } else if self.lightbox.take().is_some() || self.dismiss_sheet() {
            cx.notify();
        } else if self.pages.pop().is_some() {
            window.blur(cx);
            self.pages_changed(cx);
        } else if self.tab != Tab::Chats {
            self.pick_tab(Tab::Chats);
            cx.notify();
        } else {
            return false;
        }
        true
    }

    fn show_image(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        let Some(hub) = self.hub().cloned() else { return };
        // The chat's other pictures are a swipe away.
        let mut images = self
            .pages
            .iter()
            .rev()
            .find_map(|p| if let Route::Chat(id) = p.route { Some(id) } else { None })
            .and_then(|id| hub.read(cx).session(id))
            .map(chat_images)
            .unwrap_or_default();
        let index = images.iter().position(|p| *p == path).unwrap_or_else(|| {
            images = vec![path];
            0
        });
        let view = cx.new(|cx| Lightbox::new(images, index, Rc::new(move |p, cx| Hub::picture(&hub, p, cx)), cx));
        view.update(cx, |v, cx| v.focus(window, cx));
        let sub = cx.subscribe(&view, |this, _, ev, cx| match ev {
            LightboxEvent::Close => {
                this.lightbox = None;
                cx.notify();
            }
        });
        self.lightbox = Some((view, sub));
        cx.notify();
    }

    fn tab_view(&self) -> AnyElement {
        match &self.tabs {
            None => div().into_any_element(),
            Some(t) => match self.tab {
                Tab::Chats => t.chats.clone().into_any_element(),
                Tab::Projects => t.projects.clone().into_any_element(),
                Tab::Usage => t.usage.clone().into_any_element(),
                Tab::Settings => t.settings.clone().into_any_element(),
            },
        }
    }

    fn render_tabs(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let pal = tokens::p(cx);
        let waiting = self.hub().map_or(0, |h| h.read(cx).conn.needs_you);
        let mut bar = h_flex().flex_none().w_full().h(sz(60.)).items_center().border_t_1().border_color(pal.border).bg(pal.chrome);
        for tab in Tab::ALL {
            let (label, icon_name) = tab.look();
            let on = self.tab == tab;
            let color = if on { pal.text } else { pal.text_faint };
            bar = bar.child(
                v_flex()
                    .id(label)
                    .flex_1()
                    .h_full()
                    .items_center()
                    .justify_center()
                    .gap(sz(3.))
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.pick_tab(tab);
                        cx.notify();
                    }))
                    .child(
                        div()
                            .relative()
                            .px(sz(16.))
                            .py(sz(4.))
                            // The pill grows out of the picture of the tab that was picked.
                            .when(on, |d| {
                                let pill = div().absolute().top_0().bottom_0().rounded_full().bg(pal.brand_soft);
                                d.child(if self.tab_seq == 0 {
                                    pill.left_0().right_0().into_any_element()
                                } else {
                                    let ease = Animation::new(tokens::motion::BASE).with_easing(ease_out_quint());
                                    pill.with_animation(("tab-pill", self.tab_seq), ease, |d, t| d.left(sz(16. * (1. - t))).right(sz(16. * (1. - t))).opacity(t)).into_any_element()
                                })
                            })
                            .child(icon(icon_name).size(sz(21.)).text_color(if on { pal.brand } else { color }))
                            .when(tab == Tab::Chats && waiting > 0, |d| {
                                d.child(
                                    div()
                                        .absolute()
                                        .top(sz(-2.))
                                        .right(sz(2.))
                                        .min_w(sz(16.))
                                        .h(sz(16.))
                                        .px(sz(4.))
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .rounded_full()
                                        .bg(pal.warning)
                                        .text_size(sz(10.5))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(pal.bg)
                                        .child(waiting.to_string()),
                                )
                            }),
                    )
                    .child(div().text_size(sz(tokens::text::XS)).font_weight(FontWeight::MEDIUM).text_color(color).child(label)),
            );
        }
        bar
    }

    /// Says why nothing is moving while the computer can't be reached.
    fn render_link(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let hub = self.hub()?;
        let h = hub.read(cx);
        let pal = tokens::p(cx);
        let text = match h.conn.state {
            ConnectionState::Connected | ConnectionState::Unauthorized => return None,
            ConnectionState::Connecting if !h.conn.loaded => return None,
            ConnectionState::Connecting | ConnectionState::Idle => "Connecting…".to_string(),
            ConnectionState::Reconnecting => h.conn.message.clone().unwrap_or_else(|| "Reconnecting…".into()),
        };
        let client = h.client.clone();
        Some(
            h_flex()
                .id("link")
                .flex_none()
                .w_full()
                .px(sz(16.))
                .py(sz(7.))
                .gap(sz(8.))
                .items_center()
                .bg(pal.warning.opacity(0.10))
                .text_size(sz(tokens::text::SM))
                .text_color(pal.warning)
                .on_click(move |_, _, _| client.reconnect_now())
                .child(icon("wifi-off").flex_none().size(sz(14.)))
                .child(div().flex_1().min_w_0().child(text))
                .child(div().flex_none().font_weight(FontWeight::MEDIUM).child("Retry"))
                .into_any_element(),
        )
    }

    /// A page beside others, where there is room: it eases into its place.
    fn render_page(&self, page: &Page) -> AnyElement {
        div()
            .size_full()
            .relative()
            .child(page.view.clone())
            .with_animation(("page", page.seq), Animation::new(Duration::from_millis(220)).with_easing(ease_out_quint()), |d, t| d.opacity(0.2 + 0.8 * t).left(px((1. - t) * 24.)))
            .into_any_element()
    }

    /// The room a screen has inside the system's bars.
    fn inset(&self, ground: Hsla) -> Div {
        let i = self.insets;
        div().size_full().bg(ground).pt(px(i.top)).pl(px(i.left)).pr(px(i.right)).pb(px(i.bottom.max(i.keyboard)))
    }

    /// One layer of a phone's screen, edge to edge, so the strip under the status bar moves along.
    fn render_layer(&self, layer: &Layer, cx: &mut Context<Self>) -> AnyElement {
        let pal = tokens::p(cx);
        let link = self.render_link(cx);
        match layer {
            Layer::Page { view, .. } => self.inset(pal.bg).child(v_flex().size_full().children(link).child(div().flex_1().min_h_0().child(view.clone()))),
            Layer::Tabs => {
                let tab = div().size_full().relative().child(self.tab_view());
                let tab = if self.tab_seq == 0 {
                    tab.into_any_element()
                } else {
                    let ease = Animation::new(tokens::motion::BASE).with_easing(ease_out_quint());
                    tab.with_animation(("tab", self.tab_seq), ease, |d, t| d.opacity(t).top(px((1. - t) * 10.))).into_any_element()
                };
                self.inset(pal.chrome).child(
                    v_flex()
                        .size_full()
                        .children(link)
                        .child(div().flex_1().min_h_0().child(tab))
                        .when(self.insets.keyboard == 0., |d| d.child(self.render_tabs(cx))),
                )
            }
        }
        .into_any_element()
    }

    /// What is on top on a phone, or the turn to it.
    fn render_layers(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let step = self.turn.as_mut().and_then(|t| t.moving.step(window, cx));
        let Some(t) = step else {
            self.turn = None;
            return self.render_layer(&self.top, cx);
        };
        let Some(Turn { was, forward, .. }) = &self.turn else { return div().into_any_element() };
        let (under, over) = if *forward { (was, &self.top) } else { (&self.top, was) };
        // How much of the screen the upper one covers.
        let cover = if *forward { t } else { 1. - t };
        let width = window.viewport_size().width;
        let pal = tokens::p(cx);
        let (under, over) = (self.render_layer(under, cx), self.render_layer(over, cx));
        let place = |el: AnyElement, x: Pixels| div().absolute().top_0().left(x).size_full().child(el);
        div()
            .size_full()
            .relative()
            .overflow_hidden()
            .child(place(under, width * -0.24 * cover))
            .child(div().absolute().inset_0().bg(black().opacity(if pal.dark { 0.45 } else { 0.16 } * cover)))
            .child(place(over, width * (1. - cover)))
            // Nothing is tapped on the way.
            .child(div().absolute().inset_0().occlude())
            .into_any_element()
    }

    fn render_sheet(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let pal = tokens::p(cx);
        let (room, wide) = (window.viewport_size(), wide(window));
        let sheet = self.sheet.as_mut()?;
        let step = sheet.moving.as_mut().and_then(|m| m.step(window, cx));
        if step.is_none() {
            if sheet.closing {
                self.sheet = None;
                return None;
            }
            sheet.moving = None;
            sheet.from = 0.;
        }
        // How far below its place it is: a way that is as long as the sheet can be high, or back
        // from where the finger left it.
        let high = f32::from(room.height) * 0.86;
        let (below, dim) = match (step, sheet.closing) {
            (Some(t), true) => (sheet.from + (high - sheet.from) * t, 1. - t),
            (Some(t), false) if sheet.from > 0. => (sheet.from * (1. - t), 1.),
            (Some(t), false) => (high * (1. - t), t),
            (None, _) => (sheet.pull.by, 1. - (sheet.pull.by / high).min(1.)),
        };
        let pulled = cx.listener(|this, ev: &ScrollEvent, window, cx| {
            let Some(sheet) = this.sheet.as_mut().filter(|s| !s.closing) else { return };
            let dy = f32::from(ev.delta.pixel_delta(window.line_height()).y);
            let at_top = sheet.scroll.offset().y >= px(0.);
            if ev.touch_phase == TouchPhase::Started {
                sheet.pull.grab();
            }
            if sheet.pull.drag(dy, at_top) {
                sheet.scroll.set_offset(point(px(0.), px(0.)));
                cx.notify();
            }
            if !matches!(ev.touch_phase, TouchPhase::Ended | TouchPhase::Cancelled) {
                return;
            }
            let go = sheet.pull.release();
            if sheet.pull.by > 0. {
                if go {
                    this.dismiss_sheet();
                } else {
                    sheet.from = sheet.pull.by;
                    sheet.pull = Pull::default();
                    sheet.moving = Some(Moving::new(OUT));
                }
                cx.notify();
            }
        });
        let bottom = self.insets.bottom.max(self.insets.keyboard);
        let card = v_flex()
            .id("sheet")
            .w_full()
            .max_h(room.height * 0.86)
            .bg(pal.raised)
            .border_color(pal.border_strong)
            .map(|d| if wide { d.max_w(sz(460.)).rounded(sz(tokens::radius::XL)).border_1() } else { d.rounded_t(sz(24.)).pb(px(bottom)) })
            .shadow(tokens::shadow_lg(&pal))
            .when(!wide, |d| d.child(div().flex_none().mx_auto().mt(sz(10.)).w(sz(36.)).h(sz(5.)).rounded_full().bg(pal.border_strong)))
            .child(
                h_flex()
                    .flex_none()
                    .pl(sz(20.))
                    .pr(sz(10.))
                    .h(sz(54.))
                    .items_center()
                    .child(div().flex_1().min_w_0().truncate().text_size(sz(tokens::text::XL)).font_weight(FontWeight::SEMIBOLD).child(sheet.title.clone()))
                    .child(icon_button("close-sheet", "x").text_color(pal.text_muted).on_click(|_, window, cx| close_sheet(window, cx))),
            )
            .child(div().id("sheet-body").flex_1().min_h_0().overflow_y_scroll().track_scroll(&sheet.scroll).px(sz(2.)).pb(sz(12.)).child(sheet.view.clone()));
        Some(
            div()
                .id("sheet-backdrop")
                .absolute()
                .inset_0()
                .occlude()
                .flex()
                .flex_col()
                .map(|d| if wide { d.items_center().justify_center() } else { d.justify_end() })
                .bg(black().opacity(0.45 * dim))
                // Here and not on the sheet: a scroll counts as where the finger came down, which the
                // sheet leaves as it follows.
                .when(!wide, |d| d.on_scroll(pulled))
                .on_click(|_, window, cx| close_sheet(window, cx))
                // A tap on the sheet is not one beside it.
                .child(div().id("sheet-hold").w_full().when(wide, |d| d.max_w(sz(460.))).relative().top(px(below)).on_click(|_, _, cx| cx.stop_propagation()).child(card))
                .into_any_element(),
        )
    }
}

fn wide(window: &Window) -> bool {
    window.viewport_size().width >= sz(WIDE)
}

fn wider(window: &Window) -> bool {
    window.viewport_size().width >= sz(WIDER)
}

/// The pictures of a chat, in order.
fn chat_images(s: &SessionState) -> Vec<PathBuf> {
    s.entries
        .iter()
        .filter_map(|e| if let Entry::User { attachments, .. } = e { Some(attachments) } else { None })
        .flatten()
        .map(|a| a.path.clone())
        .filter(|p| mothr_ui::message::is_image(p))
        .collect()
}

struct FontScale(f32);
impl Global for FontScale {}

/// How much larger than on a desktop everything is at 100%: chats read at 17 points, like the
/// text of the phone's own apps.
const BASE_SCALE: f32 = 1.18;

/// Apply the theme and the text size the user chose, on top of the device's.
pub fn apply_look(window: &mut Window, cx: &mut App) {
    let (theme, scale) = (prefs::prefs(cx).theme, prefs::prefs(cx).scale);
    let device = cx.try_global::<FontScale>().map_or(1., |s| s.0);
    tokens::set_scale(BASE_SCALE * scale * device);
    mothr_ui::theme::apply_preference(theme, window, cx);
}

impl Render for Shell {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let pal = tokens::p(cx);
        let has_dialog = window.has_active_dialog(cx);
        platform::set_can_go_back(has_dialog || self.lightbox.is_some() || self.sheet.is_some() || !self.pages.is_empty() || self.tab != Tab::Chats, cx);
        platform::platform(cx).waiting(self.computers.read(cx).list.iter().map(|h| h.read(cx).conn.needs_you).sum());

        let unauthorized = self.hub().is_some_and(|h| h.read(cx).conn.state == ConnectionState::Unauthorized);
        let content: AnyElement = if self.tabs.is_none() || (unauthorized && self.pages.is_empty() && self.tab == Tab::Chats) {
            // Nothing to show before a computer is paired, except what pairing opens.
            self.turn = None;
            match self.pages.last() {
                Some(p) => self.inset(pal.bg).child(self.render_page(p)),
                None => self.inset(pal.chrome).child(pair::welcome(unauthorized, self.computers.clone(), cx)),
            }
            .into_any_element()
        } else if wide(window) {
            self.turn = None;
            let link = self.render_link(cx);
            let side = (self.pages.len() > 1 && wider(window)).then(|| self.pages.last()).flatten().filter(|p| p.route.is_side());
            let main = match side {
                Some(_) => self.pages.get(self.pages.len() - 2),
                None => self.pages.last(),
            };
            let columns = h_flex()
                .size_full()
                .items_stretch()
                .child(
                    v_flex()
                        .flex_none()
                        .w(sz(330.))
                        .h_full()
                        .border_r_1()
                        .border_color(pal.border)
                        .bg(pal.chrome)
                        .child(div().flex_1().min_h_0().child(self.tab_view()))
                        .child(self.render_tabs(cx)),
                )
                .child(v_flex().flex_1().min_w_0().h_full().bg(pal.bg).children(link).child(div().flex_1().min_h_0().child(match main {
                    Some(p) => self.render_page(p),
                    None => nothing_open(cx),
                })))
                .when_some(side, |d, p| d.child(div().flex_none().w(relative(0.40)).h_full().border_l_1().border_color(pal.border).child(self.render_page(p))));
            self.inset(pal.chrome).child(columns).into_any_element()
        } else {
            self.render_layers(window, cx)
        };
        let sheet = self.render_sheet(window, cx);
        let i = self.insets;
        div()
            .size_full()
            .relative()
            .bg(pal.chrome)
            .text_color(pal.text)
            .text_size(sz(tokens::text::BASE))
            .font_family(tokens::FONT_UI)
            .on_action(cx.listener(|this, a: &ViewImage, window, cx| this.show_image(a.path.clone(), window, cx)))
            .child(content)
            .children(sheet)
            .when_some(self.lightbox.as_ref(), |d, (l, _)| d.child(div().absolute().inset_0().pt(px(i.top)).pb(px(i.bottom)).bg(black()).child(l.clone())))
            .when(tokens::touch(), |d| d.child(clear_hover_after_touch()).child(hold_to_select()))
    }
}

/// The room beside the list while nothing is open.
fn nothing_open(cx: &App) -> AnyElement {
    let pal = tokens::p(cx);
    v_flex()
        .size_full()
        .items_center()
        .justify_center()
        .gap(sz(14.))
        .child(logo_mark(44., &pal))
        .child(div().text_color(pal.text_muted).child("Pick a chat, or start one."))
        .child(
            gpui_kit::component::button::Button::new("start-one")
                .primary()
                .icon(icon("plus"))
                .tappable().label("New chat")
                .on_click(|_, window, cx| open_only(Route::New(new_chat::Start::default()), window, cx)),
        )
        .into_any_element()
}

/// The app's one window.
pub fn root(window: &mut Window, cx: &mut App) -> Entity<Root> {
    apply_look(window, cx);
    let shell = cx.new(|cx| Shell::new(window, cx));
    cx.new(|cx| Root::new(shell, window, cx))
}
