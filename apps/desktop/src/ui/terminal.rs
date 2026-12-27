//! A terminal beside a chat (Ctrl+` or Ctrl+~): your shell, started in the chat's primary repo.
//!
//! The background hub owns the shell ([`mothr_terminal`]), so it keeps running with the app
//! closed, and the web app and the phone see the same one. This view paints the emulator its
//! [`RemoteTerminal`] keeps in step with the shell, and turns keystrokes into the bytes a
//! terminal sends.

use super::kit::*;
use super::tokens::{self, Palette, sz};
use crate::store::Store;
use gpui_kit::component::{
    Sizable as _,
    button::{Button, ButtonVariants as _},
    h_flex,
    menu::{ContextMenuExt as _, DropdownMenu as _, PopupMenuItem},
    resizable::{h_resizable, resizable_panel, v_resizable},
    v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use mothr_ui::terminal::{CellSize, CellStyle, CursorLook, FONT_SIZE, Grid, LINE_HEIGHT, cell_size, fits, key_bytes, table_color};
use mothr_core::{Dock, TerminalId, tildify};
use mothr_terminal::alacritty_terminal::grid::{Dimensions as _, Scroll};
use mothr_terminal::alacritty_terminal::index::{Column, Line, Point as GridPoint, Side};
use mothr_terminal::alacritty_terminal::selection::{Selection, SelectionType};
use mothr_terminal::alacritty_terminal::term::cell::Flags;
use mothr_terminal::alacritty_terminal::term::color::Colors;
use mothr_terminal::alacritty_terminal::term::{Term, TermMode};
use mothr_terminal::alacritty_terminal::vte::ansi::{Color, CursorShape, NamedColor, Rgb};
use mothr_terminal::{Listener, SharedTerm};

use crate::terminal_link::RemoteTerminal;
use std::cell::Cell;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;

/// Narrower than this, a terminal docked to a side goes below the chat instead.
const SIDE_MIN_WINDOW: f32 = 1080.0;

/// Lay out `main` with the terminal docked where the user keeps it, with a divider to drag.
/// A side dock moves to the bottom while the window is too narrow for both side by side.
pub fn docked(id: &str, main: AnyElement, terminal: AnyElement, window: &Window) -> AnyElement {
    let mut dock = tokens::appearance().terminal_dock;
    if dock.is_side() && window.viewport_size().width < sz(SIDE_MIN_WINDOW) {
        dock = Dock::Bottom;
    }
    let id = SharedString::from(format!("{id}-{}", dock.label()));
    // The chat takes what the terminal leaves; sizing it by its content squeezes wrapped text.
    let main = resizable_panel().flex_basis(px(0.)).size_range(sz(240.)..Pixels::MAX).child(div().size_full().min_w_0().min_h_0().child(main));
    let term = if dock.is_side() {
        resizable_panel().size(sz(480.)).size_range(sz(300.)..Pixels::MAX)
    } else {
        resizable_panel().size(sz(300.)).size_range(sz(140.)..Pixels::MAX)
    }
    .fixed()
    .child(div().size_full().child(terminal));
    match dock {
        Dock::Right => h_resizable(id).child(main).child(term),
        Dock::Left => h_resizable(id).child(term).child(main),
        Dock::Bottom => v_resizable(id).child(main).child(term),
        Dock::Top => v_resizable(id).child(term).child(main),
    }
    .into_any_element()
}

mod commands;

fn dock_icon(d: Dock) -> &'static str {
    match d {
        Dock::Top => "panel-top",
        Dock::Right => "panel-right",
        Dock::Bottom => "panel-bottom",
        Dock::Left => "panel-left",
    }
}

pub enum TerminalEvent {
    /// Put the terminal away (the shell keeps running).
    Hide,
}

impl EventEmitter<TerminalEvent> for TerminalView {}

/// The grid size this view has room for.
#[derive(Clone, Copy, PartialEq)]
struct Size {
    cols: u16,
    rows: u16,
}

pub struct TerminalView {
    store: Entity<Store>,
    terminal: Arc<RemoteTerminal>,
    /// Set for a new-chat draft's terminal: it ends with the view unless it was filed under the
    /// chat the draft became.
    draft: Option<TerminalId>,
    focus: FocusHandle,
    /// The size this view last asked for.
    size: Rc<Cell<Option<Size>>>,
    /// Where the grid was painted, and its cell size, to map the mouse onto cells.
    layout: Rc<Cell<Option<GridLayout>>>,
    selecting: bool,
    _tasks: Vec<Task<()>>,
    _intercept: Subscription,
}

