//! A chat's transcript: messages, thinking, tool calls with their diffs, permission requests,
//! plans, artifacts, and how they arrive while an agent works.
//!
//! It draws and answers by itself through its [`Host`]; what leads out of the transcript is a
//! [`TranscriptEvent`] for the view it sits in.
//!
//! It is a column of [`Row`]s. Under a finger only the rows on screen are laid out, in a [`list`]
//! that remembers the heights of the others: a phone has to draw a frame of a fling in a few
//! milliseconds however long the chat is, and older pages come by themselves on the way up. With
//! a mouse the newest rows are all laid out, so a selection can run on through what scrolled away.

use super::artifact;
use super::commit_ref;
use super::diff::{InlineDiffs, stat_label};
use super::host::{ChatStyle, HostRef, Paging};
use super::kit::*;
use super::menus::{self, MenuHost};
use super::message::*;
use super::theme::card;
use super::tokens::{self, sz};
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Sizable as _,
    button::{Button, ButtonVariants as _},
    h_flex,
    menu::ContextMenuExt as _,
    spinner::Spinner,
    text::{TextView, TextViewState},
    v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use mothr_core::*;
use std::collections::{HashMap, HashSet};
use std::hash::{Hash as _, Hasher as _};
use std::time::Duration;
use web_time::Instant;

/// Newest entries a chat builds at first, and how many more "Show earlier" adds.
const INITIAL_SHOWN: usize = 120;
const EARLIER_STEP: usize = 200;

/// How far beyond the screen rows are measured. A row that was never measured counts as nothing
/// high, so this is also how far a fling can go in one frame.
const OVERDRAW: f32 = 1600.;

/// The page before is fetched when this many rows are left above the screen, a few screens
/// early: at a normal pace it is there before the user is.
const ROWS_AHEAD: usize = 14;

/// How long an entry that arrives while the chat is open takes to rise and fade into place.
const ENTRY_IN: Duration = Duration::from_millis(260);

pub enum TranscriptEvent {
    /// A subagent's chat.
    OpenChat(SessionId),
    OpenArtifact(EntryId),
    /// The chat's changes, from an edit under review.
    OpenChanges,
    /// Put a message back in the composer, to change and send again.
    Edit { entry: EntryId, text: String },
    /// Answer under this text.
    Quote(String),
}

impl EventEmitter<TranscriptEvent> for Transcript {}

/// One line of the transcript: an entry, or a run of finished steps folded into a line.
struct Row {
    /// The id of the entry or of the run; what a row is known by from one frame to the next.
    key: EntryId,
    /// The id of the last entry it stands for: a run gets another key when it grows upwards.
    last: EntryId,
    what: What,
    /// A step of the opened run above it.
    nested: bool,
    /// The last words of a turn, which carry the actions for the reply on a phone.
    closing: bool,
    /// Changes when the row may have another height.
    print: u64,
}

enum What {
    /// The entry at this index.
    Entry(usize),
    Steps(Steps, DiffStats),
    Working,
}

/// What of the app's state the rows were made from, besides the entries.
#[derive(PartialEq, Clone, Copy)]
struct Basis {
    style: ChatStyle,
    entries: usize,
    status: u64,
    scale: f32,
}

pub struct Transcript {
    id: SessionId,
    host: HostRef,
    /// The rows as last laid out.
    rows: Vec<Row>,
    basis: Option<Basis>,
    /// The chat, or what is unfolded, changed since the rows were made.
    stale: bool,
    /// The rows under a finger: where they are scrolled to and how high each one is.
    list: ListState,
    /// How much of the screen the rows had when last drawn.
    high: Pixels,
    /// The end is being scrolled to since then.
    gliding: bool,
    /// The user message whose actions are shown, on a phone.
    acting: Option<EntryId>,
    markdown: HashMap<EntryId, (Entity<TextViewState>, usize)>,
    /// Long replies are parsed in the background and get their height then.
    _parsed: HashMap<EntryId, Subscription>,
    /// Every entry this view has seen; the ones it has not seen yet arrived since the last frame.
    known: HashSet<EntryId>,
    /// Entries that arrived while the chat was open, and when: they ease in ([`ENTRY_IN`]).
    arrived: HashMap<EntryId, Instant>,
    expanded: HashSet<EntryId>,
    scroll: ScrollHandle,
    follow: bool,
    /// How many of the newest entries are built; "Show earlier" raises it.
    shown: usize,
    /// Diffs shown inside tool and review cards.
    diffs: InlineDiffs,
    /// The user message being edited in the composer.
    editing: Option<EntryId>,
    /// The view around has a place to show the chat's changes.
    changes_panel: bool,
    /// A message's right-click menu, while it is open.
    menu: MenuHost,
}

impl Transcript {
    pub fn new(id: SessionId, host: HostRef, cx: &mut Context<Self>) -> Self {
        // What is already in the transcript shows as it is; only what arrives later eases in.
        let known = host.session(id, cx).map(|s| s.entries.iter().map(|e| e.id().to_string()).collect()).unwrap_or_default();
        let scroll = ScrollHandle::new();
        scroll.scroll_to_bottom();
        let list = ListState::new(0, ListAlignment::Top, px(OVERDRAW));
        list.set_follow_mode(FollowMode::Tail);
        let me = cx.weak_entity();
        list.set_scroll_handler(move |_, window, cx| {
            // The list is borrowed while it tells.
            let me = me.clone();
            window.defer(cx, move |_, cx| {
                me.update(cx, |this, cx| {
                    this.gliding = false;
                    this.load_ahead(cx);
                })
                .ok();
            });
        });
        Self {
            id,
            host,
            rows: vec![],
            basis: None,
            stale: true,
            list,
            high: px(0.),
            gliding: false,
            acting: None,
            _parsed: HashMap::new(),
            markdown: HashMap::new(),
            known,
            arrived: HashMap::new(),
            expanded: HashSet::new(),
            scroll,
            follow: true,
            shown: INITIAL_SHOWN,
            diffs: InlineDiffs::default(),
            editing: None,
            changes_panel: false,
            menu: MenuHost::default(),
        }
    }

    /// Offer "Open in Changes" on an edit under review.
    pub fn with_changes_panel(mut self) -> Self {
        self.changes_panel = true;
        self
    }

    /// The chat changed: keep the end in view while following it.
    pub fn changed(&mut self, cx: &mut Context<Self>) {
        if self.follow {
            self.scroll.scroll_to_bottom();
        }
        self.stale = true;
        cx.notify();
    }

    /// Show the newest entry and follow the chat from there.
    pub fn scroll_to_end(&mut self, cx: &mut Context<Self>) {
        self.follow = true;
        self.scroll.scroll_to_bottom();
        self.list.set_follow_mode(FollowMode::Tail);
        cx.notify();
    }

    pub fn scroll_to_top(&mut self, cx: &mut Context<Self>) {
        self.follow = false;
        self.scroll.set_offset(point(px(0.), px(0.)));
        self.list.scroll_to(ListOffset::default());
        cx.notify();
    }

    /// Scroll to the newest entry the way a finger would, and follow the chat from there.
    fn glide_to_end(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if cx.reduce_motion() {
            return self.scroll_to_end(cx);
        }
        let screen = self.list.viewport_bounds().size.height;
        let left = self.left_below();
        // From far up only the last stretch is worth watching.
        if left > screen * 2. {
            self.list.scroll_by(left - screen * 2.);
        }
        self.gliding = true;
        self.glide(window, cx);
    }

    fn left_below(&self) -> Pixels {
        self.list.max_offset_for_scrollbar().y + self.list.scroll_px_offset_for_scrollbar().y
    }

    fn glide(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        cx.notify();
        cx.on_next_frame(window, |this, window, cx| {
            if !this.gliding {
                return; // A finger took over.
            }
            let left = this.left_below();
            if left <= px(2.) {
                this.gliding = false;
                return this.scroll_to_end(cx);
            }
            this.list.scroll_by((left * 0.2).max(px(1.)));
            this.glide(window, cx);
        });
    }

    /// Fetch the page before the rows held once the user gets near it.
    fn load_ahead(&mut self, cx: &mut Context<Self>) {
        let paging = self.host.paging(self.id, cx);
        if paging.has_earlier && !paging.loading_earlier && !paging.loading && self.list.logical_scroll_top().item_ix < ROWS_AHEAD {
            self.host.load_earlier(self.id, cx);
        }
    }

