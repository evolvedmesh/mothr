//! The palette on screen: a box over a list, over the top of the window.

use super::search::{self, Candidate, Group, Hits};
use super::{Act, Ask, Command, Commands, Keys, PREFIXES, Pick, Run, Sources, history};
use crate::ui::kit::*;
use crate::ui::tokens::{self, sz};
use gpui_kit::component::{
    ActiveTheme as _, Sizable as _, h_flex,
    input::{Input, InputEvent, InputState},
    kbd::Kbd,
    v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::ops::Range;
use std::rc::Rc;

actions!(palette, [Next, Previous, First, Last, NextPage, PreviousPage, Accept, AcceptBeside, Dismiss]);

const WIDTH: f32 = 600.;
const ROW: f32 = 26.;
/// The tallest the list gets, in rows.
const ROWS: usize = 17;
/// Chats offered below the commands a search finds.
const CHATS: usize = 8;

pub(super) fn init(cx: &mut App) {
    // Bound for the box inside the palette, ahead of what a text box does with these keys.
    let here = Some("CommandPalette > Input");
    cx.bind_keys([
        KeyBinding::new("down", Next, here),
        KeyBinding::new("up", Previous, here),
        KeyBinding::new("ctrl-n", Next, here),
        KeyBinding::new("ctrl-p", Previous, here),
        KeyBinding::new("pagedown", NextPage, here),
        KeyBinding::new("pageup", PreviousPage, here),
        KeyBinding::new("ctrl-home", First, here),
        KeyBinding::new("ctrl-end", Last, here),
        #[cfg(target_os = "macos")]
        KeyBinding::new("cmd-up", First, here),
        #[cfg(target_os = "macos")]
        KeyBinding::new("cmd-down", Last, here),
        KeyBinding::new("enter", Accept, here),
        KeyBinding::new(if cfg!(target_os = "macos") { "cmd-enter" } else { "ctrl-enter" }, AcceptBeside, here),
        KeyBinding::new("escape", Dismiss, here),
    ]);
}

/// How the palette went away.
#[derive(Clone)]
pub enum Close {
    /// Dismissed.
    Dismissed,
    /// The keyboard went elsewhere, and stays there.
    Left,
    /// A command was chosen: run it.
    Run(Run),
}

pub enum PaletteEvent {
    Close(Close),
}

impl EventEmitter<PaletteEvent> for Palette {}

/// What the box is for right now.
enum Level {
    /// What the prefix says.
    Root,
    Pick(Pick),
    Ask(Rc<Ask>),
}

struct Row {
    command: Command,
    hits: Hits,
    /// Heads the rows from here on.
    group: Option<&'static str>,
}

pub struct Palette {
    sources: Sources,
    level: Level,
    input: Entity<InputState>,
    rows: Vec<Row>,
    selected: usize,
    /// Why the text asked for can't be used.
    error: Option<&'static str>,
    /// Something was previewed and not put back yet.
    previewed: bool,
    scroll: UniformListScrollHandle,
    _sub: Subscription,
}

/// The prefix `text` starts with, and the rest.
fn split(text: &str) -> (&'static str, &str) {
    PREFIXES.iter().map(|(p, _)| *p).filter(|p| !p.is_empty()).find_map(|p| Some((p, text.strip_prefix(p)?))).unwrap_or(("", text))
}

/// The items a query finds in a plain list.
fn found_in(list: &[Command], query: &str) -> Vec<Row> {
    let texts: Vec<(String, String)> = list.iter().map(|c| (c.label(), format!("{} {} {}", c.detail, c.about, c.aliases.join(" ")))).collect();
    let all: Vec<(&str, &str)> = texts.iter().map(|(l, d)| (l.as_str(), d.as_str())).collect();
    search::items(query, &all).into_iter().map(|(i, hits)| Row { command: list[i].clone(), hits, group: None }).collect()
}

impl Palette {
    pub(super) fn new(sources: Sources, text: &str, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let input = cx.new(|cx| InputState::new(window, cx).default_value(text.to_string()));
        let sub = cx.subscribe_in(&input, window, |this, _, ev: &InputEvent, window, cx| match ev {
            InputEvent::Change => this.refresh(window, cx),
            InputEvent::Blur => {
                this.revert(window, cx);
                cx.emit(PaletteEvent::Close(Close::Left));
            }
            _ => {}
        });
        let mut this = Self { sources, level: Level::Root, input, rows: vec![], selected: 0, error: None, previewed: false, scroll: UniformListScrollHandle::new(), _sub: sub };
        this.input.update(cx, |i, cx| i.set_placeholder("Go to a chat by its title, repo or computer (> for commands, ? for more)", window, cx));
        this.refresh(window, cx);
        this
    }

    pub(super) fn focus(&self, window: &mut Window, cx: &mut Context<Self>) {
        let end = self.input.read(cx).value().len();
        self.input.update(cx, |i, cx| {
            i.focus(window, cx);
            i.set_selected_range(end..end, cx);
        });
    }

    /// The palette was asked for once more with `text`. False if it shows something else now.
    pub(super) fn again(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let value = self.input.read(cx).value();
        if !matches!(self.level, Level::Root) || split(&value).0 != split(text).0 {
            return false;
        }
        self.input.update(cx, |i, cx| {
            i.focus(window, cx);
            i.set_selected_range(split(text).0.len()..value.len(), cx);
        });
        true
    }

    /// Put back what moving through a list previewed.
    pub(super) fn revert(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if std::mem::take(&mut self.previewed)
            && let Level::Pick(Pick { revert: Some(revert), .. }) = &self.level
        {
            revert.clone()(window, cx);
        }
    }

    /// List what the text in the box finds.
    fn refresh(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.input.read(cx).value();
        self.error = None;
        let mut current = 0;
        self.rows = match &self.level {
            Level::Ask(_) => vec![],
            Level::Pick(pick) => {
                let rows = found_in(&pick.items, &text);
                if text.trim().is_empty() {
                    current = rows.iter().position(|r| r.command.on).unwrap_or(0);
                }
                rows
            }
            Level::Root => match split(&text) {
                (">", query) => self.commands(query, cx),
                ("@", query) => {
                    let settings: Vec<Command> = self.sources.commands.0.iter().filter(|c| c.category == "Settings").cloned().map(|c| Command { category: "", ..c }).collect();
                    found_in(&settings, query)
                }
                ("#", query) => match self.sources.repos.clone() {
                    Some(repos) => repos(query.trim(), cx).0.into_iter().map(|command| Row { hits: search::matches(query, &command.label()).unwrap_or_default(), command, group: None }).collect(),
                    None => vec![],
                },
                ("?", query) => {
                    let mut help = Commands::default();
                    for (prefix, what) in PREFIXES {
                        let title = if prefix.is_empty() { "…" } else { prefix };
                        help.push(Command::new("", title.into(), Act::Type(prefix))).detail(what);
                    }
                    found_in(&help.0, query)
                }
                (_, query) => found_in(&self.sources.chats.0, query),
            },
        };
        self.selected = current;
        self.scroll.scroll_to_item(current, if current == 0 { ScrollStrategy::Top } else { ScrollStrategy::Center });
        if self.previewed {
            self.preview(window, cx);
        }
        cx.notify();
    }

    fn commands(&self, query: &str, cx: &mut App) -> Vec<Row> {
        let all = &self.sources.commands.0;
        let labels: Vec<String> = all.iter().map(Command::label).collect();
        let about: Vec<[&str; 2]> = all.iter().map(|c| [c.detail.as_str(), c.about.as_str()]).collect();
        let candidates: Vec<Candidate> = all.iter().zip(&labels).zip(&about).map(|((c, label), about)| Candidate { id: &c.id, label, aliases: &c.aliases, about }).collect();
        let found = search::commands(query, &candidates, history(cx).ids());
        let mut last = None;
        let mut rows: Vec<Row> = vec![];
        for f in found {
            let group = match f.group {
                Group::Recent => "recently used",
                Group::Other => "other commands",
                Group::Similar => "similar commands",
            };
            let starts = last.replace(f.group) != Some(f.group);
            // Without recent ones above, plain commands need no heading.
            let heads = starts && (f.group != Group::Other || !rows.is_empty());
            rows.push(Row { command: all[f.index].clone(), hits: f.hits, group: heads.then_some(group) });
        }
        if query.trim().chars().count() > 1 {
            let mut chats = found_in(&self.sources.chats.0, query);
            chats.truncate(CHATS);
            if let Some(first) = chats.first_mut() {
                first.group = Some("chats");
            }
            rows.extend(chats);
        }
        rows
    }

    fn select(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.selected = index;
        self.scroll.scroll_to_item(index, ScrollStrategy::Nearest);
        self.preview(window, cx);
        cx.notify();
    }

    fn preview(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(preview) = self.rows.get(self.selected).and_then(|r| r.command.preview.clone()) {
            self.previewed = true;
            preview(window, cx);
        }
    }

    /// Move by `by` rows, around the ends.
    fn step(&mut self, by: isize, window: &mut Window, cx: &mut Context<Self>) {
        let n = self.rows.len() as isize;
        if n > 0 {
            self.select((self.selected as isize + by).rem_euclid(n) as usize, window, cx);
        }
    }

    /// Move by a page, up to the ends.
    fn page(&mut self, by: isize, window: &mut Window, cx: &mut Context<Self>) {
        let n = self.rows.len() as isize;
        if n > 0 {
            self.select((self.selected as isize + by * (ROWS as isize - 1)).clamp(0, n - 1) as usize, window, cx);
        }
    }

    /// Move to the first row, or the last one.
    fn end(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(last) = self.rows.len().checked_sub(1) {
            self.select(index.min(last), window, cx);
        }
    }

    fn accept(&mut self, beside: bool, window: &mut Window, cx: &mut Context<Self>) {
        if let Level::Ask(ask) = &self.level {
            let text = self.input.read(cx).value().to_string();
            self.error = (ask.check)(&text);
            if self.error.is_some() {
                return cx.notify();
            }
            let done = ask.done.clone();
            let run: Run = Rc::new(move |window, cx| done(text.clone(), window, cx));
            return cx.emit(PaletteEvent::Close(Close::Run(run)));
        }
        let Some(row) = self.rows.get(self.selected) else { return };
        let Command { id, act, beside: run_beside, .. } = row.command.clone();
        // Chats and the items of a list are not commands to remember.
        if matches!(self.level, Level::Root) && self.sources.commands.0.iter().any(|c| c.id == id) {
            history(cx).used(&id);
        }
        match act {
            Act::Run(run) => {
                let run = run_beside.filter(|_| beside).unwrap_or(run);
                cx.emit(PaletteEvent::Close(Close::Run(run)));
            }
            Act::Pick(build) => {
                let pick = build(window, cx);
                let placeholder = pick.placeholder.clone();
                self.go(Level::Pick(pick), "", placeholder, window, cx);
            }
            Act::Ask(ask) => {
                let (value, prompt) = (ask.value.clone(), ask.prompt.clone());
                self.go(Level::Ask(ask), &value, prompt, window, cx);
            }
            Act::Type(prefix) => {
                self.input.update(cx, |i, cx| i.set_value(prefix, window, cx));
                self.focus(window, cx);
                self.refresh(window, cx);
            }
        }
    }

    /// Use the box for `level`, with `text` in it, selected.
    fn go(&mut self, level: Level, text: &str, placeholder: SharedString, window: &mut Window, cx: &mut Context<Self>) {
        self.level = level;
        self.input.update(cx, |i, cx| {
            i.set_placeholder(placeholder, window, cx);
            i.set_value(text.to_string(), window, cx);
            i.set_selected_range(0..text.len(), cx);
        });
        self.refresh(window, cx);
    }

    fn dismiss(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.revert(window, cx);
        cx.emit(PaletteEvent::Close(Close::Dismissed));
    }

    fn render_rows(&mut self, range: Range<usize>, window: &mut Window, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let pal = tokens::p(cx);
        range
            .filter_map(|i| {
                let row = self.rows.get(i)?;
                let c = &row.command;
                let selected = i == self.selected;
                let keys = c.keys.as_ref().and_then(|k| match k {
                    Keys::Action(a) => Kbd::global_binding_for_action(&**a, window),
                    Keys::Stroke(s) => Some(Kbd::new(s.clone())),
                });
                Some(
                    h_flex()
                        .id(("palette-row", i))
                        .w_full()
                        .h(sz(ROW))
                        .px(sz(6.))
                        // The line above a group is the row's own, so every row is as tall.
                        .child(
                            h_flex()
                                .size_full()
                                .px(sz(8.))
                                .gap(sz(8.))
                                .items_center()
                                .cursor_pointer()
                                .rounded(sz(tokens::radius::XS))
                                .when(row.group.is_some() && i > 0, |d| d.border_t_1().border_color(pal.border_strong))
                                .map(|d| if selected { d.bg(pal.brand_soft) } else { d.hover(|d| d.bg(pal.surface_hover)) })
                                .when_some(c.icon, |d, name| d.child(icon(name).flex_none().size(sz(14.)).text_color(pal.text_muted)))
                                .child(highlighted(&c.label(), &row.hits, pal.text, pal.brand).flex_shrink(1.).whitespace_nowrap())
                                .child(div().flex_1().min_w_0().truncate().text_size(sz(tokens::text::SM)).text_color(pal.text_faint).child(c.detail.clone()))
                                .when(c.on, |d| d.child(icon("check").flex_none().size(sz(13.)).text_color(pal.text_muted)))
                                .when_some(row.group, |d, group| d.child(div().flex_none().text_size(sz(tokens::text::XS)).text_color(pal.text_faint).child(group)))
                                .when_some(keys, |d, keys| d.child(keys.flex_none())),
                        )
                        .on_click(cx.listener(move |this, ev: &ClickEvent, window, cx| {
                            this.selected = i;
                            this.accept(ev.modifiers().secondary(cx), window, cx);
                        }))
                        .into_any_element(),
                )
            })
            .collect()
    }
}

impl Render for Palette {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let pal = tokens::p(cx);
        let ask = match &self.level {
            Level::Ask(ask) => Some(ask.prompt.clone()),
            _ => None,
        };
        let count = self.rows.len();
        let quiet = |text: SharedString, color: Hsla| div().px(sz(14.)).pb(sz(8.)).text_size(sz(tokens::text::SM)).text_color(color).child(text);
        let body = match ask {
            Some(prompt) => match self.error {
                Some(error) => quiet(error.into(), pal.danger).into_any_element(),
                None => quiet(format!("{prompt} (Press 'Enter' to confirm or 'Escape' to cancel)").into(), pal.text_muted).into_any_element(),
            },
            None if count == 0 => quiet("No matching results".into(), pal.text_muted).into_any_element(),
            None => uniform_list("palette-rows", count, cx.processor(|this, range: Range<usize>, window, cx| this.render_rows(range, window, cx)))
                .h(sz(ROW * count.min(ROWS) as f32))
                .mb(sz(6.))
                .track_scroll(&self.scroll)
                .into_any_element(),
        };
        v_flex()
            .id("command-palette")
            .key_context("CommandPalette")
            .occlude()
            .on_action(cx.listener(|this, _: &Next, window, cx| this.step(1, window, cx)))
            .on_action(cx.listener(|this, _: &Previous, window, cx| this.step(-1, window, cx)))
            .on_action(cx.listener(|this, _: &NextPage, window, cx| this.page(1, window, cx)))
            .on_action(cx.listener(|this, _: &PreviousPage, window, cx| this.page(-1, window, cx)))
            .on_action(cx.listener(|this, _: &First, window, cx| this.end(0, window, cx)))
            .on_action(cx.listener(|this, _: &Last, window, cx| this.end(usize::MAX, window, cx)))
            .on_action(cx.listener(|this, _: &Accept, window, cx| this.accept(false, window, cx)))
            .on_action(cx.listener(|this, _: &AcceptBeside, window, cx| this.accept(true, window, cx)))
            .on_action(cx.listener(|this, _: &Dismiss, window, cx| this.dismiss(window, cx)))
            // Not a backdrop: the click also lands on what it was for.
            .on_mouse_down_out(cx.listener(|this, _, window, cx| this.dismiss(window, cx)))
            .w(sz(WIDTH).min(window.viewport_size().width - sz(24.)))
            .rounded(sz(tokens::radius::LG))
            .border_1()
            .border_color(pal.border_strong)
            .bg(pal.raised)
            .shadow(tokens::shadow_lg(&pal))
            .overflow_hidden()
            .text_size(sz(tokens::text::BASE))
            .text_color(pal.text)
            .font_family(cx.theme().font_family.clone())
            .child(div().p(sz(6.)).child(Input::new(&self.input).small()))
            .child(body)
    }
}