/// The painted grid's bounds and cell size.
type GridLayout = (Bounds<Pixels>, CellSize);

impl Drop for TerminalView {
    fn drop(&mut self) {
        if let Some(draft) = self.draft
            && self.terminal.id() == draft
        {
            self.terminal.close();
        }
    }
}

impl TerminalView {
    /// The terminal `id` (a chat, or a new-chat draft when `draft`), started in `cwd` if the
    /// hub doesn't have it running yet.
    pub fn new(store: Entity<Store>, id: TerminalId, cwd: PathBuf, draft: bool, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let terminal = RemoteTerminal::open(store.read(cx).hub.clone(), id, cwd);
        let focus = cx.focus_handle();
        // Keys go to the shell before the app's shortcuts see them (Ctrl+P, Ctrl+N, Ctrl+K …
        // mean something in a shell); a few stay with the app.
        let weak = cx.entity().downgrade();
        let intercept = cx.intercept_keystrokes(move |ev, window, cx| {
            let Some(this) = weak.upgrade() else { return };
            if !this.read(cx).focus.is_focused(window) || is_app_key(&ev.keystroke) {
                return;
            }
            if this.update(cx, |t, cx| t.on_key(&ev.keystroke, cx)) {
                cx.stop_propagation();
            }
        });
        let _ = window;
        let mut changes = terminal.subscribe();
        let mut clipboard = terminal.clipboard_requests();
        let tasks = vec![
            cx.spawn(async move |this, cx| {
                while changes.changed().await.is_ok() {
                    if this.update(cx, |_, cx| cx.notify()).is_err() {
                        break;
                    }
                }
            }),
            cx.spawn(async move |_, cx| {
                while let Ok(text) = clipboard.recv().await {
                    cx.update(|cx| cx.write_to_clipboard(ClipboardItem::new_string(text)));
                }
            }),
        ];
        Self {
            store,
            terminal,
            draft: draft.then_some(id),
            focus,
            size: Rc::new(Cell::new(None)),
            layout: Rc::new(Cell::new(None)),
            selecting: false,
            _tasks: tasks,
            _intercept: intercept,
        }
    }

    pub fn cwd(&self) -> &Path {
        self.terminal.cwd()
    }

    pub fn id(&self) -> TerminalId {
        self.terminal.id()
    }

    /// The draft this terminal was opened for became the chat `chat`; it's that chat's terminal now.
    pub fn adopted(&mut self, chat: TerminalId) {
        self.terminal.rekey(chat);
        self.draft = None;
    }