    /// A row may have another height than when it was last on screen.
    fn remeasure(&self, key: &str) {
        if let Some(i) = self.rows.iter().rposition(|r| r.key == key) {
            self.list.remeasure_items(i..i + 1);
        }
    }

    /// Show what can be done with a message of the user's, or put it away again.
    fn act_on(&mut self, id: &str, cx: &mut Context<Self>) {
        let before = self.acting.take();
        if before.as_deref() != Some(id) {
            self.acting = Some(id.to_string());
        }
        for key in before.iter().chain(self.acting.iter()) {
            self.remeasure(key);
        }
        self.list.pause_following_tail();
        cx.notify();
    }

    /// Open or close a step, a run of steps or a thought.
    fn toggle(&mut self, key: &str, cx: &mut Context<Self>) {
        if !self.expanded.remove(key) {
            self.expanded.insert(key.to_string());
        }
        self.stale = true;
        // What was tapped stays where it is; the end moves instead.
        self.list.pause_following_tail();
        cx.notify();
    }

    /// Whether steps before the ones on screen can be shown.
    pub fn has_earlier(&self, cx: &App) -> bool {
        self.host.paging(self.id, cx).has_earlier || (!tokens::touch() && self.host.session(self.id, cx).is_some_and(|s| s.entries.len() > self.shown))
    }

    /// Show the steps before the ones on screen, fetching them when they aren't here yet.
    pub fn show_earlier(&mut self, cx: &mut Context<Self>) {
        if self.host.session(self.id, cx).is_some_and(|s| s.entries.len() <= self.shown) {
            self.host.load_earlier(self.id, cx);
        }
        // What arrives goes above what is built: let it all show.
        self.shown += EARLIER_STEP;
        cx.notify();
    }

    /// Unfold every step, group of steps and thought.
    pub fn expand_all(&mut self, cx: &mut Context<Self>) {
        let Some(s) = self.host.session(self.id, cx) else { return };
        let mut keys: Vec<EntryId> = s.entries.iter().filter(|e| matches!(e, Entry::Tool(_) | Entry::Thinking { .. })).map(|e| e.id().to_string()).collect();
        keys.extend(fold_steps(&s.entries).into_iter().filter_map(|f| match f {
            Fold::Steps(steps) => Some(steps.id),
            Fold::Entry(_) => None,
        }));
        self.expanded.extend(keys);
        self.stale = true;
        cx.notify();
    }

    pub fn collapse_all(&mut self, cx: &mut Context<Self>) {
        self.expanded.clear();
        self.stale = true;
        cx.notify();
    }

    /// Whether anything is unfolded.
    pub fn any_expanded(&self) -> bool {
        !self.expanded.is_empty()
    }

    /// A reply's words without its Markdown, once it has been on screen.
    pub fn plain_text(&self, entry: &str, cx: &App) -> Option<String> {
        self.markdown.get(entry).map(|(state, _)| state.read(cx).rendered_text().as_str().to_string())
    }

    pub fn set_editing(&mut self, entry: Option<EntryId>, cx: &mut Context<Self>) {
        if self.editing != entry {
            self.editing = entry;
            cx.notify();
        }
    }

    /// Lines added and removed by `diffs`, counted once per version of an edit.
    pub fn stats(&mut self, diffs: &[FileDiff]) -> DiffStats {
        self.diffs.stats(diffs)
    }

    /// A message's right-click menu: the link under the pointer, the selection, then the message.
    fn open_message_menu(&mut self, entry: &str, link: Option<SharedString>, at: Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(s) = self.host.session(self.id, cx) else { return };
        let found = s.entries.iter().find(|e| e.id() == entry).and_then(|e| match e {
            Entry::User { text, agent_ref, .. } => Some((text.clone(), true, s.meta.agent.supports_edit() && s.meta.parent.is_none() && agent_ref.is_some())),
            Entry::Assistant { text, .. } => Some((text.clone(), false, false)),
            _ => None,
        });
        let Some((text, user, editable)) = found else { return };
        let composer = !s.meta.is_subagent();
        let selection = gpui_kit::base::TextSelection::selected_text(window, cx);
        // A selection that ends a block brings its line break along.
        let selection = (!selection.trim().is_empty()).then(|| selection.trim_end_matches(['\n', '\r']).to_string());
        let state = self.markdown.get(entry).map(|(state, _)| state.clone());
        // A reply's Markdown source is what "Copy message" gives; the words as shown differ when it has any.
        let plain = state
            .as_ref()
            .map(|st| st.read(cx).rendered_text().as_str().to_string())
            .filter(|p| !user && !p.trim().is_empty() && p.trim() != text.trim());
        let (me, entry) = (cx.entity().downgrade(), entry.to_string());
        self.menu.clone().open(at, window, cx, move |mut menu, _, _| {
            if let Some(url) = &link {
                menu = menus::link_items(menu, url).separator();
            }
            if let Some(sel) = selection.clone() {
                menu = menu.item(super::menus::item("Copy selection").icon(icon("copy")).on_click(move |_, window, cx| menus::copy_text(sel.clone(), window, cx)));
            }
            let all = text.clone();
            menu = menu.item(super::menus::item("Copy message").icon(icon("copy")).on_click(move |_, window, cx| menus::copy_text(all.clone(), window, cx)));
            if let Some(plain) = plain {
                menu = menu.item(super::menus::item("Copy as plain text").icon(icon("file-text")).on_click(move |_, window, cx| menus::copy_text(plain.clone(), window, cx)));
            }
            if let Some(state) = state {
                menu = menu.item(super::menus::item("Select all").icon(icon("text-cursor")).on_click(move |_, _, cx| state.update(cx, |st, cx| st.select_all(cx))));
            }
            if composer {
                let quoted = selection.unwrap_or_else(|| text.clone());
                let me = me.clone();
                menu = menu.separator().item(super::menus::item("Quote in reply").icon(icon("text-quote")).on_click(move |_, window, cx| {
                    let _ = &window;
                    me.update(cx, |_, cx| cx.emit(TranscriptEvent::Quote(quoted.clone()))).ok();
                }));
            }
            if editable {
                menu = menu.item(super::menus::item("Edit and resend").icon(icon("pencil")).on_click(move |_, window, cx| {
                    let _ = &window;
                    me.update(cx, |_, cx| cx.emit(TranscriptEvent::Edit { entry: entry.clone(), text: text.clone() })).ok();
                }));
            }
            menu
        });
    }

