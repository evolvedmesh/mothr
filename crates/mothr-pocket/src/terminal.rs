//! The chat's terminal: a shell on the computer, in the chat's folder, with the keys a phone's
//! keyboard doesn't have in a row under it.

use crate::hub::{self, Hub};
use crate::shell;
use crate::ui::*;
use gpui_kit::component::{
    button::{Button, ButtonVariants as _},
    h_flex, v_flex,
    menu::DropdownMenu as _,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use mothr_core::*;
use mothr_ui::kit::*;
use mothr_ui::menus::copy_text;
use mothr_ui::terminal::{cell_size, fits, font_size, key_bytes, screen};
use mothr_ui::tokens::{self, sz};
use std::cell::Cell;
use std::ops::Range;
use std::rc::Rc;

pub struct TerminalPage {
    id: SessionId,
    hub: Entity<Hub>,
    focus: FocusHandle,
    /// The grid last asked for, so the shell is resized once per size.
    size: Rc<Cell<(u16, u16)>>,
    /// Pressed in the key row, for the next key.
    ctrl: bool,
    alt: bool,
    /// What the keyboard is still composing; the shell has it already.
    marked: String,
    _sub: Subscription,
}

/// The keys of the row, as GPUI names them, and what they show.
const KEYS: &[(&str, &str)] = &[
    ("escape", "esc"),
    ("tab", "tab"),
    ("up", "↑"),
    ("down", "↓"),
    ("left", "←"),
    ("right", "→"),
    ("|", "|"),
    ("/", "/"),
    ("-", "-"),
    ("~", "~"),
    ("home", "home"),
    ("end", "end"),
    ("pageup", "pgup"),
    ("pagedown", "pgdn"),
];

impl TerminalPage {
    pub fn new(id: SessionId, hub: Entity<Hub>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        let cwd = hub.read(cx).store.meta(id).map(|m| m.cwd().to_path_buf());
        hub::command(&hub, AppCommand::TerminalOpen { id, cwd }, window, cx);
        let sub = cx.observe(&hub, |_, _, cx| cx.notify());
        Self { id, hub, focus, size: Rc::default(), ctrl: false, alt: false, marked: String::new(), _sub: sub }
    }

    fn send(&self, data: String, cx: &App) {
        if !data.is_empty() {
            drop(self.hub.read(cx).client.command(AppCommand::TerminalInput { id: self.id, data }));
        }
    }

    fn app_cursor(&self, cx: &App) -> bool {
        self.hub.read(cx).store.terminals.get(&self.id).is_some_and(|t| t.app_cursor)
    }

    /// Send a key with the modifiers held in the key row.
    fn press(&mut self, mut key: Keystroke, cx: &mut Context<Self>) {
        key.modifiers.control |= std::mem::take(&mut self.ctrl);
        key.modifiers.alt |= std::mem::take(&mut self.alt);
        if let Some(bytes) = key_bytes(&key, self.app_cursor(cx)) {
            self.send(String::from_utf8_lossy(&bytes).into_owned(), cx);
        }
        cx.notify();
    }

    fn on_key(&mut self, ev: &KeyDownEvent, cx: &mut Context<Self>) {
        let k = &ev.keystroke;
        if matches!(k.key.as_str(), "shift" | "control" | "alt" | "platform" | "function") || k.modifiers.platform {
            return;
        }
        if k.modifiers.control && k.modifiers.shift && k.key == "v" {
            return self.paste(cx);
        }
        cx.stop_propagation();
        self.press(k.clone(), cx);
    }

    fn paste(&mut self, cx: &mut Context<Self>) {
        if let Some(text) = cx.read_from_clipboard().and_then(|c| c.text()) {
            self.send(text.replace("\r\n", "\r").replace('\n', "\r"), cx);
        }
    }

    /// Text from the on-screen keyboard. What it was composing is with the shell already, so
    /// only the difference goes.
    fn typed(&mut self, text: &str, cx: &mut Context<Self>) {
        let mut out = String::new();
        let same = self.marked.chars().zip(text.chars()).take_while(|(a, b)| a == b).count();
        out.extend(std::iter::repeat_n('\x7f', self.marked.chars().count() - same));
        for c in text.chars().skip(same) {
            if self.ctrl || self.alt {
                let key = Keystroke { modifiers: Modifiers { control: std::mem::take(&mut self.ctrl), alt: std::mem::take(&mut self.alt), ..Default::default() }, key: c.to_lowercase().to_string(), key_char: Some(c.to_string()) };
                out.push_str(&key_bytes(&key, false).map(|b| String::from_utf8_lossy(&b).into_owned()).unwrap_or_default());
            } else {
                out.push(if c == '\n' { '\r' } else { c });
            }
        }
        self.send(out, cx);
        cx.notify();
    }

    fn render_keys(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let pal = tokens::p(cx);
        let key = |id: &'static str, label: &'static str, on: bool| {
            div()
                .id(id)
                .flex_none()
                .h(sz(36.))
                .min_w(sz(40.))
                .px(sz(10.))
                .flex()
                .items_center()
                .justify_center()
                .rounded(sz(tokens::radius::SM))
                .bg(if on { pal.brand_soft } else { pal.surface_hover })
                .text_color(if on { pal.brand } else { pal.text })
                .font_family(tokens::FONT_MONO)
                .text_size(sz(tokens::text::SM))
                .cursor_pointer()
                .active(|d| d.opacity(0.6))
                .child(label)
        };
        let mut row = h_flex().id("keys").flex_none().w_full().px(sz(8.)).py(sz(7.)).gap(sz(6.)).items_center().overflow_x_scroll().border_t_1().border_color(pal.border).bg(pal.chrome);
        row = row
            .child(key("ctrl", "ctrl", self.ctrl).on_click(cx.listener(|this, _, _, cx| {
                this.ctrl = !this.ctrl;
                cx.notify();
            })))
            .child(key("alt", "alt", self.alt).on_click(cx.listener(|this, _, _, cx| {
                this.alt = !this.alt;
                cx.notify();
            })));
        for (name, label) in KEYS {
            row = row.child(key(name, label, false).on_click(cx.listener(move |this, _, _, cx| {
                let char = (name.chars().count() == 1).then(|| name.to_string());
                this.press(Keystroke { modifiers: Modifiers::default(), key: name.to_string(), key_char: char }, cx);
            })));
        }
        row
    }
}

impl EntityInputHandler for TerminalPage {
    /// The text is the shell's: there is no document here for a keyboard to read or correct.
    fn text_for_range(&mut self, _: Range<usize>, _: &mut Option<Range<usize>>, _: &mut Window, _: &mut Context<Self>) -> Option<String> {
        None
    }

    fn selected_text_range(&mut self, _: bool, _: &mut Window, _: &mut Context<Self>) -> Option<UTF16Selection> {
        let end = self.marked.encode_utf16().count();
        Some(UTF16Selection { range: end..end, reversed: false })
    }

    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        (!self.marked.is_empty()).then(|| 0..self.marked.encode_utf16().count())
    }

    fn unmark_text(&mut self, _: &mut Window, _: &mut Context<Self>) {
        self.marked.clear();
    }

    fn replace_text_in_range(&mut self, range: Option<Range<usize>>, text: &str, _: &mut Window, cx: &mut Context<Self>) {
        if text.is_empty() && self.marked.is_empty() {
            // Nothing is held here to delete, so it means the shell's own text.
            let n = range.map_or(1, |r| r.len().max(1));
            self.send("\x7f".repeat(n), cx);
            return;
        }
        self.typed(text, cx);
        self.marked.clear();
    }

    fn replace_and_mark_text_in_range(&mut self, _: Option<Range<usize>>, text: &str, _: Option<Range<usize>>, _: &mut Window, cx: &mut Context<Self>) {
        self.typed(text, cx);
        self.marked = text.to_string();
    }

    fn bounds_for_range(&mut self, _: Range<usize>, bounds: Bounds<Pixels>, _: &mut Window, _: &mut Context<Self>) -> Option<Bounds<Pixels>> {
        Some(bounds)
    }

    fn character_index_for_point(&mut self, _: Point<Pixels>, _: &mut Window, _: &mut Context<Self>) -> Option<usize> {
        None
    }
}