    pub fn focus(&self, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus, cx);
    }

    /// Send `text` as if it was typed.
    pub fn type_in(&self, text: String) {
        self.terminal.write(text);
    }

    fn term(&self) -> Option<SharedTerm> {
        self.terminal.term()
    }

    fn restart(&mut self, cx: &mut Context<Self>) {
        self.terminal.restart();
        self.size.set(None);
        cx.notify();
    }

    fn write(&self, bytes: impl Into<Vec<u8>>) {
        self.terminal.write(bytes);
    }

    fn mode(&self) -> TermMode {
        self.term().map(|t| *t.lock().mode()).unwrap_or_default()
    }

    /// Type into the shell. Returns whether the key was used.
    fn on_key(&mut self, ks: &Keystroke, cx: &mut Context<Self>) -> bool {
        let m = &ks.modifiers;
        if self.terminal.exited().is_some() {
            if ks.key == "enter" && !m.modified() {
                self.restart(cx);
                return true;
            }
            return false;
        }
        let secondary = if cfg!(target_os = "macos") { m.platform && !m.control } else { m.control && m.shift };
        if secondary && ks.key == "c" {
            self.copy(cx);
            return true;
        }
        if secondary && ks.key == "v" {
            self.paste(cx);
            return true;
        }
        if m.shift && !m.control && !m.alt && matches!(ks.key.as_str(), "pageup" | "pagedown") {
            self.scroll(if ks.key == "pageup" { Scroll::PageUp } else { Scroll::PageDown }, cx);
            return true;
        }
        match key_bytes(ks, self.mode().contains(TermMode::APP_CURSOR)) {
            Some(bytes) => {
                // Whoever types sets the size: take the shell back from a phone that resized it.
                if let Some(want) = self.size.get()
                    && self.terminal.size() != Some((want.cols, want.rows))
                {
                    let cell = self.layout.get().map(|(_, c)| (f32::from(c.w) as u16, f32::from(c.h) as u16));
                    self.terminal.resize(want.cols, want.rows, cell);
                }
                // Typing jumps back to the prompt and drops the selection.
                if let Some(term) = self.term() {
                    let mut term = term.lock();
                    term.scroll_display(Scroll::Bottom);
                    term.selection = None;
                }
                self.write(bytes);
                cx.notify();
                true
            }
            None => false,
        }
    }

    fn copy(&self, cx: &mut Context<Self>) {
        if let Some(text) = self.term().and_then(|t| t.lock().selection_to_string()).filter(|t| !t.is_empty()) {
            cx.write_to_clipboard(ClipboardItem::new_string(text));
        }
    }

    fn paste(&self, cx: &mut Context<Self>) {
        let Some(text) = cx.read_from_clipboard().and_then(|c| c.text()) else { return };
        let text = text.replace("\r\n", "\r").replace('\n', "\r");
        if self.mode().contains(TermMode::BRACKETED_PASTE) {
            // Strip the end marker so pasted text can't end the paste early.
            let inner = text.replace("\x1b[201~", "");
            self.write(format!("\x1b[200~{inner}\x1b[201~").into_bytes());
        } else {
            self.write(text.into_bytes());
        }
    }

    fn scroll(&mut self, scroll: Scroll, cx: &mut Context<Self>) {
        if let Some(term) = self.term() {
            term.lock().scroll_display(scroll);
            cx.notify();
        }
    }

    fn on_wheel(&mut self, ev: &ScrollEvent, cx: &mut Context<Self>) {
        let line_h = sz(FONT_SIZE * LINE_HEIGHT);
        let dy = ev.delta.pixel_delta(line_h).y;
        let lines = (dy / line_h).round() as i32;
        if lines == 0 {
            return;
        }
        let mode = self.mode();
        if mode.contains(TermMode::ALT_SCREEN) && mode.contains(TermMode::ALTERNATE_SCROLL) {
            // Full-screen programs (less, vim) scroll by arrow keys.
            let key: &[u8] = match (lines > 0, mode.contains(TermMode::APP_CURSOR)) {
                (true, true) => b"\x1bOA",
                (true, false) => b"\x1b[A",
                (false, true) => b"\x1bOB",
                (false, false) => b"\x1b[B",
            };
            self.write(key.repeat(lines.unsigned_abs() as usize));
            return;
        }
        self.scroll(Scroll::Delta(lines), cx);
    }

    /// The grid cell under a window position.
    fn cell_at(&self, pos: Point<Pixels>) -> Option<(GridPoint, Side)> {
        let (bounds, cell) = self.layout.get()?;
        let term = self.term()?;
        let term = term.lock();
        let (cols, rows) = (term.columns(), term.screen_lines());
        let x = (pos.x - bounds.origin.x).max(px(0.));
        let y = (pos.y - bounds.origin.y).max(px(0.));
        let col_f = x / cell.w;
        let col = (col_f.floor() as usize).min(cols.saturating_sub(1));
        let row = ((y / cell.h).floor() as usize).min(rows.saturating_sub(1));
        let side = if col_f.fract() < 0.5 { Side::Left } else { Side::Right };
        let offset = term.grid().display_offset();
        Some((GridPoint::new(Line(row as i32 - offset as i32), Column(col)), side))
    }

    fn on_mouse_down(&mut self, ev: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus, cx);
        let Some((point, side)) = self.cell_at(ev.position) else { return };
        if let Some(term) = self.term() {
            let ty = match ev.click_count {
                2 => SelectionType::Semantic,
                3 => SelectionType::Lines,
                _ => SelectionType::Simple,
            };
            term.lock().selection = Some(Selection::new(ty, point, side));
            self.selecting = true;
            cx.notify();
        }
    }

    fn on_mouse_move(&mut self, ev: &MouseMoveEvent, cx: &mut Context<Self>) {
        if !self.selecting || ev.pressed_button != Some(MouseButton::Left) {
            return;
        }
        let Some((point, side)) = self.cell_at(ev.position) else { return };
        if let Some(term) = self.term()
            && let Some(sel) = term.lock().selection.as_mut()
        {
            sel.update(point, side);
        }
        cx.notify();
    }

    fn on_mouse_up(&mut self, cx: &mut Context<Self>) {
        self.selecting = false;
        // A click without a drag leaves nothing selected.
        if let Some(term) = self.term() {
            let mut term = term.lock();
            if term.selection.as_ref().is_some_and(|sel| sel.is_empty()) {
                term.selection = None;
            }
        }
        cx.notify();
    }

    fn render_grid(&self, pal: Palette, focused: bool) -> impl IntoElement + use<> {
        let terminal = self.terminal.clone();
        let paint_term = self.term();
        let size = self.size.clone();
        let layout = self.layout.clone();
        canvas(
            move |bounds, window, _cx| {
                let cell = cell_size(sz(FONT_SIZE), window);
                let want = Size {
                    cols: fits(bounds.size, cell).0,
                    rows: fits(bounds.size, cell).1,
                };
                // The view's room changed: fit the shell to it.
                if size.get() != Some(want) {
                    size.set(Some(want));
                    terminal.resize(want.cols, want.rows, Some((f32::from(cell.w) as u16, f32::from(cell.h) as u16)));
                }
                layout.set(Some((bounds, cell)));
                cell
            },
            move |bounds, cell, window, cx| {
                if let Some(term) = paint_term {
                    let grid = grid_of(&term.lock(), &pal, focused);
                    grid.paint(bounds, cell, sz(FONT_SIZE), &pal, window, cx);
                }
            },
        )
        .size_full()
    }
}