    /// Opens the message's menu on a right-click that no link took.
    fn message_menu_listener(&self, entry: &str, cx: &mut Context<Self>) -> impl Fn(&MouseUpEvent, &mut Window, &mut App) + 'static {
        let entry = entry.to_string();
        cx.listener(move |this, ev: &MouseUpEvent, window, cx| {
            cx.stop_propagation();
            this.open_message_menu(&entry, None, ev.position, window, cx);
        })
    }

    /// Links in a message: a click opens one, a right-click opens the message's menu with it.
    fn link_clicks(&self, entry: &str, cx: &mut Context<Self>) -> impl Fn(&SharedString, &ClickEvent, &mut Window, &mut App) + Send + Sync + 'static {
        let (me, entry) = (cx.entity().downgrade(), entry.to_string());
        move |url, ev, window, cx| {
            if ev.is_right_click() {
                me.update(cx, |this, cx| this.open_message_menu(&entry, Some(url.clone()), ev.position(), window, cx)).ok();
            } else {
                cx.open_url(url);
            }
        }
    }

    /// Keep a markdown state per assistant entry, syncing streamed text incrementally.
    ///
    /// `streamed` text fades in as it arrives, its first chunk included: the state starts empty
    /// and takes the text as an append, which is what the fade follows.
    fn markdown_for(&mut self, id: &str, text: &str, streamed: bool, cx: &mut Context<Self>) -> Entity<TextViewState> {
        // A single newline is a line break in every message; the text grows only at its end, so
        // what the view already has stays a prefix of what it gets next.
        let t = soft_breaks(text);
        if let Some((state, len)) = self.markdown.get_mut(id) {
            if *len != t.len() {
                let state = state.clone();
                if t.len() > *len && t.is_char_boundary(*len) {
                    let delta = t[*len..].to_string();
                    state.update(cx, |s, cx| s.push_str(&delta, cx));
                } else {
                    state.update(cx, |s, cx| s.set_text(&t, cx));
                }
                *len = t.len();
            }
            return state.clone();
        }
        let state = if streamed {
            let state = cx.new(|cx| TextViewState::markdown("", cx).selectable(true).motion(stream_motion()));
            state.update(cx, |s, cx| s.push_str(&t, cx));
            state
        } else {
            cx.new(|cx| TextViewState::markdown(&t, cx).selectable(true))
        };
        self.markdown.insert(id.to_string(), (state.clone(), t.len()));
        if !tokens::touch() {
            return state;
        }
        let key = id.to_string();
        self._parsed.insert(
            key.clone(),
            cx.observe(&state, move |this, _, cx| {
                this.remeasure(&key);
                cx.notify();
            }),
        );
        state
    }

    fn render_entry(&mut self, e: &Entry, live: bool, closing: bool, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        match e {
            Entry::User { id, text, attachments, agent_ref, .. } => {
                let pal = tokens::p(cx);
                let editable = self.host.session(self.id, cx).is_some_and(|s| s.meta.agent.supports_edit() && s.meta.parent.is_none() && agent_ref.is_some());
                let group: SharedString = format!("msg-{id}").into();
                let copy_text = text.clone();
                let edit_text = text.clone();
                let eid = id.clone();
                let being_edited = self.editing.as_deref() == Some(id.as_str());
                let (touch, tapped) = (tokens::touch(), id.clone());
                // Nothing hovers under a finger: a tap on the message brings its actions.
                let actions = !touch || self.acting.as_deref() == Some(id.as_str());
                v_flex()
                    .group(group.clone())
                    .w_full()
                    .items_end()
                    .gap(sz(4.))
                    .child(
                        // A row gives the bubble a definite width to wrap in: it takes what its
                        // text needs, up to 82% of the transcript, and long lines wrap inside it
                        // instead of pushing it out over the sidebar.
                        h_flex().w_full().justify_end().child(
                        v_flex()
                            .flex_shrink(1.)
                            .min_w_0()
                            .max_w(relative(0.82))
                            .gap_1()
                            .items_end()
                            .map(|d| {
                                let (body, refs) = commit_ref::split(text);
                                let d = if body.trim().is_empty() {
                                    d
                                } else {
                                    let state = self.markdown_for(id, &body, false, cx);
                                    let (menu, links) = (self.message_menu_listener(id, cx), self.link_clicks(id, cx));
                                    d.child(
                                        div()
                                            .id(ElementId::Name(format!("bubble-{id}").into()))
                                            .on_mouse_up(MouseButton::Right, menu)
                                            .when(touch, |d| d.on_click(cx.listener(move |this, _, _, cx| this.act_on(&tapped, cx))))
                                            .max_w_full()
                                            .min_w_0()
                                            .px(sz(16.))
                                            .py(sz(10.))
                                            .map(|d| if touch { d.rounded(sz(tokens::radius::XXL)) } else { d.rounded(sz(tokens::radius::XL)) })
                                            .rounded_br(sz(tokens::radius::SM))
                                            .bg(pal.surface_hover)
                                            .border_1()
                                            .border_color(match being_edited {
                                                true => pal.warning.opacity(0.6),
                                                false if touch => pal.surface_hover,
                                                false => pal.border,
                                            })
                                            .text_size(sz(tokens::text::READ))
                                            .line_height(relative(if touch { 1.45 } else { 1.55 }))
                                            .child(TextView::new(&state).selectable(true).style(markdown_style(cx)).code_block_actions(code_block_actions(group.clone())).on_link_click(links)),
                                    )
                                };
                                d.when(!refs.is_empty(), |d| {
                                    d.child(commit_ref::row().justify_end().children(refs.iter().enumerate().map(|(i, r)| commit_ref::card(r, ElementId::Name(format!("msg-commit-{id}-{i}").into()), &pal))))
                                })
                            })
                            .when(attachments.iter().any(|a| is_image(&a.path)), |d| {
                                d.child(h_flex().gap_2().flex_wrap().justify_end().children(
                                    attachments.iter().filter(|a| is_image(&a.path)).enumerate().map(|(i, a)| image_view(&a.path, &self.host.picture(&a.path, cx), format!("att-{id}-{i}"), 220., 160., cx)),
                                ))
                            })
                            .when(attachments.iter().any(|a| !is_image(&a.path)), |d| {
                                d.child(h_flex().gap_1().flex_wrap().children(attachments.iter().filter(|a| !is_image(&a.path)).map(|a| file_chip(&a.path, cx))))
                            }),
                        ),
                    )
                    .when(actions, |d| d.child(
                        msg_actions(group)
                            .child(msg_action(ElementId::Name(format!("copy-{id}").into()), "copy", "Copy", &pal).on_click(move |_, window, cx| {
                                menus::copy_text(copy_text.clone(), window, cx)
                            }))
                            .when(editable, |d| {
                                d.child(
                                    msg_action(ElementId::Name(format!("edit-{id}").into()), "pencil", "Edit and resend", &pal).on_click(cx.listener(
                                        move |_, _, _, cx| cx.emit(TranscriptEvent::Edit { entry: eid.clone(), text: edit_text.clone() }),
                                    )),
                                )
                            }),
                    ))
                    .into_any_element()
            }
            Entry::Assistant { id, text, streaming } => {
                let pal = tokens::p(cx);
                let state = self.markdown_for(id, text, *streaming, cx);
                let group: SharedString = format!("msg-{id}").into();
                let copy_text = text.clone();
                let (menu, links) = (self.message_menu_listener(id, cx), self.link_clicks(id, cx));
                v_flex()
                    .group(group.clone())
                    .w_full()
                    .gap(sz(4.))
                    .child(
                        div()
                            .on_mouse_up(MouseButton::Right, menu)
                            .w_full()
                            .text_size(sz(tokens::text::READ))
                            .line_height(tokens::leading())
                            .child(
                                TextView::new(&state)
                                    .selectable(true)
                                    .motion(stream_motion())
                                    .style(markdown_style(cx))
                                    .code_block_actions(code_block_actions(group.clone()))
                                    .on_link_click(links),
                            ),
                    )
                    .when(if tokens::touch() { closing } else { !*streaming }, |d| {
                        d.child(
                            msg_actions(group)
                                .child(msg_action(ElementId::Name(format!("copy-{id}").into()), "copy", "Copy", &pal).on_click(move |_, window, cx| {
                                    menus::copy_text(copy_text.clone(), window, cx)
                                })),
                        )
                    })
                    .into_any_element()
            }
            Entry::Thinking { id, text, streaming } => {
                let open = self.expanded.contains(id);
                let key = id.clone();
                let words = text.split_whitespace().count();
                v_flex()
                    .gap_1()
                    .child(
                        h_flex()
                            .id(ElementId::Name(format!("think-{id}").into()))
                            .gap_1()
                            .items_center()
                            .text_size(tokens::fine())
                            .text_color(theme.muted_foreground)
                            .cursor_pointer()
                            .on_click(cx.listener(move |this, _, _, cx| this.toggle(&key, cx)))
                            .child(icon("brain").size(sz(13.)))
                            .child(if *streaming && live {
                                shimmer_text("Thinking…", ElementId::Name(format!("tsh-{id}").into()), cx).into_any_element()
                            } else {
                                div().child(format!("Thought · {words} words")).into_any_element()
                            })
                            .child(icon(if open { "chevron-down" } else { "chevron-right" }).size(sz(12.)))
                            .context_menu({
                                let (text, key) = (text.clone(), id.clone());
                                let me = cx.entity().downgrade();
                                move |m, _, _| {
                                    let (text, key, me) = (text.clone(), key.clone(), me.clone());
                                    m.item(super::menus::item(if open { "Hide thinking" } else { "Show thinking" }).icon(icon(if open { "chevrons-down-up" } else { "brain" })).on_click(move |_, _, cx| {
                                        me.update(cx, |this, cx| this.toggle(&key, cx)).ok();
                                    }))
                                    .item(super::menus::item("Copy thinking").icon(icon("copy")).on_click(move |_, window, cx| menus::copy_text(text.clone(), window, cx)))
                                }
                            }),
                    )
                    .when(open, |d| {
                        d.child(
                            div()
                                .ml_2()
                                .pl_3()
                                .border_l_2()
                                .border_color(theme.border)
                                .text_size(tokens::fine())
                                .text_color(theme.muted_foreground)
                                .line_height(relative(1.55))
                                .child(text.clone()),
                        )
                    })
                    .into_any_element()
            }
            Entry::Tool(t) => self.render_tool(t, cx),
            Entry::Image { id, path, .. } => v_flex().w_full().child(image_view(path, &self.host.picture(path, cx), format!("img-{id}"), 520., 380., cx)).into_any_element(),
            Entry::Artifact { id, .. } => {
                let pal = tokens::p(cx);
                let Some(shown) = self.host.session(self.id, cx).and_then(|s| artifact::find_in(s, id)) else { return div().into_any_element() };
                let (host, chat, entry) = (self.host.clone(), self.id, id.clone());
                let (me, opened) = (cx.entity().downgrade(), id.clone());
                v_flex()
                    .w_full()
                    .child(artifact::card(
                        id,
                        &shown,
                        move |menu, cx| host.artifact_menu(chat, &entry, menu, cx),
                        move |_, _, cx| {
                            me.update(cx, |_, cx| cx.emit(TranscriptEvent::OpenArtifact(opened.clone()))).ok();
                        },
                        &pal,
                    ))
                    .into_any_element()
            }
            Entry::Plan { items, .. } => {
                let done = items.iter().filter(|i| i.status == PlanStatus::Completed).count();
                card(cx)
                    .p_3()
                    .child(
                        v_flex()
                            .gap_2()
                            .child(
                                h_flex()
                                    .gap_2()
                                    .items_center()
                                    .child(icon("list-checks").size(sz(15.)).text_color(theme.primary))
                                    .child(div().text_size(tokens::plain()).font_weight(FontWeight::SEMIBOLD).flex_1().child("Plan"))
                                    .child(div().text_size(tokens::fine()).text_color(theme.muted_foreground).child(format!("{done}/{}", items.len()))),
                            )
                            .child(meter(if items.is_empty() { 0.0 } else { done as f32 / items.len() as f32 }, theme.primary, cx))
                            .children(items.iter().map(|it| {
                                let (ic, color, strike) = match it.status {
                                    PlanStatus::Completed => ("circle-check", theme.success, true),
                                    PlanStatus::InProgress => ("circle-dot", theme.primary, false),
                                    PlanStatus::Pending => ("circle", theme.muted_foreground, false),
                                };
                                h_flex()
                                    .gap_2()
                                    .items_start()
                                    .text_size(tokens::plain())
                                    .child(div().pt(sz(2.)).child(icon(ic).size(sz(14.)).text_color(color)))
                                    .child(
                                        div()
                                            .when(strike, |d| d.line_through().text_color(theme.muted_foreground))
                                            .when(it.status == PlanStatus::InProgress, |d| d.font_weight(FontWeight::MEDIUM))
                                            .child(it.content.clone()),
                                    )
                            })),
                    )
                    .into_any_element()
            }
            Entry::Permission(p) => self.render_permission(p, cx),
            Entry::Question(q) => self.render_question(q, cx),
            Entry::Notice { id, level, text, .. } => {
                let (ic, color) = match level {
                    NoticeLevel::Info => ("info", theme.muted_foreground),
                    NoticeLevel::Warning => ("triangle-alert", hex(0xF59E0B)),
                    NoticeLevel::Error => ("circle-x", theme.danger),
                };
                let copy = text.clone();
                h_flex()
                    .id(ElementId::Name(format!("notice-{id}").into()))
                    .gap_2()
                    .px_3()
                    .py_2()
                    .rounded(sz(8.))
                    .bg(color.opacity(0.08))
                    .text_size(tokens::fine())
                    .text_color(color)
                    .items_start()
                    .child(icon(ic).size(sz(14.)))
                    .child(div().flex_1().child(text.clone()))
                    .context_menu(move |m, _, _| {
                        let copy = copy.clone();
                        m.item(super::menus::item("Copy").icon(icon("copy")).on_click(move |_, window, cx| menus::copy_text(copy.clone(), window, cx)))
                    })
                    .into_any_element()
            }
            Entry::TurnEnd { duration_ms, cost_usd, stop_reason, .. } => {
                let mut parts = vec![];
                parts.extend(mothr_core::session::stop_reason_label(stop_reason));
                if let Some(ms) = duration_ms {
                    parts.push(if *ms > 60_000 { format!("{}m {}s", ms / 60_000, (ms / 1000) % 60) } else { format!("{:.1}s", *ms as f64 / 1000.0) });
                }
                if let Some(c) = cost_usd {
                    parts.push(format!("${c:.3}"));
                }
                h_flex()
                    .gap_2()
                    .items_center()
                    .text_size(tokens::fine())
                    .text_color(theme.muted_foreground.opacity(0.7))
                    .child(div().h(sz(1.)).w(sz(18.)).bg(theme.border))
                    .child(parts.join(" · "))
                    .into_any_element()
            }
        }
    }

    /// The subagent session spawned by this tool call, if any.
    fn subagent_for(&self, tool_id: &str, cx: &App) -> Option<SessionId> {
        self.host
            .children(self.id, cx)
            .into_iter()
            .find(|c| c.meta.subagent.as_ref().is_some_and(|i| i.tool_use_id == tool_id))
            .map(|c| c.meta.id)
    }

    /// A transcript row; a new one rises into place as it fades in. Played by hand rather than
    /// with `with_animation`, so the element tree is the same before, during and after.
    fn arriving(&self, id: &str, el: AnyElement, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let t = self.arrived.get(id).filter(|_| !cx.reduce_motion()).map(|at| {
            window.request_animation_frame();
            ease_out_quint()((at.elapsed().as_secs_f32() / ENTRY_IN.as_secs_f32()).min(1.0))
        });
        div()
            .id(ElementId::Name(format!("e-{id}").into()))
            .when_some(t, |d, t| d.relative().top(sz((1.0 - t) * 8.0)).opacity(t))
            .child(el)
            .into_any_element()
    }

    /// A run of finished tool calls folded into one line (Settings → Chats → Chat detail: Compact).
    fn render_steps(&self, steps: &Steps, stats: DiffStats, open: bool, cx: &mut Context<Self>) -> AnyElement {
        let pal = tokens::p(cx);
        let key = steps.id.clone();
        h_flex()
            .id(ElementId::Name(steps.id.clone().into()))
            .gap(sz(6.))
            .items_center()
            .text_size(tokens::note())
            .text_color(pal.text_muted)
            .cursor_pointer()
            .hover(|d| d.text_color(pal.text))
            .on_click(cx.listener(move |this, _, _, cx| this.toggle(&key, cx)))
            .child(icon("list-collapse").flex_none().size(sz(13.)))
            .child(div().min_w_0().truncate().child(steps.counts.label()))
            .when(stats.added + stats.removed > 0, |d| d.child(stat_label(stats, &pal)))
            .child(icon(if open { "chevron-down" } else { "chevron-right" }).flex_none().size(sz(12.)))
            .into_any_element()
    }

    fn render_tool(&mut self, t: &ToolCall, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let open = self.expanded.contains(&t.id);
        let key = t.id.clone();
        let ic = match t.kind {
            ToolKind::Read => "file-text",
            ToolKind::Edit => "file-pen",
            ToolKind::Delete => "delete",
            ToolKind::Move => "replace",
            ToolKind::Search => "file-search",
            ToolKind::Execute => "terminal",
            ToolKind::Think => "brain",
            ToolKind::Fetch => "globe",
            ToolKind::Task => "users",
            ToolKind::Other => "wrench",
        };
        let status: AnyElement = match t.status {
            ToolStatus::Pending | ToolStatus::Running => Spinner::new().small().into_any_element(),
            ToolStatus::Completed => icon("check").size(sz(14.)).text_color(theme.success).into_any_element(),
            ToolStatus::Failed if t.declined => icon("ban").size(sz(14.)).text_color(tokens::p(cx).text_faint).into_any_element(),
            ToolStatus::Failed => icon("x").size(sz(14.)).text_color(theme.danger).into_any_element(),
        };
        let stats = self.diffs.stats(&t.diffs);
        let inline_diff = (open && !t.diffs.is_empty()).then(|| self.diffs.element(&t.id, &t.diffs, cx));
        let pal = tokens::p(cx);
        let has_body = t.output.as_ref().is_some_and(|o| !o.trim().is_empty()) || !t.diffs.is_empty();
        v_flex()
            .rounded(sz(10.))
            .border_1()
            .border_color(theme.border)
            .overflow_hidden()
            .child(
                h_flex()
                    .id(ElementId::Name(format!("tool-{}", t.id).into()))
                    .px_3()
                    .py(sz(7.))
                    .gap_2()
                    .items_center()
                    .when(has_body, |d| d.cursor_pointer().hover(|d| d.bg(theme.list_hover)))
                    .on_click(cx.listener(move |this, _, _, cx| this.toggle(&key, cx)))
                    .child(icon(ic).size(sz(14.)).text_color(theme.muted_foreground))
                    .child(div().text_size(tokens::plain()).font_weight(FontWeight::MEDIUM).flex_none().max_w(relative(0.7)).truncate().child(t.title.clone()))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(tokens::fine())
                            .font_family(theme.mono_font_family.clone())
                            .text_color(theme.muted_foreground)
                            .child(t.input.clone().unwrap_or_default()),
                    )
                    .when(stats.added + stats.removed > 0, |d| d.child(stat_label(stats, &pal)))
                    .when_some(self.subagent_for(&t.id, cx), |d, child| {
                        d.child(
                            Button::new(ElementId::Name(format!("open-sub-{}", t.id).into()))
                                .small().tappable()
                                .outline()
                                .icon(icon("arrow-up-right"))
                                .label("Open")
                                .on_click(cx.listener(move |_, _, _, cx| {
                                    cx.stop_propagation();
                                    cx.emit(TranscriptEvent::OpenChat(child));
                                })),
                        )
                    })
                    .child(status)
                    .when(has_body, |d| d.child(icon(if open { "chevron-down" } else { "chevron-right" }).size(sz(12.)).text_color(theme.muted_foreground)))
                    .context_menu({
                        let (t, me) = (t.clone(), cx.entity().downgrade());
                        move |m, _, _| tool_menu(m, &t, open, has_body, me.clone())
                    }),
            )
            .when(open, |d| {
                let mut body = v_flex().border_t_1().border_color(theme.border).bg(theme.muted.opacity(0.4));
                let has_diff = inline_diff.is_some();
                if let Some(diff) = inline_diff {
                    body = body.child(diff);
                }
                // An edit's output only restates the diff, unless the edit failed.
                if let Some(out) = t.output.as_ref().filter(|_| !has_diff || t.status == ToolStatus::Failed)
                    && !out.trim().is_empty() {
                        let shown: String = out.lines().take(400).collect::<Vec<_>>().join("\n");
                        let group: SharedString = format!("tool-out-{}", t.id).into();
                        let copy_text = out.clone();
                        body = body.child(
                            div()
                                .group(group.clone())
                                .relative()
                                .child(
                                    div()
                                        .id(ElementId::Name(format!("out-{}", t.id).into()))
                                        .max_h(sz(320.))
                                        .overflow_y_scroll()
                                        .p_3()
                                        .text_size(tokens::fine())
                                        .font_family(theme.mono_font_family.clone())
                                        .text_color(theme.muted_foreground)
                                        .child(shown),
                                )
                                .child(
                                    msg_action(ElementId::Name(format!("copy-out-{}", t.id).into()), "copy", "Copy output", &pal)
                                        .absolute()
                                        .top(sz(6.))
                                        .right(sz(10.))
                                        .size(sz(24.))
                                        .bg(theme.muted)
                                        .when(!tokens::touch(), |d| d.invisible().group_hover(group, |d| d.visible()))
                                        .on_click(move |_, window, cx| menus::copy_text(copy_text.clone(), window, cx)),
                                ),
                        );
                    }
                d.child(body)
            })
            .into_any_element()
    }

    /// A proposed edit: the diff, with the decision right under it.
    fn render_edit_review(&mut self, p: &PermissionRequest, cx: &mut Context<Self>) -> AnyElement {
        let pal = tokens::p(cx);
        let stats = self.diffs.stats(&p.diffs);
        let diff = self.diffs.element(&p.id, &p.diffs, cx);
        let first = &p.diffs[0];
        let name = first.path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let is_new = p.diffs.iter().all(|d| d.old_text.is_none());
        // Design chats sit beside their design, with no room for the panel.
        let has_panel = self.changes_panel && self.host.session(self.id, cx).is_some_and(|s| s.meta.kind == SessionKind::Chat);
        let mut buttons = h_flex().gap_2().flex_wrap().items_center().justify_end();
        // Reject on the left of the group, the affirmative choice last.
        let mut ordered: Vec<&PermissionOption> = p.options.iter().collect();
        ordered.sort_by_key(|o| match o.kind {
            PermissionOptionKind::RejectAlways => 0,
            PermissionOptionKind::RejectOnce => 1,
            PermissionOptionKind::AllowAlways => 2,
            PermissionOptionKind::AllowOnce => 3,
        });
        for o in ordered {
            let (eid, oid) = (p.id.clone(), o.id.clone());
            let b = Button::new(ElementId::Name(format!("perm-{}-{}", p.id, o.id).into())).small().tappable();
            let b = match o.kind {
                PermissionOptionKind::AllowOnce => b.primary().icon(icon("check")).label("Accept"),
                PermissionOptionKind::AllowAlways => b.outline().label(o.label.clone()),
                PermissionOptionKind::RejectOnce => b.ghost().label("Reject"),
                PermissionOptionKind::RejectAlways => b.ghost().label(o.label.clone()),
            };
            buttons = buttons.child(b.on_click(cx.listener(move |this, _, window, cx| {
                this.host.session_command(this.id, SessionCommand::RespondPermission { entry_id: eid.clone(), option_id: oid.clone() }, window, cx);
            })));
        }
        appear(
            ElementId::Name(format!("review-in-{}", p.id).into()),
            v_flex()
                .rounded(sz(tokens::radius::LG))
                .border_1()
                .border_color(pal.warning.opacity(0.45))
                .bg(pal.surface)
                .overflow_hidden()
                .child(
                    h_flex()
                        .px(sz(12.))
                        .h(sz(40.))
                        .gap(sz(8.))
                        .items_center()
                        .rounded_t(sz(tokens::radius::LG - 1.))
                        .bg(pal.warning.opacity(0.07))
                        .border_b_1()
                        .border_color(pal.warning.opacity(0.25))
                        .child(icon("file-pen").flex_none().size(sz(15.)).text_color(pal.warning))
                        .child(div().flex_none().text_size(sz(tokens::text::BASE)).font_weight(FontWeight::MEDIUM).child(if is_new { "Create" } else { "Edit" }))
                        .child(div().flex_none().max_w(relative(0.45)).truncate().font_family(tokens::FONT_MONO).text_size(sz(tokens::text::SM)).child(name))
                        .child(div().flex_1().min_w_0().truncate().text_size(tokens::note()).text_color(pal.text_faint).child(first.path.parent().map(tildify).unwrap_or_default()))
                        .child(stat_label(stats, &pal))
                        .when(has_panel, |d| {
                            d.child(
                                Button::new(ElementId::Name(format!("review-open-{}", p.id).into()))
                                    .ghost()
                                    .xsmall().tappable()
                                    .icon(icon("panel-right"))
                                    .tooltip("Open in Changes")
                                    .on_click(cx.listener(|_, _, _, cx| cx.emit(TranscriptEvent::OpenChanges))),
                            )
                        }),
                )
                .child(diff)
                .child(
                    h_flex()
                        .px(sz(12.))
                        .py(sz(8.))
                        .gap(sz(8.))
                        .items_center()
                        .border_t_1()
                        .border_color(pal.border)
                        .child(div().flex_1().min_w_0().text_size(tokens::note()).text_color(pal.text_faint).child("Nothing is written until you accept."))
                        .child(buttons),
                ),
        )
        .into_any_element()
    }

    fn render_permission(&mut self, p: &PermissionRequest, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let reviewable = p.kind == ToolKind::Edit && !p.diffs.is_empty();
        if p.resolved.is_none() && reviewable {
            return self.render_edit_review(p, cx);
        }
        if let Some(choice) = &p.resolved {
            let opt = p.options.iter().find(|o| &o.id == choice);
            let allowed = opt.is_some_and(|o| matches!(o.kind, PermissionOptionKind::AllowOnce | PermissionOptionKind::AllowAlways));
            let label = match opt {
                Some(o) if reviewable && o.kind == PermissionOptionKind::AllowOnce => "Accepted".to_string(),
                Some(o) if reviewable && o.kind == PermissionOptionKind::RejectOnce => "Rejected".to_string(),
                Some(o) => o.label.clone(),
                None => choice.replace('_', " "),
            };
            return h_flex()
                .gap_2()
                .items_center()
                .text_size(tokens::fine())
                .text_color(theme.muted_foreground)
                .child(icon(if allowed { "shield-check" } else { "shield-alert" }).size(sz(13.)).text_color(if allowed { theme.success } else { theme.danger }))
                .child(format!("{} — {}", p.title, label))
                .into_any_element();
        }
        let amber = hex(0xF59E0B);
        let mut buttons = h_flex().gap_2().flex_wrap();
        for o in &p.options {
            let eid = p.id.clone();
            let oid = o.id.clone();
            let b = Button::new(ElementId::Name(format!("perm-{}-{}", p.id, o.id).into())).small().tappable().label(o.label.clone());
            let b = match o.kind {
                PermissionOptionKind::AllowOnce => b.primary(),
                PermissionOptionKind::AllowAlways => b.outline(),
                PermissionOptionKind::RejectOnce | PermissionOptionKind::RejectAlways => b.ghost(),
            };
            buttons = buttons.child(b.on_click(cx.listener(move |this, _, window, cx| {
                this.host.session_command(this.id, SessionCommand::RespondPermission { entry_id: eid.clone(), option_id: oid.clone() }, window, cx);
            })));
        }
        appear(
            ElementId::Name(format!("perm-in-{}", p.id).into()),
            v_flex()
                .gap_2()
                .p_3()
                .rounded(sz(12.))
                .border_1()
                .border_color(amber.opacity(0.5))
                .bg(amber.opacity(0.06))
                .child(
                    h_flex()
                        .gap_2()
                        .items_center()
                        .child(icon("shield-alert").size(sz(16.)).text_color(amber))
                        .child(div().text_size(tokens::plain()).font_weight(FontWeight::SEMIBOLD).child("Permission needed"))
                        .child(div().text_size(tokens::plain()).text_color(theme.muted_foreground).child(p.title.clone())),
                )
                .when_some(p.detail.clone(), |d, detail| {
                    let long = detail.len() > 300 || detail.lines().count() > 6;
                    d.child(
                        div()
                            .id(ElementId::Name(format!("perm-detail-{}", p.id).into()))
                            .max_h(sz(260.))
                            .overflow_y_scroll()
                            .p_2()
                            .rounded(sz(8.))
                            .bg(theme.background)
                            .border_1()
                            .border_color(theme.border)
                            .text_size(tokens::fine())
                            .when(!long, |d| d.font_family(theme.mono_font_family.clone()))
                            .child(detail),
                    )
                })
                .child(buttons),
        )
        .into_any_element()
    }

    /// A question that has been answered, as a quiet summary in the transcript. A pending one
    /// lives in the composer slot instead (see [`Self::render_question_dock`]).
    fn render_question(&mut self, q: &QuestionRequest, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let Some(ans) = &q.answers else { return div().into_any_element() };
        v_flex()
            .gap_2()
            .w_full()
            .min_w_0()
            .children(q.questions.iter().zip(ans.iter().chain(std::iter::repeat(&vec![]))).map(|(qq, a)| {
                v_flex()
                    .gap(sz(2.))
                    .w_full()
                    .min_w_0()
                    .child(
                        h_flex()
                            .gap_2()
                            .items_start()
                            .text_size(tokens::fine())
                            .text_color(theme.muted_foreground)
                            .child(div().flex_none().pt(sz(1.)).child(icon("circle-question-mark").size(sz(13.))))
                            .child(div().min_w_0().flex_1().child(qq.question.clone())),
                    )
                    .child(
                        div()
                            .pl(sz(21.))
                            .w_full()
                            .min_w_0()
                            .text_size(tokens::plain())
                            .text_color(theme.foreground)
                            .font_weight(FontWeight::MEDIUM)
                            .child(if a.is_empty() { "—".to_string() } else { a.join(", ") }),
                    )
            }))
            .into_any_element()
    }
}


