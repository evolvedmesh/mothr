//! Chats side by side: what a dragged chat looks like, and the chat switcher that does the same
//! from the keyboard (Ctrl+\).

use super::kit::*;
use super::tokens::{self, sz};
use crate::store::Store;
use gpui_kit::component::{ActiveTheme as _, Sizable as _, h_flex, input::{Input, InputEvent, InputState}, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use mothr_core::*;

actions!(chat_switcher, [SelectNext, SelectPrev, Confirm, Dismiss]);

pub fn init(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("down", SelectNext, Some("ChatSwitcher")),
        KeyBinding::new("up", SelectPrev, Some("ChatSwitcher")),
        KeyBinding::new("ctrl-n", SelectNext, Some("ChatSwitcher")),
        KeyBinding::new("ctrl-p", SelectPrev, Some("ChatSwitcher")),
        KeyBinding::new("enter", Confirm, Some("ChatSwitcher")),
        KeyBinding::new("escape", Dismiss, Some("ChatSwitcher")),
    ]);
}

/// A chat being dragged from the sidebar (or a pane) to open it beside the one on screen.
#[derive(Clone)]
pub struct DraggedChat {
    pub id: SessionId,
    pub title: SharedString,
    pub agent: AgentKind,
}

impl Render for DraggedChat {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let pal = tokens::p(cx);
        h_flex()
            .gap(sz(8.))
            .items_center()
            .pl(sz(8.))
            .pr(sz(12.))
            .h(sz(34.))
            .max_w(sz(280.))
            .rounded(sz(tokens::radius::MD))
            .border_1()
            .border_color(pal.brand.opacity(0.5))
            .bg(pal.raised)
            .shadow(tokens::shadow_lg(&pal))
            .child(agent_avatar(self.agent, 20.))
            .child(div().min_w_0().truncate().text_size(sz(tokens::text::BASE)).child(self.title.clone()))
    }
}

pub enum SwitcherEvent {
    Picked(SessionId),
    Dismiss,
}

impl EventEmitter<SwitcherEvent> for ChatSwitcher {}

/// Find a chat by title or repo, to open it beside the current one.
pub struct ChatSwitcher {
    store: Entity<Store>,
    input: Entity<InputState>,
    /// Chats already on screen, left out.
    skip: Vec<SessionId>,
    hits: Vec<SessionMeta>,
    selected: usize,
    scroll: ScrollHandle,
    _sub: Subscription,
}

impl ChatSwitcher {
    pub fn new(store: Entity<Store>, skip: Vec<SessionId>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let input = cx.new(|cx| InputState::new(window, cx).placeholder("Open a chat beside this one…"));
        let sub = cx.subscribe(&input, |this, input, ev: &InputEvent, cx| match ev {
            InputEvent::Change => {
                let q = input.read(cx).value().to_string();
                this.search(&q, cx);
            }
            InputEvent::PressEnter { .. } => this.confirm(cx),
            _ => {}
        });
        let mut this = Self { store, input, skip, hits: vec![], selected: 0, scroll: ScrollHandle::new(), _sub: sub };
        this.search("", cx);
        this
    }

    pub fn focus(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.input.update(cx, |i, cx| i.focus(window, cx));
    }

    fn search(&mut self, q: &str, cx: &mut Context<Self>) {
        let words: Vec<String> = q.split_whitespace().map(str::to_lowercase).collect();
        let mut hits: Vec<SessionMeta> = self
            .store
            .read(cx)
            .sessions
            .iter()
            .map(|s| &s.meta)
            .filter(|m| m.kind != SessionKind::Design && !self.skip.contains(&m.id))
            .filter(|m| {
                let hay = format!("{} {}", m.title, m.projects_label()).to_lowercase();
                words.iter().all(|w| hay.contains(w))
            })
            .cloned()
            .collect();
        // Subagents after their orchestrators' level; running and recent first.
        hits.sort_by_key(|m| (m.parent.is_some(), std::cmp::Reverse(m.status.is_live()), std::cmp::Reverse(m.updated_at)));
        hits.truncate(60);
        self.hits = hits;
        self.selected = 0;
        self.scroll.scroll_to_item(0);
        cx.notify();
    }

    fn confirm(&mut self, cx: &mut Context<Self>) {
        if let Some(m) = self.hits.get(self.selected) {
            cx.emit(SwitcherEvent::Picked(m.id));
        }
    }
}

impl Render for ChatSwitcher {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let pal = tokens::p(cx);
        let mut list = v_flex().gap(sz(1.)).p_1();
        for (i, m) in self.hits.iter().enumerate() {
            let selected = i == self.selected;
            let id = m.id;
            list = list.child(
                h_flex()
                    .id(ElementId::Name(format!("switch-{id}").into()))
                    .px_3()
                    .py(sz(7.))
                    .gap_3()
                    .rounded(sz(8.))
                    .items_center()
                    .cursor_pointer()
                    .when(selected, |d| d.bg(theme.list_active))
                    .hover(|d| d.bg(theme.list_hover))
                    .on_click(cx.listener(move |_, _, _, cx| cx.emit(SwitcherEvent::Picked(id))))
                    .child(agent_avatar(m.agent, 26.))
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .child(div().text_sm().truncate().child(m.title.clone()))
                            .child(div().text_xs().truncate().text_color(theme.muted_foreground).child(format!("{} · {}", m.projects_label(), if m.parent.is_some() { "subagent" } else { m.status.label() }))),
                    )
                    .child(status_dot(ElementId::Name(format!("sw-dot-{id}").into()), &m.status, cx)),
            );
        }
        if self.hits.is_empty() {
            list = list.child(div().p_6().text_sm().text_color(theme.muted_foreground).text_center().child("No other chats match"));
        }
        v_flex()
            .key_context("ChatSwitcher")
            .on_action(cx.listener(|this, _: &SelectNext, _, cx| {
                if !this.hits.is_empty() {
                    this.selected = (this.selected + 1) % this.hits.len();
                    this.scroll.scroll_to_item(this.selected);
                    cx.notify();
                }
            }))
            .on_action(cx.listener(|this, _: &SelectPrev, _, cx| {
                if !this.hits.is_empty() {
                    this.selected = (this.selected + this.hits.len() - 1) % this.hits.len();
                    this.scroll.scroll_to_item(this.selected);
                    cx.notify();
                }
            }))
            .on_action(cx.listener(|this, _: &Confirm, _, cx| this.confirm(cx)))
            .on_action(cx.listener(|_, _: &Dismiss, _, cx| cx.emit(SwitcherEvent::Dismiss)))
            .w(sz(560.))
            .max_h(sz(480.))
            .rounded(sz(tokens::radius::XL))
            .border_1()
            .border_color(pal.border_strong)
            .bg(pal.raised)
            .shadow(tokens::shadow_lg(&pal))
            .overflow_hidden()
            .child(h_flex().p_2().border_b_1().border_color(theme.border).child(div().flex_1().child(Input::new(&self.input).appearance(false).prefix(icon("columns-2").small()))))
            .child(div().id("switch-hits").flex_1().min_h_0().overflow_y_scroll().track_scroll(&self.scroll).child(list))
            .child(
                h_flex()
                    .px_3()
                    .py_2()
                    .gap_3()
                    .border_t_1()
                    .border_color(theme.border)
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child(h_flex().gap_1().child(kbd_hint("↑↓", cx)).child("navigate"))
                    .child(h_flex().gap_1().child(kbd_hint("↵", cx)).child("open beside"))
                    .child(h_flex().gap_1().child(kbd_hint("esc", cx)).child("close")),
            )
    }
}
