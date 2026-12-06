//! A chat in a window of its own: the chat and nothing else.

use super::chat::{ChatEvent, ChatView};
use super::tokens::{self, sz};
use crate::store::{Store, StoreEvent};
use gpui_kit::component::{ActiveTheme as _, TitleBar};
use gpui_kit::*;
use mothr_core::*;

pub struct DetachedChat {
    store: Entity<Store>,
    chat: Entity<ChatView>,
    id: SessionId,
    _subs: Vec<Subscription>,
}

impl DetachedChat {
    fn new(store: Entity<Store>, id: SessionId, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut this = Self { store: store.clone(), chat: cx.new(|cx| ChatView::new(id, store.clone(), window, cx)), id, _subs: vec![] };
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
                this.id = *id;
                let store = this.store.clone();
                this.chat = cx.new(|cx| ChatView::new(*id, store, window, cx));
                this.watch(window, cx);
                this.retitle(window, cx);
                cx.notify();
            }
        }));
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
