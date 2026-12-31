//! The prompt editor: a message written full screen, as Markdown, with a live preview beside it
//! or instead of it. It belongs to a [`super::home::Home`] draft (a new chat's first message,
//! which keeps the text and saves it as you type) or to a running chat's composer.

use super::kit::*;
use super::tokens::{self, sz};
use chrono::{DateTime, Local};
use gpui_kit::component::{
    ActiveTheme as _, TitleBar,
    button::{Button, ButtonVariants as _},
    h_flex,
    input::{Editor, EditorState, InputEvent},
    text::{TextView, TextViewState, TextViewStyle},
    v_flex, Sizable as _,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use mothr_core::AgentKind;
use std::time::Duration;

pub enum PromptEditorEvent {
    /// The text changed.
    Changed,
    /// Back to the new-chat box.
    Close,
    /// Start the chat with this text, or send it the way Enter would in the chat's composer.
    Send,
    /// Send it after the agent finishes this turn (a running chat).
    Queue,
    /// Stop the current turn and send it now (a running chat).
    SendNow,
    /// Delete the whole draft.
    Delete,
}

impl EventEmitter<PromptEditorEvent> for PromptEditor {}

/// Where the draft is on disk.
#[derive(Clone, Default, PartialEq)]
pub enum SaveState {
    /// Nothing written yet.
    #[default]
    Empty,
    /// A save is waiting for typing to pause.
    Pending,
    Saved(DateTime<Local>),
    Failed(String),
}

/// What the editor shows about its draft, kept up to date by the draft.
#[derive(Clone, Default, PartialEq)]
pub struct EditorInfo {
    pub agent: Option<AgentKind>,
    /// "New chat", or the running chat's title.
    pub title: String,
    /// "mothr", "mothr +1", "General" or "".
    pub place: String,
    pub attachments: usize,
    /// Where the draft is on disk; `None` for a running chat's message, which isn't saved.
    pub save: Option<SaveState>,
    /// The chat's agent is mid-turn, so a message queues or steers and can also go out now.
    pub running: bool,
    /// ... and takes a message into the running turn (else Enter queues it).
    pub steer: bool,
}

#[derive(Clone, Copy, PartialEq)]
pub enum Layout {
    Write,
    Split,
    Preview,
}

pub struct PromptEditor {
    editor: Entity<EditorState>,
    preview: Entity<TextViewState>,
    /// The preview shows the text as of this length/revision; refreshed when it's on screen.
    preview_stale: bool,
    layout: Layout,
    info: EditorInfo,
    _subs: Vec<Subscription>,
}

impl PromptEditor {
    pub fn new(text: &str, info: EditorInfo, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let text = text.to_string();
        let editor = cx.new(|cx| {
            EditorState::new(window, cx)
                .autocorrect(true)
                .autocapitalize(Autocapitalize::Sentences)
                .language("markdown")
                .line_number(false)
                .folding(false)
                .indent_guides(false)
                .soft_wrap(true)
                .placeholder(if tokens::touch() { "Write the prompt. Markdown works." } else { "Write the prompt. Markdown works: # headings, - lists, ``` code ```…" })
                .default_value(text.clone())
        });
        let preview = cx.new(|cx| TextViewState::markdown(&text, cx).selectable(true));
        let subs = vec![cx.subscribe_in(&editor, window, |this, _, ev: &InputEvent, _, cx| {
            if let InputEvent::Change = ev {
                this.preview_stale = true;
                cx.emit(PromptEditorEvent::Changed);
                cx.notify();
            }
        })];
        // Developer hook for screenshots.
        let layout = match std::env::var("MOTHR_EDITOR_LAYOUT").as_deref() {
            Ok("split") => Layout::Split,
            Ok("preview") => Layout::Preview,
            _ => Layout::Write,
        };
        Self { editor, preview, preview_stale: false, layout, info, _subs: subs }
    }

    pub fn text(&self, cx: &App) -> String {
        self.editor.read(cx).value().to_string()
    }

    /// Replace the text (the draft changed elsewhere).
    pub fn set_text(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        if self.text(cx) != text {
            let t = text.to_string();
            self.editor.update(cx, |e, cx| e.set_value(t, window, cx));
            self.preview_stale = true;
            cx.notify();
        }
    }

    pub fn set_info(&mut self, info: EditorInfo, cx: &mut Context<Self>) {
        if self.info != info {
            self.info = info;
            cx.notify();
        }
    }

    pub fn focus(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.editor.update(cx, |e, cx| e.focus(window, cx));
    }

    /// Go on where the text ends.
    pub fn focus_end(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.editor.update(cx, |e, cx| {
            let end = e.value().len();
            e.set_selected_range(end..end, cx);
            e.focus(window, cx);
        });
    }

    pub fn layout(&self) -> Layout {
        self.layout
    }

    pub fn info(&self) -> &EditorInfo {
        &self.info
    }

    pub fn set_layout(&mut self, layout: Layout, window: &mut Window, cx: &mut Context<Self>) {
        self.layout = layout;
        if layout != Layout::Preview {
            self.focus(window, cx);
        }
        cx.notify();
    }

    /// Bring the preview up to date with the text, when it's showing.
    fn sync_preview(&mut self, cx: &mut Context<Self>) {
        if self.layout != Layout::Write && self.preview_stale {
            self.preview_stale = false;
            let text = self.text(cx);
            self.preview.update(cx, |p, cx| p.set_text(&text, cx));
        }
    }

    fn on_key(&mut self, ev: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let k = &ev.keystroke;
        match k.key.as_str() {
            "escape" if !k.modifiers.modified() => cx.emit(PromptEditorEvent::Close),
            "enter" if k.modifiers.secondary(cx) && !k.modifiers.shift && !k.modifiers.alt => cx.emit(PromptEditorEvent::Send),
            "enter" if self.info.running && k.modifiers.secondary(cx) && k.modifiers.shift && !k.modifiers.alt => cx.emit(PromptEditorEvent::Queue),
            "enter" if self.info.running && k.modifiers.alt && !k.modifiers.shift && !k.modifiers.secondary(cx) => cx.emit(PromptEditorEvent::SendNow),
            _ => return,
        }
        cx.stop_propagation();
    }

    /// Side by side needs the width of a computer's window.
    fn shown(&self, narrow: bool) -> Layout {
        if narrow && self.layout == Layout::Split { Layout::Write } else { self.layout }
    }

    fn render_header(&self, narrow: bool, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let pal = tokens::p(cx);
        let layout = self.shown(narrow);
        let touch = tokens::touch();
        let can_send = !self.text(cx).trim().is_empty() || self.info.attachments > 0;
        let place = self.info.place.clone();
        let draft = self.info.save.is_some();
        let running = self.info.running;
        let steer = self.info.steer;
        let back = if draft { "Back to the new-chat box  (Esc)" } else { "Back to the chat  (Esc)" };
        let send_tip = match (draft, running, steer) {
            (true, ..) => format!("Start the chat  ({SEND_KEYS})"),
            (_, true, true) => format!("Steer: the agent reads it at its next step  ({SEND_KEYS})"),
            (_, true, false) => format!("Queue: sends when the agent finishes  ({SEND_KEYS})"),
            _ => format!("Send  ({SEND_KEYS})"),
        };
        let send_label = match (running, steer) {
            (true, true) => "Steer",
            (true, false) => "Queue",
            _ => "Send",
        };
        let left = h_flex()
            .gap(sz(10.))
            .min_w_0()
            .items_center()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(
                Button::new("prompt-close")
                    .ghost()
                    .small().tappable()
                    .icon(icon("minimize-2"))
                    .tooltip(back)
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(PromptEditorEvent::Close))),
            )
            // On a phone the row is only for what can be done.
            .when(!narrow, |d| {
                d.child(div().w(px(1.)).h(sz(16.)).bg(pal.border))
                    .when_some(self.info.agent, |d, a| d.child(agent_logo(a).size(sz(15.))))
                    .child(div().flex_none().text_size(sz(tokens::text::BASE)).font_weight(FontWeight::MEDIUM).child(self.info.title.clone()))
            })
            .when(!narrow && !place.is_empty(), |d| d.child(div().min_w_0().truncate().text_size(sz(tokens::text::BASE)).text_color(pal.text_faint).child(place)));
        let right = h_flex()
            .gap(sz(6.))
            .items_center()
            .flex_none()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(
                segment_track(&pal)
                    .child(segment("prompt-write", "Write", layout == Layout::Write, &pal).on_click(cx.listener(|this, _, window, cx| this.set_layout(Layout::Write, window, cx))))
                    .when(!narrow, |d| d.child(segment("prompt-split", "Split", layout == Layout::Split, &pal).on_click(cx.listener(|this, _, window, cx| this.set_layout(Layout::Split, window, cx)))))
                    .child(segment("prompt-preview", "Preview", layout == Layout::Preview, &pal).on_click(cx.listener(|this, _, window, cx| this.set_layout(Layout::Preview, window, cx)))),
            )
            .when(draft, |d| {
                d.child(
                    Button::new("prompt-delete")
                        .ghost()
                        .small().tappable()
                        .icon(icon("trash"))
                        .tooltip("Delete draft")
                        .on_click(cx.listener(|_, _, _, cx| cx.emit(PromptEditorEvent::Delete))),
                )
            })
            // A running chat also takes the message after this turn, or right now.
            .when(running && can_send, |d| {
                d.when(steer, |d| {
                    d.child(
                        Button::new("prompt-queue")
                            .ghost()
                            .small().tappable()
                            .icon(icon("list-plus"))
                            .when(!narrow, |b| b.label("Queue"))
                            .tooltip(format!("Send when the agent finishes this turn  ({QUEUE_KEYS})"))
                            .on_click(cx.listener(|_, _, _, cx| cx.emit(PromptEditorEvent::Queue))),
                    )
                })
                .child(
                    Button::new("prompt-now")
                        .ghost()
                        .small().tappable()
                        .icon(icon("zap"))
                        .when(!narrow, |b| b.label("Send now"))
                        .tooltip(format!("Stop the current turn and send this immediately  ({NOW_KEYS})"))
                        .on_click(cx.listener(|_, _, _, cx| cx.emit(PromptEditorEvent::SendNow))),
                )
            })
            .child(
                h_flex()
                    .id("prompt-send")
                    .h(sz(if touch { 40. } else { 28. }))
                    .pl(sz(12.))
                    .pr(sz(10.))
                    .gap(sz(6.))
                    .items_center()
                    .map(|d| if touch { d.rounded_full().text_size(sz(tokens::text::BASE)) } else { d.rounded(sz(tokens::radius::MD)).text_size(sz(tokens::text::SM)) })
                    .font_weight(FontWeight::MEDIUM)
                    .bg(if can_send { pal.text } else { pal.surface_hover })
                    .text_color(if can_send { pal.bg } else { pal.text_faint })
                    .when(can_send, |d| d.cursor_pointer().hover(|d| d.opacity(0.85)))
                    .tooltip(move |window, cx| gpui_kit::component::tooltip::Tooltip::new(send_tip.clone()).build(window, cx))
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(PromptEditorEvent::Send)))
                    .child(send_label)
                    .child(icon("arrow-up").size(sz(if touch { 17. } else { 14. }))),
            );
        if touch {
            // No window to move or close there.
            return h_flex()
                .flex_none()
                .w_full()
                .h(sz(56.))
                .px(sz(10.))
                .justify_between()
                .border_b_1()
                .border_color(pal.border)
                .child(left)
                .child(right)
                .into_any_element();
        }
        TitleBar::new()
            .h(sz(tokens::layout::TITLEBAR_H + 8.))
            .bg(pal.bg)
            .border_color(pal.border)
            .pr(sz(8.))
            .child(left)
            .child(right)
            .into_any_element()
    }

    fn render_footer(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let pal = tokens::p(cx);
        let text = self.text(cx);
        let words = text.split_whitespace().count();
        let chars = text.chars().count();
        let mut stats = format!("{} · {}", plural(words, "word"), plural(chars, "character"));
        if self.info.attachments > 0 {
            stats.push_str(&format!(" · {} sent with it", plural(self.info.attachments, "attachment")));
        }
        let save = self.info.save.as_ref().map(|save| match save {
            SaveState::Empty => (None, "Nothing to save yet".to_string(), pal.text_faint),
            SaveState::Pending => (Some("loader-circle"), "Saving…".to_string(), pal.text_faint),
            SaveState::Saved(at) => (Some("check"), format!("Saved {}", at.format("%H:%M")), pal.text_faint),
            SaveState::Failed(e) => (Some("triangle-alert"), format!("Couldn't save: {e}"), pal.danger),
        });
        h_flex()
            .flex_none()
            .h(sz(30.))
            .px(sz(16.))
            .gap(sz(12.))
            .items_center()
            .border_t_1()
            .border_color(pal.border)
            .text_size(tokens::note())
            .text_color(pal.text_faint)
            .child(div().flex_1().min_w_0().truncate().child(stats))
            .when_some(save, |d, (save_icon, save_text, save_color)| {
                d.child(
                    h_flex()
                        .flex_none()
                        .gap(sz(5.))
                        .items_center()
                        .text_color(save_color)
                        .when_some(save_icon, |d, i| d.child(icon(i).size(sz(12.))))
                        .child(save_text),
                )
                .when(!tokens::touch(), |d| d.child(div().w(px(1.)).h(sz(12.)).bg(pal.border)))
            })
            .when(!tokens::touch(), |d| {
                d.child(h_flex().flex_none().gap(sz(5.)).items_center().child(kbd_hint(SEND_KEYS, cx)).child("send"))
                    .child(h_flex().flex_none().gap(sz(5.)).items_center().child(kbd_hint("Esc", cx)).child("close"))
            })
    }

    fn render_editor(&self) -> impl IntoElement + use<> {
        Editor::new(&self.editor).appearance(false).bordered(false).h_full().text_size(sz(tokens::text::READ + 1.))
    }

    fn render_preview(&self, narrow: bool, cx: &mut Context<Self>) -> AnyElement {
        let pal = tokens::p(cx);
        if self.text(cx).trim().is_empty() {
            return v_flex()
                .size_full()
                .items_center()
                .justify_center()
                .gap(sz(8.))
                .child(icon("file-text").size(sz(22.)).text_color(pal.text_faint))
                .child(div().text_size(sz(tokens::text::SM)).text_color(pal.text_faint).child("The preview shows here as you write."))
                .into_any_element();
        }
        let code = StyleRefinement::default().bg(pal.code_bg).border_color(pal.border).rounded(sz(tokens::radius::MD));
        let style = TextViewStyle { paragraph_gap: rems(0.9), highlight_theme: cx.theme().highlight_theme.clone(), code_block: code, ..Default::default() };
        div()
            .id("prompt-preview-scroll")
            .size_full()
            .overflow_y_scroll()
            .child(
                div()
                    .w_full()
                    .max_w(sz(tokens::layout::READ_MAX_W))
                    .mx_auto()
                    .px(sz(if narrow { 20. } else { 40. }))
                    .py(sz(if narrow { 20. } else { 36. }))
                    .text_size(sz(tokens::text::READ))
                    .child(TextView::new(&self.preview).selectable(true).style(style)),
            )
            .into_any_element()
    }
}