impl Transcript {
    /// The rows of `s` from its entry `start` on.
    fn rows_of(&mut self, s: &SessionState, start: usize, style: ChatStyle, children: &HashSet<String>) -> Vec<Row> {
        let entries = &s.entries;
        // An edit under review is shown by its review card alone.
        let under_review: HashSet<&str> = entries[start..]
            .iter()
            .filter_map(|e| match e {
                Entry::Permission(p) if p.resolved.is_none() && p.kind == ToolKind::Edit && !p.diffs.is_empty() => p.tool_call_id.as_deref(),
                _ => None,
            })
            .collect();
        let shown = |e: &Entry| match e {
            Entry::Tool(t) => !under_review.contains(t.id.as_str()),
            Entry::Thinking { .. } => style.thinking,
            // Asked where the composer is; here it is only the answer.
            Entry::Question(q) => q.answers.is_some(),
            _ => true,
        };
        let live = s.meta.status.is_live();
        let entry = |i: usize, nested: bool, expanded: &HashSet<EntryId>| {
            let e = &entries[i];
            let closing = matches!(e, Entry::Assistant { streaming: false, .. })
                && match entries[i + 1..].iter().find(|e| !matches!(e, Entry::TurnEnd { .. } | Entry::Notice { .. })) {
                    Some(next) => matches!(next, Entry::User { .. }),
                    None => !s.meta.status.is_busy(),
                };
            Row {
                key: e.id().to_string(),
                last: e.id().to_string(),
                print: print_of(e, live, closing, expanded.contains(e.id()), children.contains(e.id())),
                what: What::Entry(i),
                nested,
                closing,
            }
        };
        let folds = match style.detail {
            ChatDetail::Compact => fold_steps(&entries[start..]),
            ChatDetail::Full => (0..entries.len() - start).map(Fold::Entry).collect(),
        };
        let mut rows = Vec::with_capacity(folds.len() + 1);
        for f in folds {
            match f {
                Fold::Entry(i) => {
                    if shown(&entries[start + i]) {
                        rows.push(entry(start + i, false, &self.expanded));
                    }
                }
                Fold::Steps(mut steps) => {
                    steps.entries = steps.entries.start + start..steps.entries.end + start;
                    let members = &entries[steps.entries.clone()];
                    let mut stats = DiffStats::default();
                    for e in members {
                        if let Entry::Tool(t) = e
                            && !t.diffs.is_empty()
                        {
                            stats.add(self.diffs.stats(&t.diffs));
                        }
                    }
                    let (open, range) = (self.expanded.contains(&steps.id), steps.entries.clone());
                    rows.push(Row {
                        key: steps.id.clone(),
                        last: members.last().map(|e| e.id().to_string()).unwrap_or_default(),
                        print: 0, // Always one line.
                        what: What::Steps(steps, stats),
                        nested: false,
                        closing: false,
                    });
                    if open {
                        rows.extend(range.filter(|i| shown(&entries[*i])).map(|i| entry(i, true, &self.expanded)));
                    }
                }
            }
        }
        if s.meta.status == SessionStatus::Working && !matches!(entries.last(), Some(Entry::Assistant { streaming: true, .. })) {
            rows.push(Row { key: WORKING.into(), last: WORKING.into(), what: What::Working, nested: false, closing: false, print: 0 });
        }
        rows
    }