impl Focusable for TerminalPage {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for TerminalPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let pal = tokens::p(cx);
        let id = self.id;
        let h = self.hub.read(cx);
        let shown = h.store.terminals.get(&id).cloned();
        let place = shown.as_ref().map(|t| t.title.clone().filter(|t| !t.is_empty()).unwrap_or_else(|| t.cwd.display().to_string()));
        let exited = shown.as_ref().and_then(|t| t.exited.clone());
        let focused = self.focus.is_focused(window);
        let (client, size, focus, me) = (h.client.clone(), self.size.clone(), self.focus.clone(), cx.entity());
        let measure = canvas(
            move |bounds, window, _| {
                let want = fits(bounds.size, cell_size(font_size(), window));
                if size.get() != want {
                    size.set(want);
                    drop(client.command(AppCommand::TerminalResize { id, cols: want.0, rows: want.1 }));
                }
            },
            move |bounds, _, window, cx| window.handle_input(&focus, ElementInputHandler::new(bounds, me), cx),
        )
        .absolute()
        .inset_0();
        let text = shown.clone();
        let hub = self.hub.clone();
        let me = cx.entity();
        v_flex()
            .size_full()
            .bg(pal.code_bg)
            .child(
                title_bar("Terminal", place, &pal).bg(pal.bg).child(
                    Button::new("terminal-menu").ghost().w(sz(38.)).h(sz(42.)).icon(icon("ellipsis-vertical").size(sz(19.))).dropdown_menu(move |menu, _, _| {
                        let (text, paste, restart, close) = (text.clone(), me.clone(), hub.clone(), hub.clone());
                        menu.item(mothr_ui::menus::item("Paste").icon(icon("clipboard-paste")).on_click(move |_, _, cx| paste.update(cx, |t, cx| t.paste(cx))))
                            .item(mothr_ui::menus::item("Copy screen").icon(icon("copy")).on_click(move |_, window, cx| {
                                let lines: Vec<String> = text.iter().flat_map(|t| &t.lines).map(|l| l.iter().map(|s| s.text.as_str()).collect::<String>().trim_end().to_string()).collect();
                                copy_text(lines.join("\n").trim_end().to_string(), window, cx);
                            }))
                            .separator()
                            .item(mothr_ui::menus::item("Restart the shell").icon(icon("rotate-ccw")).on_click(move |_, window, cx| hub::command(&restart, AppCommand::TerminalRestart { id }, window, cx)))
                            .item(mothr_ui::menus::item("Close the terminal").icon(icon("x")).on_click(move |_, window, cx| {
                                hub::command(&close, AppCommand::TerminalClose { id }, window, cx);
                                shell::back(window, cx);
                            }))
                    }),
                ),
            )
            .child(
                div()
                    .id("screen")
                    .track_focus(&self.focus)
                    .key_context("Terminal")
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .p(sz(8.))
                    .on_key_down(cx.listener(|this, ev, _, cx| this.on_key(ev, cx)))
                    .on_click(cx.listener(|this, _, window, cx| window.focus(&this.focus, cx)))
                    .child(div().relative().size_full().child(measure).children(shown.map(|t| screen(t, focused, font_size(), &pal)))),
            )
            .when_some(exited, |d, why| {
                let hub = self.hub.clone();
                d.child(
                    h_flex()
                        .flex_none()
                        .px(sz(14.))
                        .py(sz(8.))
                        .gap(sz(8.))
                        .items_center()
                        .bg(pal.surface)
                        .child(div().flex_1().min_w_0().text_size(sz(tokens::text::SM)).text_color(pal.text_muted).child(why))
                        .child(Button::new("restart").tappable().label("Restart").on_click(move |_, window, cx| hub::command(&hub, AppCommand::TerminalRestart { id }, window, cx))),
                )
            })
            .child(self.render_keys(cx))
    }
}