#[cfg(target_os = "macos")]
const SEND_KEYS: &str = "⌘↩";
#[cfg(not(target_os = "macos"))]
const SEND_KEYS: &str = "Ctrl+Enter";
#[cfg(target_os = "macos")]
const QUEUE_KEYS: &str = "⌘⇧↩";
#[cfg(not(target_os = "macos"))]
const QUEUE_KEYS: &str = "Ctrl+Shift+Enter";
#[cfg(target_os = "macos")]
const NOW_KEYS: &str = "⌥↩";
#[cfg(not(target_os = "macos"))]
const NOW_KEYS: &str = "Alt+Enter";

fn plural(n: usize, word: &str) -> String {
    if n == 1 { format!("1 {word}") } else { format!("{n} {word}s") }
}

impl Render for PromptEditor {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.sync_preview(cx);
        let pal = tokens::p(cx);
        let narrow = window.viewport_size().width < sz(600.);
        let (side, top) = if narrow { (20., 20.) } else { (40., 36.) };
        // The writing column: centred and as wide as a chat, with room above it.
        let column = |el: AnyElement| div().size_full().flex().justify_center().child(div().w_full().max_w(sz(tokens::layout::READ_MAX_W)).h_full().px(sz(side)).pt(sz(top)).child(el));
        let body: AnyElement = match self.shown(narrow) {
            Layout::Write => column(self.render_editor().into_any_element()).into_any_element(),
            Layout::Preview => self.render_preview(narrow, cx),
            Layout::Split => h_flex()
                .size_full()
                .child(div().flex_1().min_w_0().h_full().px(sz(32.)).pt(sz(32.)).child(self.render_editor()))
                .child(div().flex_1().min_w_0().h_full().border_l_1().border_color(pal.border).bg(pal.chrome).child(self.render_preview(narrow, cx)))
                .into_any_element(),
        };
        v_flex()
            .id("prompt-editor")
            .size_full()
            .bg(pal.bg)
            .capture_key_down(cx.listener(Self::on_key))
            .child(self.render_header(narrow, cx))
            .child(div().flex_1().min_h_0().child(body))
            .child(self.render_footer(cx))
            .with_animation(
                "prompt-editor-in",
                Animation::new(Duration::from_millis(200)).with_easing(ease_out_quint()),
                |d, t| d.opacity(t),
            )
    }
}