    /// Bring the list to `rows`: the heights of the rows that stayed the same are kept, and so is
    /// what is on screen when a page arrives above it.
    fn set_rows(&mut self, rows: Vec<Row>) {
        let old = &self.rows;
        let head = old.iter().zip(&rows).take_while(|(a, b)| a.key == b.key).count();
        let tail = old[head..].iter().rev().zip(rows[head..].iter().rev()).take_while(|(a, b)| a.key == b.key).count();
        let (was, is) = (head..old.len() - tail, head..rows.len() - tail);
        // The run of steps on top goes on in the page above it, under another key.
        let top = self.list.logical_scroll_top();
        let kept = (was.contains(&top.item_ix) && !self.list.is_following_tail())
            .then(|| rows[is.clone()].iter().position(|r| r.last == old[top.item_ix].last))
            .flatten();
        let changed: Vec<usize> = (0..head)
            .map(|i| (i, i))
            .chain((0..tail).map(|i| (old.len() - tail + i, rows.len() - tail + i)))
            .filter(|(a, b)| old[*a].print != rows[*b].print)
            .map(|(_, b)| b)
            .collect();
        if !was.is_empty() || !is.is_empty() {
            self.list.splice(was, is.len());
        }
        if let Some(i) = kept {
            self.list.scroll_to(ListOffset { item_ix: is.start + i, offset_in_item: top.offset_in_item });
        }
        for i in changed {
            self.list.remeasure_items(i..i + 1);
        }
        self.rows = rows;
    }