impl Render for TerminalView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let pal = tokens::p(cx);
        let focused = self.focus.is_focused(window);
        let place = match self.terminal.title() {
            Some(t) => t,
            None => tildify(self.terminal.cwd()),
        };
        let ended = self.terminal.exited();
        v_flex()
            .size_full()
            .bg(pal.code_bg)
            .child(
                h_flex()
                    .flex_none()
                    .h(sz(40.))
                    .pl(sz(14.))
                    .pr(sz(6.))
                    .gap(sz(8.))
                    .items_center()
                    .border_b_1()
                    .border_color(pal.border)
                    .child(icon("square-terminal").size(sz(14.)).text_color(if focused { pal.text } else { pal.text_muted }))
                    .child(div().flex_none().text_size(sz(tokens::text::BASE)).font_weight(FontWeight::SEMIBOLD).child("Terminal"))
                    .child(div().flex_1().min_w_0().truncate().text_size(sz(tokens::text::SM)).text_color(pal.text_faint).child(place))
                    .child({
                        let store = self.store.clone();
                        let current = tokens::appearance().terminal_dock;
                        Button::new("terminal-dock")
                            .ghost()
                            .small()
                            .icon(icon(dock_icon(current)))
                            .tooltip("Move the terminal")
                            .dropdown_menu(move |mut menu, _, _| {
                                for d in Dock::ALL {
                                    let store = store.clone();
                                    menu = menu.item(
                                        PopupMenuItem::new(format!("Dock {}", d.label().to_lowercase()))
                                            .icon(icon(dock_icon(d)))
                                            .checked(d == current)
                                            .on_click(move |_, _, cx| super::theme::edit_appearance(&store, |a| a.terminal_dock = d, cx)),
                                    );
                                }
                                menu
                            })
                    })
                    .child(
                        Button::new("terminal-restart")
                            .ghost()
                            .small()
                            .icon(icon("rotate-ccw"))
                            .tooltip("Restart the shell")
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.restart(cx);
                                window.focus(&this.focus, cx);
                            })),
                    )
                    .child(
                        Button::new("terminal-close")
                            .ghost()
                            .small()
                            .icon(icon("x"))
                            .tooltip("Hide  (Ctrl+`)")
                            .on_click(cx.listener(|_, _, _, cx| cx.emit(TerminalEvent::Hide))),
                    ),
            )
            .child(
                div()
                    .id("terminal-body")
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .px(sz(10.))
                    .py(sz(8.))
                    .key_context("Terminal")
                    .track_focus(&self.focus)
                    .cursor(CursorStyle::IBeam)
                    .on_mouse_down(MouseButton::Left, cx.listener(|this, ev: &MouseDownEvent, window, cx| this.on_mouse_down(ev, window, cx)))
                    .on_mouse_move(cx.listener(|this, ev: &MouseMoveEvent, _, cx| this.on_mouse_move(ev, cx)))
                    .on_mouse_up(MouseButton::Left, cx.listener(|this, _: &MouseUpEvent, _, cx| this.on_mouse_up(cx)))
                    .on_scroll(cx.listener(|this, ev: &ScrollEvent, _, cx| this.on_wheel(ev, cx)))
                    .context_menu({
                        let me = cx.entity().downgrade();
                        move |m, _, cx| {
                            let selected = me.upgrade().is_some_and(|t| t.read(cx).term().and_then(|t| t.lock().selection_to_string()).is_some_and(|s| !s.is_empty()));
                            let (copy, paste, restart) = (me.clone(), me.clone(), me.clone());
                            m.item(PopupMenuItem::new("Copy").icon(icon("copy")).disabled(!selected).on_click(move |_, _, cx| {
                                copy.update(cx, |t, cx| t.copy(cx)).ok();
                            }))
                            .item(PopupMenuItem::new("Paste").icon(icon("clipboard-paste")).on_click(move |_, window, cx| {
                                paste
                                    .update(cx, |t, cx| {
                                        t.paste(cx);
                                        window.focus(&t.focus, cx);
                                    })
                                    .ok();
                            }))
                            .separator()
                            .item(PopupMenuItem::new("Restart shell").icon(icon("rotate-ccw")).on_click(move |_, window, cx| {
                                restart
                                    .update(cx, |t, cx| {
                                        t.restart(cx);
                                        window.focus(&t.focus, cx);
                                    })
                                    .ok();
                            }))
                        }
                    })
                    .child(self.render_grid(pal, focused))
                    .when_some(ended, |d, why| {
                        d.child(
                            h_flex()
                                .absolute()
                                .left(sz(10.))
                                .right(sz(10.))
                                .bottom(sz(10.))
                                .px(sz(12.))
                                .py(sz(8.))
                                .gap(sz(8.))
                                .items_center()
                                .rounded(sz(tokens::radius::MD))
                                .border_1()
                                .border_color(pal.border_strong)
                                .bg(pal.raised)
                                .text_size(sz(tokens::text::SM))
                                .text_color(pal.text_muted)
                                .child(div().flex_1().child(why))
                                .child(kbd_hint("↵", cx))
                                .child("restart"),
                        )
                    }),
            )
    }
}

