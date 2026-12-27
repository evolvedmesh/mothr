//! A chat in a window of its own: the chat and nothing else.

use super::chat::{ChatEvent, ChatView};
use super::palette::{self, Commands, Host, Open, Sources};
use super::tokens::{self, sz};
use crate::store::{Store, StoreEvent};
use gpui_kit::component::{ActiveTheme as _, TitleBar};
use gpui_kit::*;
use mothr_core::*;

pub struct DetachedChat {
    store: Entity<Store>,
    chat: Entity<ChatView>,
    id: SessionId,
    /// The command palette, while it is open.
    palette: Option<Open>,
    _subs: Vec<Subscription>,
}

impl DetachedChat {
    fn new(store: Entity<Store>, id: SessionId, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut this = Self { store: store.clone(), chat: cx.new(|cx| ChatView::new(id, store.clone(), window, cx)), id, palette: None, _subs: vec![] };
        palette::register(&cx.entity(), window, cx);
        this.watch(window, cx);
        // A chat that is deleted takes its window along.
        this._subs.push(cx.subscribe_in(&store, window, |this, _, ev: &StoreEvent, window, _| {
            if let StoreEvent::Removed(id) = ev
                && *id == this.id
            {
                window.remove_window();
            }
        }));
        this.retitle(window, cx);
        this
    }

    fn watch(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let chat = self.chat.clone();
        self._subs.push(cx.subscribe_in(&chat, window, |this, _, ev: &ChatEvent, window, cx| {
            // The editor brings its own title bar.
            if let ChatEvent::Editor = ev {
                cx.notify();
            }
            // Another chat from this one (a subagent, the orchestrator) takes this window's place.
            if let ChatEvent::Open(id) = ev {
                this.show(*id, window, cx);
            }
        }));
    }

    fn show(&mut self, id: SessionId, window: &mut Window, cx: &mut Context<Self>) {
        self.id = id;
        let store = self.store.clone();
        self.chat = cx.new(|cx| ChatView::new(id, store, window, cx));
        self.watch(window, cx);
        self.retitle(window, cx);
        cx.notify();
    }

    fn retitle(&self, window: &mut Window, cx: &App) {
        let title = self.store.read(cx).session(self.id).map(|s| s.meta.title.clone()).unwrap_or_else(|| "Chat".into());
        window.set_window_title(&format!("{title} — Mothr"));
    }
}

impl Render for DetachedChat {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let rem = sz(16.);
        if window.rem_size() != rem {
            window.set_rem_size(rem);
        }
        self.retitle(window, cx);
        let theme = cx.theme().clone();
        let _ = tokens::p(cx);
        let client_drawn = matches!(window.window_decorations(), Decorations::Client { .. });
        let strip = (cfg!(target_os = "macos") || client_drawn) && self.chat.read(cx).editor().is_none();
        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(theme.background)
            .text_color(theme.foreground)
            .font_family(theme.font_family.clone())
            .when(strip, |d| d.child(TitleBar::new()))
            .child(div().flex_1().min_h_0().child(self.chat.clone()))
            .children(self.palette.as_ref().map(Open::element))
    }
}

/// The palette of this window is about its chat, and what a window does.
impl Host for DetachedChat {
    fn palette(&mut self) -> &mut Option<Open> {
        &mut self.palette
    }

    fn sources(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Sources {
        let mut commands = Commands::default();
        ChatView::commands(&self.chat, &mut commands, window, cx);
        palette::window_commands(&mut commands, window, cx);
        commands.add("Window", "Close", |window, _| window.remove_window());
        let mut chats = Commands::default();
        let me = cx.entity();
        for (_, meta) in super::shell::chats_of(&self.store, cx) {
            let id = meta.id;
            chats.item(&me, meta.title.clone(), move |this, window, cx| this.show(id, window, cx)).detail(super::shell::chat_line(&meta, None)).icon(super::shell::chat_icon(&meta)).on(id == self.id);
        }
        Sources { commands, chats, repos: None }
    }
}

use gpui_kit::prelude::FluentBuilder as _;

/// Open chat `id` in a window of its own.
pub fn open(store: Entity<Store>, id: SessionId, cx: &mut App) {
    let mut size = size(px(900.), px(760.));
    if let Some(d) = cx.primary_display() {
        size.width = size.width.min(d.bounds().size.width * 0.8);
        size.height = size.height.min(d.bounds().size.height * 0.9);
    }
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds::centered(None, size, cx))),
        window_min_size: Some(gpui_kit::size(px(420.), px(420.))),
        app_id: Some("dev.mothr.Mothr".into()),
        #[cfg(target_os = "linux")]
        window_decorations: Some(WindowDecorations::Client),
        ..TitleBar::window_options()
    };
    if let Err(e) = gpui_kit::open_window(options, cx, move |window, cx| cx.new(|cx| DetachedChat::new(store, id, window, cx))) {
        tracing::warn!("couldn't open a chat window: {e}");
    }
}