    /// The space above a row.
    fn gap(&self, ix: usize) -> AbsoluteLength {
        let (Some(row), Some(before)) = (self.rows.get(ix), ix.checked_sub(1).and_then(|i| self.rows.get(i))) else { return px(0.).into() };
        if row.nested {
            rems(0.5).into()
        } else if tokens::touch() && (row.key.as_str() == WORKING || before.closing) {
            // A turn is set apart from the next.
            sz(20.).into()
        } else {
            rems(1.).into()
        }
    }

    fn render_row(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let Some(row) = self.rows.get(ix) else { return div().into_any_element() };
        let (key, nested, closing) = (row.key.clone(), row.nested, row.closing);
        let body = match &row.what {
            What::Working => h_flex()
                .gap_2()
                .items_center()
                .child(working_dots("working", tokens::p(cx).brand))
                .child(shimmer_text("Working…", "working-shimmer", cx))
                .into_any_element(),
            What::Steps(steps, stats) => self.render_steps(steps, *stats, self.expanded.contains(&key), cx),
            What::Entry(i) => {
                let found = self.host.session(self.id, cx).and_then(|s| Some((s.entries.get(*i).filter(|e| e.id() == key)?.clone(), s.meta.status.is_live())));
                let Some((entry, live)) = found else { return div().into_any_element() };
                self.render_entry(&entry, live, closing, cx)
            }
        };
        let gap = self.gap(ix);
        let el = if nested {
            div().ml(sz(6.)).pl(sz(12.)).pt(gap).border_l_1().border_color(tokens::p(cx).border).child(body).into_any_element()
        } else {
            div().pt(gap).child(body).into_any_element()
        };
        div()
            .w_full()
            .max_w(sz(860.))
            .mx_auto()
            .px(sz(if tokens::touch() { 16. } else { 24. }))
            .child(self.arriving(&key, el, window, cx))
            .into_any_element()
    }