/// The visible part of the emulator's grid, ready to paint.
fn grid_of(term: &Term<Listener>, pal: &Palette, focused: bool) -> Grid {
    let content = term.renderable_content();
    let offset = content.display_offset as i32;
    let colors = content.colors;
    let rows = term.screen_lines();
    let cursor = content.cursor;
    let cursor_at = (content.mode.contains(TermMode::SHOW_CURSOR) && cursor.shape != CursorShape::Hidden)
        .then(|| ((cursor.point.line.0 + offset) as usize, cursor.point.column.0));
    let block_cursor = focused && cursor.shape == CursorShape::Block;
    let custom_bg = colors[NamedColor::Background as usize].is_some();
    let mut grid = Grid::new(rows);
    for item in content.display_iter {
        let row = item.point.line.0 + offset;
        if row < 0 || row as usize >= rows {
            continue;
        }
        let row = row as usize;
        let col = item.point.column.0;
        let c = item.cell;
        if c.flags.intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER) {
            continue;
        }
        let mut fg = resolve(c.fg, colors, pal);
        let mut bg = resolve(c.bg, colors, pal);
        let mut plain_bg = !custom_bg && c.bg == Color::Named(NamedColor::Background);
        if c.flags.contains(Flags::INVERSE) {
            std::mem::swap(&mut fg, &mut bg);
            plain_bg = false;
        }
        if c.flags.contains(Flags::DIM) {
            fg = fg.opacity(0.66);
        }
        if c.flags.contains(Flags::HIDDEN) {
            fg = bg;
        }
        if content.selection.is_some_and(|s| s.contains(item.point)) {
            bg = pal.brand.opacity(0.35);
            plain_bg = false;
        }
        if block_cursor && cursor_at == Some((row, col)) {
            bg = pal.text;
            fg = pal.code_bg;
            plain_bg = false;
        }
        let mut text = String::new();
        text.push(if c.c == '\t' || c.c == '\0' { ' ' } else { c.c });
        if let Some(zw) = c.zerowidth() {
            text.extend(zw.iter());
        }
        let style = CellStyle {
            bold: c.flags.contains(Flags::BOLD),
            italic: c.flags.contains(Flags::ITALIC),
            underline: c.flags.intersects(Flags::ALL_UNDERLINES),
            wavy: c.flags.contains(Flags::UNDERCURL),
            strike: c.flags.contains(Flags::STRIKEOUT),
        };
        grid.put(row, col, &text, c.flags.contains(Flags::WIDE_CHAR), fg, (!plain_bg).then_some(bg), style);
    }
    let look = match (focused, cursor.shape) {
        (true, CursorShape::Block) => CursorLook::Filled,
        (true, CursorShape::Beam) => CursorLook::Beam,
        (true, CursorShape::Underline) => CursorLook::Underline,
        _ => CursorLook::Outline,
    };
    grid.cursor = cursor_at.map(|(row, col)| (row, col, look));
    grid
}