    /// What stands in for a transcript with nothing in it.
    fn render_empty(&self, m: &SessionMeta, loading: bool, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let waiting = |text: String| {
            v_flex().items_center().gap_3().child(Spinner::new()).child(div().text_size(tokens::plain()).text_color(theme.muted_foreground).child(text)).into_any_element()
        };
        // Another computer's chats come a page at a time.
        let what = match &m.status {
            _ if loading => waiting("Loading the chat…".into()),
            SessionStatus::Starting if m.worktree.as_ref().is_some_and(|w| w.creating) => waiting("Creating worktree…".into()),
            SessionStatus::Starting => waiting(format!("Starting {}…", m.agent.display_name())),
            SessionStatus::Error(e) => empty_state("circle-x", "The agent couldn't start", e.clone(), cx).into_any_element(),
            _ if m.is_subagent() => empty_state("network", "Subagent starting", "Its steps will appear here as it works.", cx).into_any_element(),
            _ => empty_state(
                if m.kind == SessionKind::Design { "palette" } else { "message-square" },
                "Say hello",
                format!("{} is ready in {}", m.agent.display_name(), m.project_name()),
                cx,
            )
            .into_any_element(),
        };
        v_flex().w_full().items_center().pt(sz(104.)).child(what).into_any_element()
    }

    /// All the newest rows in a column that scrolls, and buttons for the ones before.
    fn render_column(&mut self, hidden: usize, paging: Paging, empty: Option<AnyElement>, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let earlier = |id: &'static str| Button::new(id).small().tappable().ghost().icon(icon("chevrons-up"));
        let more = if hidden > 0 {
            let step = hidden.min(EARLIER_STEP);
            Some(earlier("show-earlier").label(format!("Show {step} earlier of {hidden} hidden steps")))
        } else {
            paging.has_earlier.then(|| {
                earlier("load-earlier").label(if paging.loading_earlier { "Loading earlier steps…" } else { "Load earlier steps" }).disabled(paging.loading_earlier)
            })
        };
        let rows: Vec<AnyElement> = (0..self.rows.len()).map(|i| self.render_row(i, window, cx)).collect();
        div()
            .id("transcript")
            .size_full()
            .overflow_y_scroll()
            .track_scroll(&self.scroll)
            .on_scroll(cx.listener(|this, ev: &ScrollEvent, window, _| {
                let dy = ev.delta.pixel_delta(window.line_height()).y;
                if dy > sz(0.) {
                    this.follow = false;
                } else {
                    let max = this.scroll.max_offset().y;
                    if -this.scroll.offset().y >= max - sz(40.) {
                        this.follow = true;
                    }
                }
            }))
            .child(
                v_flex()
                    .w_full()
                    .py(sz(24.))
                    .children(empty)
                    .when_some(more, |d, b| d.child(h_flex().w_full().justify_center().pb(rems(1.)).child(b.on_click(cx.listener(|this, _, _, cx| this.show_earlier(cx))))))
                    .children(rows),
            )
            .into_any_element()
    }

    /// The rows on screen, under a finger.
    fn render_list(&mut self, paging: Paging, cx: &mut Context<Self>) -> AnyElement {
        let pal = tokens::p(cx);
        let rows = list(self.list.clone(), cx.processor(|this, ix, window, cx| this.render_row(ix, window, cx))).size_full().pt(sz(18.)).pb(sz(20.));
        let near_top = self.list.logical_scroll_top().item_ix < 3;
        let me = cx.weak_entity();
        // Outside the drawing of this view, which has it borrowed.
        let watch = canvas(
            move |bounds, window, cx| {
                let me = me.clone();
                window.defer(cx, move |_, cx| drop(me.update(cx, |this, cx| this.resized(bounds.size.height, cx))));
            },
            |_, _, _, _| (),
        );
        div()
            .size_full()
            .relative()
            .child(watch.absolute().size_full())
            // The transcript scrolls itself, so what scrolls inside it (long output) still can.
            .child(gpui_kit::base::ScrollBounce::new("transcript-bounce", &self.list, rows).scroll_wheel(false))
            .when(paging.loading_earlier && near_top, |d| {
                // Over the rows rather than among them: nothing moves when the page is there.
                d.child(
                    div().absolute().top(sz(10.)).left_0().right_0().flex().justify_center().child(
                        div().p(sz(8.)).rounded_full().bg(pal.raised).border_1().border_color(pal.border).shadow(tokens::shadow_sm(&pal)).child(Spinner::new().small()),
                    ),
                )
            })
            .into_any_element()
    }

    /// The keyboard came or went, or the message being written grew: what stood above it still does.
    fn resized(&mut self, high: Pixels, cx: &mut Context<Self>) {
        let before = std::mem::replace(&mut self.high, high);
        if before > px(0.) && before != high && !self.list.is_following_tail() {
            self.list.scroll_by(before - high);
            cx.notify();
        }
    }

    /// The way back to the newest entry.
    fn render_jump(&self, cx: &mut Context<Self>) -> AnyElement {
        let pal = tokens::p(cx);
        let button = if tokens::touch() {
            let round = div()
                .id("jump-bottom")
                .size(sz(40.))
                .flex()
                .items_center()
                .justify_center()
                .rounded_full()
                .bg(pal.raised)
                .border_1()
                .border_color(pal.border_strong)
                .shadow(tokens::shadow_md(&pal))
                .text_color(pal.text_muted)
                .active(|d| d.opacity(0.7))
                .child(icon("arrow-down").size(sz(18.)))
                .on_click(cx.listener(|this, _, window, cx| this.glide_to_end(window, cx)));
            appear("jump-in", round).into_any_element()
        } else {
            Button::new("jump-bottom")
                .small()
                .outline()
                .bg(pal.raised)
                .icon(icon("arrow-down"))
                .label("Latest")
                .on_click(cx.listener(|this, _, _, cx| this.scroll_to_end(cx)))
                .into_any_element()
        };
        div()
            .relative()
            .child(
                div()
                    .absolute()
                    .bottom(sz(8.))
                    .left_0()
                    .right_0()
                    .flex()
                    .map(|d| if tokens::touch() { d.justify_end().pr(sz(14.)) } else { d.justify_center() })
                    .child(button),
            )
            .into_any_element()
    }
}

/// The key of the line that says the agent is working.
const WORKING: &str = "working-row";

/// What decides how high an entry's row is, so that one off screen is measured again only when
/// it has to be.
fn print_of(e: &Entry, live: bool, closing: bool, open: bool, child: bool) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    (closing, open, child).hash(&mut h);
    match e {
        Entry::User { text, attachments, .. } => (text.len(), attachments.len()).hash(&mut h),
        Entry::Assistant { text, streaming, .. } => (text.len(), streaming).hash(&mut h),
        Entry::Thinking { text, streaming, .. } => (open.then_some(text.len()), *streaming && live).hash(&mut h),
        Entry::Tool(t) => {
            (t.status as u8, t.title.len(), t.input.as_ref().map(String::len), t.output.as_ref().map(|o| if open { o.len() } else { 0 })).hash(&mut h);
            t.diffs.iter().map(|d| d.new_text.len() + d.old_text.as_ref().map_or(0, String::len)).collect::<Vec<_>>().hash(&mut h);
        }
        Entry::Plan { items, .. } => items.iter().for_each(|i| (i.content.len(), i.status as u8).hash(&mut h)),
        Entry::Permission(p) => (&p.resolved, p.diffs.len()).hash(&mut h),
        Entry::Question(q) => q.answers.hash(&mut h),
        Entry::Artifact { versions, title, .. } => (versions.len(), title.len()).hash(&mut h),
        Entry::Notice { text, .. } => text.len().hash(&mut h),
        Entry::Image { .. } | Entry::TurnEnd { .. } => {}
    }
    h.finish()
}

impl Render for Transcript {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let touch = tokens::touch();
        let host = self.host.clone();
        let Some(s) = host.session(self.id, cx) else {
            return div().size_full().child(empty_state("message-square", "Chat not found", "It may have been deleted.", cx)).into_any_element();
        };
        // New entries land at the end; stop at the first one already seen. A batch larger
        // than a turn produces at once is a transcript loading, and shows as it is.
        let now = Instant::now();
        let fresh: Vec<EntryId> = s.entries.iter().rev().take_while(|e| !self.known.contains(e.id())).map(|e| e.id().to_string()).collect();
        let animate = fresh.len() <= 8;
        for id in fresh {
            if animate {
                self.arrived.insert(id.clone(), now);
            }
            self.known.insert(id);
        }
        self.arrived.retain(|_, at| now.duration_since(*at) < ENTRY_IN);

        // With a mouse only the recent tail is built: a long agent run has thousands of entries.
        let start = if touch {
            0
        } else {
            let start = s.entries.len().saturating_sub(self.shown);
            // A question or permission waiting on you is never tucked away.
            s.entries.iter().position(Entry::is_pending_input).map_or(start, |p| start.min(p))
        };
        let status = {
            let mut h = std::collections::hash_map::DefaultHasher::new();
            std::mem::discriminant(&s.meta.status).hash(&mut h);
            h.finish()
        };
        let basis = Basis { style: host.chat_style(cx), entries: s.entries.len(), status, scale: tokens::scale() };
        if !touch || self.stale || self.basis != Some(basis) {
            let children = host.children(self.id, cx).iter().filter_map(|c| c.meta.subagent.as_ref().map(|i| i.tool_use_id.clone())).collect();
            let rows = self.rows_of(s, start, basis.style, &children);
            if touch {
                let resized = self.basis.is_some_and(|b| b.scale != basis.scale);
                self.set_rows(rows);
                if resized {
                    self.list.remeasure();
                }
                // Once these are laid out: they may not even fill the screen.
                cx.on_next_frame(window, |this, _, cx| this.load_ahead(cx));
            } else {
                self.rows = rows;
            }
            self.basis = Some(basis);
            self.stale = false;
        }
        let paging = host.paging(self.id, cx);
        let bare = s.entries.is_empty().then(|| s.meta.clone());
        let empty = bare.map(|m| self.render_empty(&m, paging.loading, cx));
        let away = if touch { !self.list.is_following_tail() && empty.is_none() } else { !self.follow };
        let body = match empty {
            Some(empty) if touch => empty,
            empty if !touch => self.render_column(start, paging, empty, window, cx),
            _ => self.render_list(paging, cx),
        };
        v_flex()
            .size_full()
            .min_h_0()
            .child(div().flex_1().min_h_0().w_full().child(body))
            .when(away, |d| d.child(self.render_jump(cx)))
            .children(self.menu.element(window))
            .into_any_element()
    }
}

/// A tool call's right-click menu: what it ran on, what it printed, and opening it.
fn tool_menu(menu: gpui_kit::component::menu::PopupMenu, t: &ToolCall, open: bool, has_body: bool, me: WeakEntity<Transcript>) -> gpui_kit::component::menu::PopupMenu {
    let mut menu = menu;
    if has_body {
        let key = t.id.clone();
        menu = menu.item(super::menus::item(if open { "Collapse" } else { "Expand" }).icon(icon(if open { "chevrons-down-up" } else { "chevrons-up-down" })).on_click(move |_, _, cx| {
            me.update(cx, |this, cx| this.toggle(&key, cx)).ok();
        }));
    }
    if let Some(input) = t.input.clone().filter(|i| !i.trim().is_empty()) {
        let what = match t.kind {
            ToolKind::Execute => "Copy command",
            ToolKind::Read | ToolKind::Edit | ToolKind::Delete | ToolKind::Move => "Copy path",
            ToolKind::Search => "Copy query",
            ToolKind::Fetch => "Copy address",
            _ => "Copy input",
        };
        if t.kind == ToolKind::Fetch && (input.starts_with("https://") || input.starts_with("http://")) {
            let url = input.clone();
            menu = menu.item(super::menus::item("Open address").icon(icon("external-link")).on_click(move |_, _, cx| cx.open_url(&url)));
        }
        menu = menu.item(super::menus::item(what).icon(icon("copy")).on_click(move |_, window, cx| menus::copy_text(input.clone(), window, cx)));
    }
    if let Some(out) = t.output.clone().filter(|o| !o.trim().is_empty()) {
        menu = menu.item(super::menus::item("Copy output").icon(icon("clipboard-copy")).on_click(move |_, window, cx| menus::copy_text(out.clone(), window, cx)));
    }
    let diff = tool_diff(t);
    if !diff.trim().is_empty() {
        menu = menu.item(super::menus::item("Copy diff").icon(icon("file-diff")).on_click(move |_, window, cx| menus::copy_text(diff.clone(), window, cx)));
    }
    menu
}

/// What a step changed, as a patch.
pub fn tool_diff(t: &ToolCall) -> String {
    let mut paths: Vec<&std::path::Path> = vec![];
    for d in &t.diffs {
        if !paths.contains(&d.path.as_path()) {
            paths.push(&d.path);
        }
    }
    paths.iter().map(|p| unified_patch(&p.display().to_string(), &t.diffs.iter().filter(|d| d.path == *p).collect::<Vec<_>>())).collect()
}