/// Shortcuts that stay with the app while the terminal has focus.
fn is_app_key(ks: &Keystroke) -> bool {
    let m = &ks.modifiers;
    if matches!(ks.key.as_str(), "shift" | "control" | "alt" | "platform" | "function") {
        return true;
    }
    // The command palette, as in VS Code.
    if ks.key == "f1" && !m.modified() {
        return true;
    }
    // Toggle the terminal; and on macOS every ⌘ shortcut belongs to the app.
    if m.control && matches!(ks.key.as_str(), "`" | "~") {
        return true;
    }
    if cfg!(target_os = "macos") {
        return m.platform && !matches!(ks.key.as_str(), "c" | "v");
    }
    // Ctrl+Shift shortcuts (the command palette, new design, resume …) except copy and paste.
    m.control && m.shift && !matches!(ks.key.as_str(), "c" | "v")
}

fn rgb_hsla(c: Rgb) -> Hsla {
    mothr_ui::terminal::rgb_hsla(c.r, c.g, c.b)
}

/// A color of the 256-color table (or one of the special named slots past it).
fn resolve_index(i: usize, colors: &Colors, pal: &Palette) -> Hsla {
    if let Some(c) = colors[i] {
        return rgb_hsla(c);
    }
    table_color(i, pal)
}

fn resolve(color: Color, colors: &Colors, pal: &Palette) -> Hsla {
    match color {
        Color::Spec(c) => rgb_hsla(c),
        Color::Indexed(i) => resolve_index(i as usize, colors, pal),
        Color::Named(n) => {
            if let Some(c) = colors[n as usize] {
                return rgb_hsla(c);
            }
            match n {
                NamedColor::Foreground | NamedColor::BrightForeground | NamedColor::Cursor => pal.text,
                NamedColor::Background => pal.code_bg,
                NamedColor::DimForeground => pal.text_muted,
                NamedColor::DimBlack => pal.ansi[0].opacity(0.7),
                NamedColor::DimRed => pal.ansi[1].opacity(0.7),
                NamedColor::DimGreen => pal.ansi[2].opacity(0.7),
                NamedColor::DimYellow => pal.ansi[3].opacity(0.7),
                NamedColor::DimBlue => pal.ansi[4].opacity(0.7),
                NamedColor::DimMagenta => pal.ansi[5].opacity(0.7),
                NamedColor::DimCyan => pal.ansi[6].opacity(0.7),
                NamedColor::DimWhite => pal.ansi[7].opacity(0.7),
                n => pal.ansi[(n as usize).min(15)],
            }
        }
    }
}

#[cfg(test)]
mod tests {
    // Not `super::*`: GPUI's glob brings its own `test` attribute.
    use super::is_app_key;
    use gpui_kit::Keystroke;

    fn ks(s: &'static str) -> Keystroke {
        Keystroke::parse(s).unwrap()
    }

    #[test]
    fn app_keeps_its_shortcuts() {
        assert!(is_app_key(&ks("ctrl-`")));
        assert!(is_app_key(&ks("f1")));
        assert!(!is_app_key(&ks("shift-f1")));
        if !cfg!(target_os = "macos") {
            assert!(is_app_key(&ks("ctrl-shift-p")));
            assert!(!is_app_key(&ks("ctrl-shift-c")));
            assert!(!is_app_key(&ks("ctrl-p")));
        }
    }
}
