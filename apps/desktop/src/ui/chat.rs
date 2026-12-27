//! A single agent conversation: header, transcript, composer and the Changes panel.

use super::agent_map::{AgentMap, AgentMapEvent};
use super::artifact::{self, ArtifactEvent, ArtifactPanel};
use super::changes::{ChangesEvent, ChangesPanel};
use super::commit_ref::{self, CommitRef};
use super::git_graph::{GitGraph, GitGraphEvent};
use super::terminal::{TerminalEvent, TerminalView, docked};
use super::diff::{InlineDiffs, stat_label};
use super::home::{EDITOR_KEYS, mode_menu, mode_tip};
use super::kit::*;
use super::menus::{self, MenuHost};
use super::options::{Pick, RunSettings, run_settings, settings_for};
use super::prompt_editor::{EditorInfo, PromptEditor, PromptEditorEvent};
use super::tokens;
use super::{clip, theme::card};
use crate::store::{Store, StoreEvent};
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Selectable as _, Sizable as _, WindowExt as _,
    button::{Button, ButtonVariants as _},
    h_flex,
    input::{Input, InputEvent, InputState, Textarea, TextareaState},
    menu::{ContextMenuExt as _, DropdownMenu as _, PopupMenuItem},
    notification::Notification,
    progress::ProgressCircle,
    spinner::Spinner,
    text::{TextView, TextViewState},
    tooltip::Tooltip,
    v_flex,
};
use gpui_kit::*;
use super::tokens::sz;
use gpui_kit::prelude::FluentBuilder as _;
use mothr_core::*;
use std::cell::Cell;
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::rc::Rc;
use std::time::{Duration, Instant};

/// Newest entries a chat builds at first, and how many more "Show earlier" adds.
const INITIAL_SHOWN: usize = 120;
const EARLIER_STEP: usize = 200;

pub enum ChatEvent {
    Open(SessionId),
    /// Pick another project for this chat to work across.
    AddProject(SessionId),
    /// Close this chat's side pane.
    ClosePane(SessionId),
    /// Move this chat to a window of its own.
    Detach(SessionId),
    /// The full-screen prompt editor opened or closed.
    Editor,
}

impl EventEmitter<ChatEvent> for ChatView {}

/// Placeholder of the free-text answer under every question.
const OTHER_HINT: &str = "None of these? Type your own answer";

/// How long an entry that arrives while the chat is open takes to rise and fade into place.
const ENTRY_IN: Duration = Duration::from_millis(260);

/// How streamed agent text comes in: each chunk's words light up a few milliseconds apart and
/// reach full color over 320 ms (DESIGN.md's slowest step), so a reply flows in instead of
/// popping onto the screen a chunk at a time.
fn stream_motion() -> gpui_kit::component::text::TextViewMotion {
    gpui_kit::component::text::TextViewMotion::default()
        .with_stream_fade(Duration::from_millis(320))
        .with_stream_fade_stagger(Duration::from_millis(12))
        .with_stream_fade_easing(gpui_kit::base::Easing::EaseOut)
}

/// Design units the chat header's fixed parts take (padding, avatar, gaps), the width its title
/// keeps beside the full toolbar, the narrowest it gets on a row of its own, and the state pill.
const HEADER_FIXED: f32 = 32. + 34. + 12.;
const HEADER_TITLE: f32 = 130.;
const HEADER_TITLE_MIN: f32 = 100.;
const HEADER_STATUS: f32 = 96.;
/// A toolbar button, and the changes button's extra room for its "+12 -3" count.
const HEADER_TOOL: f32 = 30.;
const HEADER_CHANGES: f32 = 52.;

/// How much of the chat header's toolbar fits beside the title.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum HeaderFit {
    /// Title, state and every tool on one row.
    Wide,
    /// The tools wait on a second row; the title keeps its row with the state and the menu.
    Narrow,
    /// Not even that fits: the state shrinks to its dot.
    Tight,
}

/// `room` is the header's width in design units; `buttons` counts the tools besides the pane's
/// close button and the chat's "…" menu, which always stay on the title's row.
fn header_fit(room: f32, timer: bool, buttons: usize, changes: bool, close: bool) -> HeaderFit {
    if room <= 0. {
        return HeaderFit::Wide;
    }
    let island = |n: usize| 4. + n as f32 * HEADER_TOOL;
    let status = if timer { HEADER_STATUS + 24. } else { HEADER_STATUS };
    let all = island(buttons + close as usize + 1) + if changes { HEADER_CHANGES } else { 0. };
    if room >= HEADER_FIXED + HEADER_TITLE + status + 12. + all {
        HeaderFit::Wide
    } else if room >= HEADER_FIXED + HEADER_TITLE_MIN + HEADER_STATUS + 12. + island(close as usize + 1) {
        HeaderFit::Narrow
    } else {
        HeaderFit::Tight
    }
}

pub struct ChatView {
    id: SessionId,
    store: Entity<Store>,
    input: Entity<TextareaState>,
    attachments: Vec<PathBuf>,
    /// Commits dragged in from the git graph, sent with the next message.
    commit_refs: Vec<CommitRef>,
    markdown: HashMap<EntryId, (Entity<TextViewState>, usize)>,
    /// Every entry this view has seen; the ones it has not seen yet arrived since the last frame.
    known: HashSet<EntryId>,
    /// Entries that arrived while the chat was open, and when: they ease in ([`ENTRY_IN`]).
    arrived: HashMap<EntryId, Instant>,
    expanded: HashSet<EntryId>,
    /// Selected answers per question entry: one list per question.
    answers: HashMap<EntryId, Vec<Vec<String>>>,
    other_inputs: HashMap<(EntryId, usize), Entity<InputState>>,
    /// Which question of a multi-question card is showing.
    question_step: HashMap<EntryId, usize>,
    scroll: ScrollHandle,
    follow: bool,
    /// How many of the newest entries are built; "Show earlier" raises it.
    shown: usize,
    /// When the running turn began; it keeps counting while the agent waits on the user.
    working_since: Option<Instant>,
    /// The user message being edited (edit & resend).
    editing: Option<EntryId>,
    /// Highlighted row in the slash-command menu.
    slash_sel: usize,
    /// Diffs shown inside tool and review cards.
    diffs: InlineDiffs,
    /// Created the first time the Changes panel opens.
    changes: Option<Entity<ChangesPanel>>,
    changes_open: bool,
    /// What the agent made, beside the chat: created when the first artifact shows.
    artifact: Option<Entity<ArtifactPanel>>,
    artifact_open: bool,
    /// Artifacts that have already had their turn to open the panel by themselves.
    artifacts_seen: HashSet<EntryId>,
    /// The git graph of the chat's repo, created the first time it opens; `graph_full` takes the
    /// whole area instead of the side.
    graph: Option<Entity<GitGraph>>,
    graph_open: bool,
    graph_full: bool,
    /// Shown beside another chat, in a side pane.
    pane: bool,
    /// The header's width in pixels as last painted (0 before the first frame): it decides how
    /// much of the toolbar fits beside the title.
    header_width: Rc<Cell<f32>>,
    /// The subagent map, created the first time it opens; it takes the transcript's place.
    agent_map: Option<Entity<AgentMap>>,
    agents_open: bool,
    /// A terminal in the chat's primary repo, created the first time it opens.
    terminal: Option<Entity<TerminalView>>,
    terminal_open: bool,
    /// The full-screen Markdown editor, while the message is written there. It takes this view's
    /// whole area; the composer's text and attachments stay the source, so closing loses nothing.
    editor: Option<(Entity<PromptEditor>, Subscription)>,
    /// Hosts that can't give the editor the window turn it off.
    editor_allowed: bool,
    /// The composer placeholder currently set (it explains Enter, which depends on the state),
    /// as (a turn is running, the chat has ended).
    placeholder_state: Option<(bool, bool)>,
    /// Totals for the header button, recomputed when the session's edits change.
    change_summary: (u64, ChangeSummary),
    /// A message's right-click menu, while it is open.
    menu: MenuHost,
    _subs: Vec<Subscription>,
}

/// The chat header's tools, before the header decides which row they go on.
struct ChatTools {
    /// Closes this pane, when the chat is one.
    close: Option<AnyElement>,
    /// Changes, git graph, pull request, Actions, terminal, Remote Control.
    buttons: Vec<AnyElement>,
    /// The chat's "…" menu: always last, always reachable.
    more: AnyElement,
    /// The changes button shows a count, so it is wider than the rest.
    changes: bool,
}

impl ChatTools {
    fn count(&self) -> usize {
        self.buttons.len()
    }
}

/// The hairline island the tools sit in.
fn tool_island(pal: &tokens::Palette) -> Div {
    h_flex().flex_none().p(sz(2.)).gap(sz(2.)).items_center().rounded(sz(tokens::radius::MD + 2.)).border_1().border_color(pal.border).bg(pal.surface_hover.opacity(0.35))
}

impl ChatView {
    pub fn new(id: SessionId, store: Entity<Store>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let input = cx.new(|cx| {
            TextareaState::new(window, cx)
                .auto_grow(1, 10)
                .submit_on_enter(true)
                .placeholder("Reply… (↵ to send, ⇧↵ for a newline)")
        });
        let weak = cx.entity().downgrade();
        let subs = vec![
            cx.subscribe_in(&input, window, |this, _, ev: &InputEvent, window, cx| match ev {
                // Enter steers a running turn (or sends when idle); Shift+Enter inserts a newline and
                // Alt+Enter / Ctrl+Shift+Enter are handled in `on_keystroke`.
                InputEvent::PressEnter { shift: false, .. } => {
                    let delivery = this.enter_delivery(cx);
                    this.send(delivery, window, cx)
                }
                InputEvent::Change => {
                    this.slash_sel = 0;
                    cx.notify();
                }
                _ => {}
            }),
            cx.intercept_keystrokes(move |ev, window, cx| {
                if let Some(this) = weak.upgrade() {
                    this.update(cx, |this, cx| this.on_keystroke(ev, window, cx));
                }
            }),
            cx.subscribe_in(&store, window, move |this, _, ev: &StoreEvent, window, cx| {
                if let StoreEvent::Session(sid, e) = ev {
                    if *sid != this.id {
                        return;
                    }
                    if let SessionEvent::Upsert { entry: Entry::Question(q) } = e {
                        for (i, _) in q.questions.iter().enumerate() {
                            let key = (q.id.clone(), i);
                            this.other_inputs
                                .entry(key)
                                .or_insert_with(|| cx.new(|cx| InputState::new(window, cx).placeholder(OTHER_HINT)));
                        }
                    }
                    if let SessionEvent::Upsert { entry: Entry::Artifact { id, .. } } = e
                        && this.artifacts_seen.insert(id.clone())
                    {
                        // A new artifact opens the panel once; closing it keeps it closed. In a
                        // design chat the design's own pane shows the pages it links.
                        if this.store.read(cx).session(this.id).is_some_and(|s| s.meta.kind != SessionKind::Design) {
                            this.open_artifact(id.clone(), window, cx);
                        }
                    }
                    if let SessionEvent::Status { status } = e {
                        match status {
                            SessionStatus::Working => {
                                this.working_since.get_or_insert_with(Instant::now);
                            }
                            SessionStatus::NeedsInput => {}
                            _ => this.working_since = None,
                        }
                    }
                    if this.follow {
                        this.scroll.scroll_to_bottom();
                    }
                    this.push_info(cx);
                    cx.notify();
                }
            }),
        ];
        let mut this = Self {
            id,
            store,
            input,
            attachments: vec![],
            commit_refs: vec![],
            markdown: HashMap::new(),
            known: HashSet::new(),
            arrived: HashMap::new(),
            expanded: HashSet::new(),
            answers: HashMap::new(),
            other_inputs: HashMap::new(),
            question_step: HashMap::new(),
            scroll: ScrollHandle::new(),
            follow: true,
            shown: INITIAL_SHOWN,
            working_since: None,
            editing: None,
            slash_sel: 0,
            diffs: InlineDiffs::default(),
            changes: None,
            changes_open: false,
            artifact: None,
            artifact_open: false,
            artifacts_seen: HashSet::new(),
            graph: None,
            graph_open: false,
            graph_full: false,
            pane: false,
            header_width: Rc::new(Cell::new(0.)),
            menu: MenuHost::default(),
            agent_map: None,
            agents_open: false,
            terminal: None,
            terminal_open: false,
            editor: None,
            editor_allowed: true,
            placeholder_state: None,
            change_summary: (0, ChangeSummary::default()),
            _subs: subs,
        };
        // A chat opened mid-turn counts from the message that started it.
        this.working_since = this.store.read(cx).session(id).and_then(turn_started);
        // What is already in the transcript shows as it is; only what arrives later eases in.
        if let Some(s) = this.store.read(cx).session(id) {
            this.known = s.entries.iter().map(|e| e.id().to_string()).collect();
            this.artifacts_seen = s.entries.iter().filter(|e| matches!(e, Entry::Artifact { .. })).map(|e| e.id().to_string()).collect();
        }
        // Inputs for questions that already exist (e.g. after a restart).
        let pending: Vec<(EntryId, usize)> = this
            .store
            .read(cx)
            .session(id)
            .map(|s| {
                s.entries
                    .iter()
                    .filter_map(|e| match e {
                        Entry::Question(q) => Some((q.id.clone(), q.questions.len())),
                        _ => None,
                    })
                    .collect()
            })
            .unwrap_or_default();
        for (qid, n) in pending {
            for i in 0..n {
                this.other_inputs.insert((qid.clone(), i), cx.new(|cx| InputState::new(window, cx).placeholder(OTHER_HINT)));
            }
        }
        this.scroll.scroll_to_bottom();
        this
    }

    pub fn focus(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.input.update(cx, |i, cx| i.focus(window, cx));
    }

    /// Whether the composer (or anything in the chat's input) has the keyboard.
    pub fn has_focus(&self, window: &Window, cx: &App) -> bool {
        self.input.read(cx).focus_handle(cx).is_focused(window)
    }

    /// The full-screen editor, while it's open.
    pub fn editor(&self) -> Option<Entity<PromptEditor>> {
        self.editor.as_ref().map(|(e, _)| e.clone())
    }

    /// Turn the full-screen editor off (a host with no room for it).
    pub fn disallow_editor(&mut self) {
        self.editor_allowed = false;
    }

    /// Whether this chat's composer takes a message: not a subagent, which runs on its own.
    fn can_write(&self, cx: &App) -> bool {
        self.editor_allowed && self.store.read(cx).session(self.id).is_some_and(|s| !s.meta.is_subagent())
    }

    fn editor_info(&self, cx: &App) -> EditorInfo {
        let Some(s) = self.store.read(cx).session(self.id) else { return EditorInfo::default() };
        let m = &s.meta;
        let running = self.is_busy(cx) && self.editing.is_none();
        let place = if m.general { "General".to_string() } else { m.project.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default() };
        let title = if self.editing.is_some() { "Editing a message".to_string() } else { m.title.clone() };
        EditorInfo {
            agent: Some(m.agent),
            title,
            place,
            attachments: self.attachments.len() + self.commit_refs.len(),
            running,
            steer: m.agent.supports_steering(),
            ..Default::default()
        }
    }

    fn push_info(&self, cx: &mut Context<Self>) {
        if let Some((e, _)) = &self.editor {
            let info = self.editor_info(cx);
            e.update(cx, |e, cx| e.set_info(info, cx));
        }
    }

    /// Write the message in the full-screen Markdown editor. Sending from there goes the way
    /// Enter, Queue and Send now do in the composer.
    pub fn open_editor(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.editor.is_none() {
            if !self.can_write(cx) {
                return;
            }
            let text = self.input.read(cx).value().to_string();
            let info = self.editor_info(cx);
            let editor = cx.new(|cx| PromptEditor::new(&text, info, window, cx));
            let sub = cx.subscribe_in(&editor, window, |this, editor, ev: &PromptEditorEvent, window, cx| match ev {
                PromptEditorEvent::Changed => {
                    // The composer holds the same text, so nothing is lost wherever the editor ends.
                    let text = editor.read(cx).text(cx);
                    this.input.update(cx, |i, cx| i.set_value(text, window, cx));
                }
                PromptEditorEvent::Close => this.close_editor(window, cx),
                PromptEditorEvent::Send => {
                    let delivery = this.enter_delivery(cx);
                    this.send_from_editor(delivery, window, cx)
                }
                PromptEditorEvent::Queue => this.send_from_editor(Delivery::Normal, window, cx),
                PromptEditorEvent::SendNow => this.send_from_editor(Delivery::Interrupt, window, cx),
                // Only a new chat's draft is deleted.
                PromptEditorEvent::Delete => {}
            });
            self.editor = Some((editor, sub));
            cx.emit(ChatEvent::Editor);
        }
        if let Some((e, _)) = &self.editor {
            let e = e.clone();
            window.defer(cx, move |window, cx| e.update(cx, |e, cx| e.focus(window, cx)));
        }
        cx.notify();
    }

    pub fn close_editor(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((e, _)) = self.editor.take() else { return };
        let text = e.read(cx).text(cx);
        self.input.update(cx, |i, cx| {
            i.set_value(text, window, cx);
            i.focus(window, cx);
        });
        cx.emit(ChatEvent::Editor);
        cx.notify();
    }

    /// Send what the editor holds (with the composer's attachments) and go back to the chat.
    fn send_from_editor(&mut self, delivery: Delivery, window: &mut Window, cx: &mut Context<Self>) {
        let empty = self.editor.as_ref().is_none_or(|(e, _)| e.read(cx).text(cx).trim().is_empty()) && self.attachments.is_empty() && self.commit_refs.is_empty();
        if empty {
            return;
        }
        self.close_editor(window, cx);
        self.send(delivery, window, cx);
    }

    /// This chat is shown in a side pane, with a button to close it.
    pub fn set_pane(&mut self, pane: bool, cx: &mut Context<Self>) {
        if self.pane != pane {
            self.pane = pane;
            cx.notify();
        }
    }

    /// Show the subagent map in place of the transcript, or go back to the transcript.
    pub fn set_agents_open(&mut self, open: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.agents_open = open;
        if open && self.agent_map.is_none() {
            let map = cx.new(|cx| AgentMap::new(self.store.clone(), self.id, cx));
            self._subs.push(cx.subscribe_in(&map, window, |this, _, ev: &AgentMapEvent, window, cx| match ev {
                AgentMapEvent::Open(id) => cx.emit(ChatEvent::Open(*id)),
                AgentMapEvent::Close => this.set_agents_open(false, window, cx),
            }));
            self.agent_map = Some(map);
        }
        cx.notify();
    }

    /// Show or hide the terminal (its shell keeps running while hidden).
    pub fn toggle_terminal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.set_terminal_open(!self.terminal_open, window, cx);
    }

    pub fn set_terminal_open(&mut self, open: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.terminal_open = open;
        if open && self.terminal.is_none() {
            let dir = self.store.read(cx).session(self.id).map(|s| s.meta.cwd().to_path_buf()).unwrap_or_default();
            let store = self.store.clone();
            let id = self.id;
            let view = cx.new(|cx| TerminalView::new(store, id, dir, false, window, cx));
            self.watch_terminal(&view, window, cx);
            self.terminal = Some(view);
        }
        match (&self.terminal, open) {
            (Some(t), true) => t.update(cx, |t, cx| t.focus(window, cx)),
            _ => self.focus(window, cx),
        }
        cx.notify();
    }

    /// Take over the terminal opened beside the new-chat box this chat was started from.
    pub fn adopt_terminal(&mut self, view: Entity<TerminalView>, open: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.watch_terminal(&view, window, cx);
        self.terminal = Some(view);
        self.terminal_open = open;
        cx.notify();
    }

    fn watch_terminal(&mut self, view: &Entity<TerminalView>, window: &mut Window, cx: &mut Context<Self>) {
        self._subs.push(cx.subscribe_in(view, window, |this, _, ev: &TerminalEvent, window, cx| match ev {
            TerminalEvent::Hide => this.set_terminal_open(false, window, cx),
        }));
    }

    /// Show or hide the Changes panel.
    /// Show the repo's git graph beside the chat (or hide it).
    pub fn set_graph_open(&mut self, open: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.graph_open = open;
        if open {
            // One side panel at a time.
            self.set_changes_open(false, cx);
            self.artifact_open = false;
        }
        if open && self.graph.is_none() {
            let project = self.store.read(cx).session(self.id).map(|s| s.meta.cwd().to_path_buf()).unwrap_or_default();
            let store = self.store.clone();
            let graph = cx.new(|cx| GitGraph::new(store, project, true, window, cx));
            self._subs.push(cx.subscribe_in(&graph, window, |this, g, ev: &GitGraphEvent, window, cx| match ev {
                GitGraphEvent::Close => this.set_graph_open(false, window, cx),
                GitGraphEvent::ToggleFull => {
                    this.graph_full = !this.graph_full;
                    let full = this.graph_full;
                    g.update(cx, |g, cx| g.set_full(full, cx));
                    cx.notify();
                }
                GitGraphEvent::OpenChanges => {
                    this.set_changes_open(true, cx);
                    // Whoever made them: that is what the graph's row counts.
                    if let Some(c) = &this.changes {
                        c.update(cx, |c, cx| c.set_all(true, cx));
                    }
                }
                GitGraphEvent::RunInTerminal(command) => {
                    this.set_terminal_open(true, window, cx);
                    if let Some(t) = &this.terminal {
                        t.update(cx, |t, _| t.type_in(format!("{command}\r")));
                    }
                }
            }));
            self.graph = Some(graph);
        }
        if !open {
            self.graph_full = false;
            if let Some(g) = &self.graph {
                g.update(cx, |g, cx| g.set_full(false, cx));
            }
        }
        cx.notify();
    }

    /// Show an artifact in the panel beside the chat (opening the panel if it is closed).
    pub fn open_artifact(&mut self, entry: EntryId, window: &mut Window, cx: &mut Context<Self>) {
        let _ = window;
        self.artifact_open = true;
        // One side panel at a time.
        self.set_changes_open(false, cx);
        self.graph_open = false;
        self.graph_full = false;
        match &self.artifact {
            Some(panel) => panel.update(cx, |p, cx| p.show(entry, cx)),
            None => {
                let (id, store) = (self.id, self.store.clone());
                let panel = cx.new(|cx| ArtifactPanel::new(id, entry, store, cx));
                self._subs.push(cx.subscribe(&panel, |this, _, ev: &ArtifactEvent, cx| match ev {
                    ArtifactEvent::Close => {
                        this.artifact_open = false;
                        cx.notify();
                    }
                }));
                self.artifact = Some(panel);
            }
        }
        cx.notify();
    }

    pub fn set_changes_open(&mut self, open: bool, cx: &mut Context<Self>) {
        self.changes_open = open;
        if open {
            self.graph_open = false;
            self.graph_full = false;
            self.artifact_open = false;
        }
        if open && self.changes.is_none() {
            let (id, store) = (self.id, self.store.clone());
            let panel = cx.new(|cx| ChangesPanel::new(id, store, cx));
            self._subs.push(cx.subscribe(&panel, |this, _, ev: &ChangesEvent, cx| match ev {
                ChangesEvent::Close => this.set_changes_open(false, cx),
            }));
            self.changes = Some(panel);
        }
        if let Some(panel) = &self.changes {
            panel.update(cx, |p, cx| p.set_visible(open, cx));
        }
        cx.notify();
    }

    /// Totals across this chat and its subagents.
    fn refresh_change_summary(&mut self, cx: &App) -> ChangeSummary {
        let store = self.store.read(cx);
        let sessions: Vec<&SessionState> = store.session(self.id).into_iter().chain(store.children(self.id)).collect();
        let fingerprint = sessions.iter().fold(0u64, |acc, s| acc.rotate_left(7) ^ s.changes_fingerprint());
        if self.change_summary.0 != fingerprint {
            let changes: Vec<FileChange> = sessions.iter().flat_map(|s| s.file_changes()).collect();
            let summary = ChangeSummary::with_stats(&changes, |c| self.diffs.stats(&c.diffs));
            self.change_summary = (fingerprint, summary);
        }
        self.change_summary.1
    }

    /// A change from the composer's run-settings chip; it is also remembered for new chats.
    fn apply_pick(&mut self, pick: Pick, window: &mut Window, cx: &mut Context<Self>) {
        let Some(meta) = self.store.read(cx).session(self.id).map(|s| s.meta.clone()) else { return };
        match pick {
            Pick::Model(Some(model)) => {
                self.dispatch(SessionCommand::SetModel { model: model.clone() }, window, cx);
                self.store.read(cx).record_model(meta.agent, Some(&model));
            }
            Pick::Effort(Some(effort)) => {
                self.dispatch(SessionCommand::SetEffort { effort: effort.clone() }, window, cx);
                self.store.read(cx).record_options(meta.agent, Some(&effort), meta.context_limit.as_deref());
            }
            Pick::Context(Some(context)) => {
                self.dispatch(SessionCommand::SetContext { context: context.clone() }, window, cx);
                self.store.read(cx).record_options(meta.agent, meta.effort.as_deref(), Some(&context));
            }
            // A running chat can't go back to the agent's default or change agent.
            _ => {}
        }
    }

    fn dispatch(&self, command: SessionCommand, window: &mut Window, cx: &mut Context<Self>) {
        let id = self.id;
        self.store.update(cx, |s, cx| {
            s.dispatch(AppCommand::Session { id, command }, window, cx);
        });
    }

    fn send(&mut self, delivery: Delivery, window: &mut Window, cx: &mut Context<Self>) {
        let typed = self.input.read(cx).value().trim().to_string();
        if typed.is_empty() && self.attachments.is_empty() && self.commit_refs.is_empty() {
            return;
        }
        let text = commit_ref::with_refs(&typed, &std::mem::take(&mut self.commit_refs));
        if let Some(entry_id) = self.editing.take() {
            let id = self.id;
            self.store.update(cx, |s, cx| {
                s.dispatch(AppCommand::EditMessage { id, entry_id, text }, window, cx);
            });
        } else {
            // Another computer's agent reads what it is sent there: the files go first.
            let hub = self.store.read(cx).hub.clone();
            let mut attachments = vec![];
            for path in std::mem::take(&mut self.attachments) {
                match crate::repo::to_hub(&hub, &path) {
                    Ok(sent) => attachments.push(Attachment { mime: mime_for(&path), path: sent }),
                    Err(e) => {
                        window.push_notification(Notification::error(format!("Couldn't send {}: {e:#}", path.display())), cx);
                        return;
                    }
                }
            }
            self.dispatch(SessionCommand::Prompt { text, attachments, delivery }, window, cx);
        }
        self.input.update(cx, |i, cx| i.set_value("", window, cx));
        self.follow = true;
        self.scroll.scroll_to_bottom();
        cx.notify();
    }

    /// Developer hook: commits waiting in the composer, as if dragged in.
    pub fn dev_commit_refs(&mut self, refs: Vec<CommitRef>, cx: &mut Context<Self>) {
        self.commit_refs = refs;
        cx.notify();
    }

    /// Put text in the composer and focus it (dev hooks, shortcuts).
    pub fn prefill(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        let t = text.to_string();
        self.input.update(cx, |i, cx| {
            i.set_value(t, window, cx);
            i.focus(window, cx);
        });
        cx.notify();
    }

    fn start_edit(&mut self, entry_id: EntryId, text: String, window: &mut Window, cx: &mut Context<Self>) {
        self.editing = Some(entry_id);
        self.input.update(cx, |i, cx| {
            i.set_value(text, window, cx);
            i.focus(window, cx);
        });
        cx.notify();
    }

    /// A message's right-click menu: the link under the pointer, the selection, then the message.
    fn open_message_menu(&mut self, entry: &str, link: Option<SharedString>, at: Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(s) = self.store.read(cx).session(self.id) else { return };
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
                menu = menu.item(PopupMenuItem::new("Copy selection").icon(icon("copy")).on_click(move |_, window, cx| menus::copy_text(sel.clone(), window, cx)));
            }
            let all = text.clone();
            menu = menu.item(PopupMenuItem::new("Copy message").icon(icon("copy")).on_click(move |_, window, cx| menus::copy_text(all.clone(), window, cx)));
            if let Some(plain) = plain {
                menu = menu.item(PopupMenuItem::new("Copy as plain text").icon(icon("file-text")).on_click(move |_, window, cx| menus::copy_text(plain.clone(), window, cx)));
            }
            if let Some(state) = state {
                menu = menu.item(PopupMenuItem::new("Select all").icon(icon("text-cursor")).on_click(move |_, _, cx| state.update(cx, |st, cx| st.select_all(cx))));
            }
            if composer {
                let quoted = selection.unwrap_or_else(|| text.clone());
                let me = me.clone();
                menu = menu.separator().item(PopupMenuItem::new("Quote in reply").icon(icon("text-quote")).on_click(move |_, window, cx| {
                    me.update(cx, |this, cx| this.quote_in_reply(&quoted, window, cx)).ok();
                }));
            }
            if editable {
                menu = menu.item(PopupMenuItem::new("Edit and resend").icon(icon("pencil")).on_click(move |_, window, cx| {
                    me.update(cx, |this, cx| this.start_edit(entry.clone(), text.clone(), window, cx)).ok();
                }));
            }
            menu
        });
    }

    /// Adds `text` to the composer as a Markdown quote, to answer under it.
    fn quote_in_reply(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        let typed = self.input.read(cx).value().trim_end().to_string();
        let quoted = menus::quote(text);
        let value = if typed.is_empty() { quoted } else { format!("{typed}\n\n{quoted}") };
        self.input.update(cx, |i, cx| {
            i.set_value(value, window, cx);
            i.focus(window, cx);
        });
        cx.notify();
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

    fn cancel_edit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.editing.take().is_some() {
            self.input.update(cx, |i, cx| i.set_value("", window, cx));
            cx.notify();
        }
    }

    fn copy(text: &str, window: &mut Window, cx: &mut App) {
        cx.write_to_clipboard(ClipboardItem::new_string(text.to_string()));
        window.push_notification(Notification::success("Copied to clipboard").autohide(true), cx);
    }

    /// Slash commands matching what's typed (only while typing the command name).
    fn slash_matches(&self, cx: &App) -> Vec<CommandInfo> {
        let text = self.input.read(cx).value();
        let Some(query) = text.strip_prefix('/') else { return vec![] };
        if query.contains(char::is_whitespace) {
            return vec![];
        }
        let Some(session) = self.store.read(cx).session(self.id) else { return vec![] };
        // Until the agent reports its own commands, use the ones it had last time.
        let commands = if !session.commands.iter().any(|c| !c.skill) {
            self.store.read(cx).known_commands(session.meta.agent)
        } else {
            session.commands.clone()
        };
        rank_commands(&commands, query)
    }

    fn pick_slash(&mut self, cmd: &CommandInfo, window: &mut Window, cx: &mut Context<Self>) {
        let value = format!("/{} ", cmd.name);
        self.input.update(cx, |i, cx| i.set_value(value, window, cx));
        self.slash_sel = 0;
        cx.notify();
    }

    /// Keyboard handling for the slash menu and edit mode (runs before the text box).
    fn on_keystroke(&mut self, ev: &KeystrokeEvent, window: &mut Window, cx: &mut Context<Self>) {
        if !self.input.read(cx).focus_handle(cx).is_focused(window) {
            return;
        }
        let k = &ev.keystroke;
        if k.key == "e" && k.modifiers.secondary(cx) && k.modifiers.shift && !k.modifiers.alt {
            self.open_editor(window, cx);
            cx.stop_propagation();
            return;
        }
        if k.key == "v" && k.modifiers.secondary(cx) && !k.modifiers.shift && !k.modifiers.alt {
            // A pasted screenshot / copied file becomes an attachment; text falls through to the box.
            let pasted = clip::attachments_from_clipboard(cx);
            if !pasted.is_empty() {
                for p in pasted {
                    if !self.attachments.contains(&p) {
                        self.attachments.push(p);
                    }
                }
                cx.notify();
                cx.stop_propagation();
            }
            return;
        }
        if k.key == "enter" && self.editing.is_none() {
            let busy = self.is_busy(cx);
            let has_text = !self.input.read(cx).value().trim().is_empty() || !self.attachments.is_empty();
            let m = &k.modifiers;
            if m.alt && !m.shift && !m.secondary(cx) {
                // Alt+Enter stops a running turn and sends right away; when idle it just sends.
                if has_text {
                    let delivery = if busy { Delivery::Interrupt } else { self.enter_delivery(cx) };
                    self.send(delivery, window, cx);
                }
                cx.stop_propagation();
                return;
            }
            if busy && has_text && m.shift && m.secondary(cx) {
                // Ctrl+Shift+Enter queues. Plain Shift+Enter falls through to the textarea,
                // which inserts a newline.
                self.send(Delivery::Normal, window, cx);
                cx.stop_propagation();
                return;
            }
        }
        if k.modifiers.modified() {
            return;
        }
        let matches = self.slash_matches(cx);
        if matches.is_empty() {
            if k.key == "escape" && self.editing.is_some() {
                self.cancel_edit(window, cx);
                cx.stop_propagation();
            }
            return;
        }
        match k.key.as_str() {
            "up" => self.slash_sel = (self.slash_sel + matches.len() - 1) % matches.len(),
            "down" => self.slash_sel = (self.slash_sel + 1) % matches.len(),
            "tab" | "enter" => {
                let cmd = matches[self.slash_sel.min(matches.len() - 1)].clone();
                self.pick_slash(&cmd, window, cx);
            }
            "escape" => {
                self.input.update(cx, |i, cx| i.set_value("", window, cx));
            }
            _ => return,
        }
        cx.stop_propagation();
        cx.notify();
    }

    /// The agent is mid-turn (or waiting on you), so a new message queues or steers.
    fn is_busy(&self, cx: &App) -> bool {
        self.store.read(cx).session(self.id).is_some_and(|s| matches!(s.meta.status, SessionStatus::Working | SessionStatus::NeedsInput | SessionStatus::Starting))
    }

    /// What plain Enter does: steer the running turn where the agent allows it, else queue.
    fn enter_delivery(&self, cx: &App) -> Delivery {
        let steer = self.store.read(cx).session(self.id).is_some_and(|s| s.meta.agent.supports_steering());
        if steer && self.is_busy(cx) { Delivery::Steer } else { Delivery::Normal }
    }

    fn attach(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        let rx = cx.prompt_for_paths(PathPromptOptions { files: true, directories: false, multiple: true, prompt: Some("Attach".into()) });
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(Some(paths))) = rx.await {
                let _ = this.update(cx, |this, cx| {
                    this.attachments.extend(paths);
                    cx.notify();
                });
            }
        })
        .detach();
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
        state
    }

    // ------------------------------------------------------------------ header

    /// "+2 projects" next to the chat's folder: lists them, removes one, adds another.
    fn render_projects_chip(&self, primary: &std::path::Path, extra: &[PathBuf], cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let pal = tokens::p(cx);
        let id = self.id;
        let store = self.store.clone();
        let weak = cx.entity().downgrade();
        let primary = primary.to_path_buf();
        let extra = extra.to_vec();
        let label = match extra.len() {
            0 => "+ repo".to_string(),
            1 => "+1 repo".to_string(),
            n => format!("+{n} repos"),
        };
        Button::new("chat-projects")
            .ghost()
            .xsmall()
            .text_color(if extra.is_empty() { pal.text_faint } else { pal.text_muted })
            .label(label)
            .tooltip("Repos this chat works across")
            .dropdown_menu(move |mut menu, _, _| {
                menu = menu.label("Repos").item(PopupMenuItem::new(format!("{} · primary", folder_name(&primary))).icon(icon("folder")).disabled(true));
                for (i, p) in extra.iter().enumerate() {
                    let store = store.clone();
                    let mut rest = extra.clone();
                    rest.remove(i);
                    menu = menu.item(PopupMenuItem::new(format!("Remove {}", folder_name(p))).icon(icon("x")).on_click(move |_, window, cx| {
                        let projects = rest.clone();
                        store.update(cx, |s, cx| {
                            s.dispatch(AppCommand::SetExtraProjects { id, projects }, window, cx);
                        });
                    }));
                }
                let weak = weak.clone();
                menu.separator().item(PopupMenuItem::new("Add repo…").icon(icon("folder-plus")).on_click(move |_, _, cx| {
                    if let Some(v) = weak.upgrade() {
                        v.update(cx, |_, cx| cx.emit(ChatEvent::AddProject(id)));
                    }
                }))
            })
    }

    /// The chat's title bar: what it is and where it runs, its state, then its tools.
    fn render_header(&mut self, s: &SessionState, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let pal = tokens::p(cx);
        let m = &s.meta;
        let id = self.id;
        let project = m.project.clone();
        let extra = m.extra_projects.clone();
        let worktree = m.worktree.clone();
        // Chats in a project can take more projects; subagents follow their orchestrator.
        let multi = m.kind == SessionKind::Chat && !m.general && m.parent.is_none();
        let elapsed = self
            .working_since
            .filter(|_| matches!(m.status, SessionStatus::Working | SessionStatus::NeedsInput) && !self.compact(m.kind))
            .map(|since| since.elapsed());
        let error = match &m.status {
            SessionStatus::Error(e) => Some(e.clone()),
            _ => None,
        };
        let needs = m.status == SessionStatus::NeedsInput;
        // With several accounts of the agent, whose this one is.
        let agent_name = match self.store.read(cx).account_label(m) {
            Some(account) => format!("{} · {account}", m.agent.display_name()),
            None => m.agent.display_name().to_string(),
        };
        let tools = self.render_tools(m, cx);
        // What the toolbar needs beside the title, against the room the header had when last
        // painted (unknown before the first frame: assume it fits).
        let fit = header_fit(self.header_width.get() / f32::from(sz(1.)), elapsed.is_some(), tools.count(), tools.changes, tools.close.is_some());
        // With no tools besides the menu there is no second row to make.
        let (narrow, short) = (fit != HeaderFit::Wide && tools.count() > 0, fit == HeaderFit::Tight);
        let status = status_pill(&format!("hdr-{id}"), &m.status, elapsed.filter(|_| !short), short, cx)
            .when_some(error, |d, e| d.tooltip(move |window, cx| Tooltip::new(e.clone()).build(window, cx)))
            // The request waits at the end of the transcript.
            .when(needs, |d| {
                d.cursor_pointer()
                    .hover(|d| d.bg(pal.warning.opacity(0.18)))
                    .tooltip(|window, cx| Tooltip::new("Show what it's waiting for").build(window, cx))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.follow = true;
                        this.scroll.scroll_to_bottom();
                        cx.notify();
                    }))
            });

        let measure = {
            let cell = self.header_width.clone();
            canvas(
                move |bounds, window, _| {
                    let now = f32::from(bounds.size.width);
                    if (now - cell.get()).abs() > 0.5 {
                        cell.set(now);
                        window.refresh();
                    }
                },
                |_, _, _, _| {},
            )
            .absolute()
            .size_full()
        };
        let identity = h_flex()
            .flex_1()
            .min_w_0()
            .gap(sz(12.))
            .items_center()
            .child(agent_avatar(m.agent, 34.))
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .gap(sz(1.))
                    .child(div().min_w_0().font_weight(FontWeight::SEMIBOLD).truncate().child(m.title.clone()))
                    .child(
                        h_flex()
                            .min_w_0()
                            .h(sz(20.))
                            .gap(sz(6.))
                            .items_center()
                            .text_size(sz(tokens::text::XS))
                            // Short on room, the avatar alone names the agent.
                            .when(!self.compact(m.kind) && !narrow, |d| {
                                d.child(div().flex_none().text_color(pal.text_muted).child(agent_name))
                                    .child(div().flex_none().text_color(pal.text_faint).child("·"))
                            })
                            .child(div().min_w_0().truncate().text_color(pal.text_faint).child(tildify(&m.project)))
                            .when_some(worktree, |d, w| d.child(super::worktree::tag(&w, &pal)))
                            .when_some(m.pr.clone(), |d, pr| d.child(div().flex_none().child(super::pr::chip(self.store.clone(), id, &pr, Anchor::BottomLeft, cx))))
                            .when(multi, |d| d.child(self.render_projects_chip(&project, &extra, cx))),
                    ),
            );
        let ChatTools { close, buttons, more, .. } = tools;
        if !narrow {
            return v_flex()
                .flex_none()
                .relative()
                .border_b_1()
                .border_color(pal.border)
                .child(measure)
                .child(
                    h_flex()
                        .px(sz(16.))
                        .py(sz(10.))
                        .gap(sz(12.))
                        .items_center()
                        .child(identity)
                        .child(status)
                        .child(tool_island(&pal).children(close).children(buttons).child(more)),
                );
        }
        // Too narrow for all of it on one line: the title keeps its row with the state and the
        // chat's menu, and the rest of the tools take a row of their own.
        let spare = !buttons.is_empty();
        v_flex()
            .flex_none()
            .relative()
            .border_b_1()
            .border_color(pal.border)
            .child(measure)
            .child(h_flex().px(sz(16.)).py(sz(10.)).gap(sz(10.)).items_center().child(identity).child(status).child(tool_island(&pal).children(close).child(more)))
            .when(spare, |d| d.child(h_flex().px(sz(16.)).pb(sz(10.)).child(tool_island(&pal).flex_wrap().children(buttons))))
    }

    /// Changes, terminal, Remote Control and the chat's menu: equal quiet buttons for one
    /// hairline island. The header decides whether they share a row with the title.
    fn render_tools(&mut self, m: &SessionMeta, cx: &mut Context<Self>) -> ChatTools {
        let pal = tokens::p(cx);
        let id = self.id;
        let store = self.store.clone();
        let project = m.cwd().to_path_buf();
        let worktree = super::worktree::live(m).map(|w| w.path.clone());
        let rc = m.remote_control.clone();
        let local_hub = self.store.read(cx).hub.is_local();
        let pinned = m.pinned;
        let is_repo = m.kind == SessionKind::Chat && !m.general && crate::repo::is_repo(&self.store.read(cx).hub, m.cwd());
        // A chat in a repo can have changes the agent didn't make with its edit tool.
        let changes = Some(self.refresh_change_summary(cx)).filter(|c| (c.total > 0 || is_repo) && m.kind == SessionKind::Chat);
        let changes_open = self.changes_open;
        let graph_open = self.graph_open;
        // A chat in a repo can ship its work; once it has a pull request, the header chip does.
        let ships = is_repo && m.parent.is_none() && m.pr.is_none() && super::worktree::live(m).is_some() == m.worktree.is_some();
        let terminal_open = self.terminal_open;
        let tool = |id: &'static str| Button::new(id).ghost().small().h(sz(26.)).min_w(sz(28.));
        let pane = self.pane;
        let me = cx.entity().downgrade();

        let has_changes = changes.is_some();
        let close = pane.then(|| tool("close-pane").icon(icon("x")).tooltip("Close this pane  (Ctrl+Alt+W)").on_click(cx.listener(move |_, _, _, cx| cx.emit(ChatEvent::ClosePane(id)))).into_any_element());
        let mut buttons: Vec<AnyElement> = vec![];
        if let Some(c) = changes {
            let waiting = c.pending > 0;
            buttons.push(
                tool("changes-toggle")
                    .selected(changes_open)
                    .when(waiting, |b| b.bg(pal.warning.opacity(0.12)))
                    .child(
                        h_flex()
                            .gap(sz(7.))
                            .px(sz(2.))
                            .items_center()
                            .text_size(sz(tokens::text::SM))
                            .child(icon("file-diff").size(sz(14.)).text_color(if waiting { pal.warning } else { pal.text_muted }))
                            .child(stat_label(c.stats, &pal)),
                    )
                    .tooltip(if waiting { format!("{} waiting for review", c.pending) } else { "File changes".to_string() })
                    .on_click(cx.listener(move |this, _, _, cx| this.set_changes_open(!changes_open, cx)))
                    .into_any_element(),
            );
        }
        if is_repo {
            buttons.push(
                tool("git-graph-toggle")
                    .selected(graph_open)
                    .icon(icon("git-graph"))
                    .tooltip(format!("Git graph of {}", tildify(&project)))
                    .on_click(cx.listener(move |this, _, window, cx| this.set_graph_open(!graph_open, window, cx)))
                    .into_any_element(),
            );
        }
        if ships {
            buttons.push(super::pr::ship_button(self.store.clone(), id, Anchor::BottomRight, cx));
        }
        buttons.extend(super::github::actions_button("github-actions", m.project.clone(), self.store.clone(), Anchor::BottomRight, cx));
        buttons.push(
            tool("terminal-toggle")
                .selected(terminal_open)
                .icon(icon("square-terminal"))
                .tooltip(format!("Terminal in {}  (Ctrl+`)", tildify(&project)))
                .on_click(cx.listener(|this, _, window, cx| this.toggle_terminal(window, cx)))
                .into_any_element(),
        );
        if m.agent.supports_remote_control() {
            buttons.push(
                tool("remote-control")
                    .when(rc.enabled, |b| b.bg(pal.brand_soft).text_color(pal.brand))
                    .loading(rc.pending)
                    .icon(icon("smartphone"))
                    .tooltip(rc.error.clone().unwrap_or_else(|| {
                        if rc.enabled {
                            rc.url.clone().unwrap_or_else(|| "Continue this chat from claude.ai or the Claude app".into())
                        } else {
                            "Continue this chat from your phone via Claude Remote Control".into()
                        }
                    }))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        let enabled = !this.store.read(cx).session(id).map(|s| s.meta.remote_control.enabled).unwrap_or(false);
                        this.dispatch(SessionCommand::SetRemoteControl { enabled }, window, cx);
                    }))
                    .into_any_element(),
            );
        }
        let accounts = self.store.read(cx).accounts_of(m);
        let (account, busy) = (m.account.clone(), m.status.is_busy());
        let more = tool("more")
            .icon(icon("ellipsis"))
            .tooltip("Chat options")
            .dropdown_menu(move |menu, window, cx| {
                let on_disk = local_hub;
                let (s1, s2, s3, s4) = (store.clone(), store.clone(), store.clone(), store.clone());
                let project = project.clone();
                let worktree = worktree.clone();
                let me = me.clone();
                menu.item(PopupMenuItem::new(if pinned { "Unpin chat" } else { "Pin chat" }).icon(icon("pin")).on_click(move |_, w, cx| {
                    s1.update(cx, |s, cx| {
                        s.dispatch(AppCommand::PinSession { id, pinned: !pinned }, w, cx);
                    });
                }))
                .item(PopupMenuItem::new("Open in a new window").icon(icon("square-arrow-out-up-right")).on_click(move |_, _, cx| {
                    me.update(cx, |_, cx| cx.emit(ChatEvent::Detach(id))).ok();
                }))
                // Another computer's folders aren't on this one's disk.
                .item(
                    PopupMenuItem::new(match (on_disk, worktree.is_some()) {
                        (true, true) => "Open worktree folder",
                        (true, false) => "Open repo folder",
                        (false, _) => "Open folder (on another computer)",
                    })
                    .icon(icon("folder-open"))
                    .disabled(!on_disk)
                    .on_click(move |_, _, cx| {
                        super::worktree::open_folder(&project, cx);
                    }),
                )
                .when_some(worktree, |menu, path| {
                    menu.item(PopupMenuItem::new("Copy worktree path").icon(icon("copy")).on_click(move |_, _, cx| super::worktree::copy_path(&path, cx)))
                        .item(PopupMenuItem::new("Remove worktree…").icon(icon("folder-x")).on_click(move |_, window, cx| {
                            super::worktree::ask(s4.clone(), id, false, window, cx);
                        }))
                })
                .map(|menu| super::accounts::switch_menu(menu, store.clone(), id, &accounts, account.clone(), busy, window, cx))
                .separator()
                .item(PopupMenuItem::new("Archive").icon(icon("archive")).on_click(move |_, w, cx| {
                    s2.update(cx, |s, cx| {
                        s.dispatch(AppCommand::Archive { id, archived: true }, w, cx);
                    });
                }))
                .item(PopupMenuItem::new("Delete").icon(icon("delete")).on_click(move |_, w, cx| super::worktree::delete_chat(&s3, id, w, cx)))
            })
            .into_any_element();
        ChatTools { close, buttons, more, changes: has_changes }
    }

    /// Next to a side panel or a design the chat is narrow: its header and composer say less.
    fn compact(&self, kind: SessionKind) -> bool {
        let terminal_beside = self.terminal_open && tokens::appearance().terminal_dock.is_side();
        self.changes_open || self.artifact_open || terminal_beside || kind == SessionKind::Design
    }

    // ------------------------------------------------------------------ run controls

    /// How full the context window is, as a small ring, with Copilot's credits beside it.
    fn render_context(&self, s: &SessionState, cx: &App) -> Option<AnyElement> {
        let pal = tokens::p(cx);
        let ctx = s.meta.context;
        if ctx.used_tokens == 0 && ctx.credits.is_none() {
            return None;
        }
        let f = ctx.fraction();
        let level = UsageLevel::from_fraction(f);
        let compact = self.compact(s.meta.kind);
        let credits = ctx.credits.filter(|_| !compact);
        let share = if ctx.window_tokens > 0 {
            format!("{:.0}%", f * 100.0)
        } else {
            format_tokens(ctx.used_tokens)
        };
        let mut tip = format!(
            "Context window: {} of {} tokens",
            format_tokens(if ctx.window_tokens > 0 { ctx.used_tokens.min(ctx.window_tokens) } else { ctx.used_tokens }),
            if ctx.window_tokens > 0 { format_tokens(ctx.window_tokens) } else { "?".into() },
        );
        if let Some(c) = ctx.cost_usd {
            tip.push_str(&format!(" · session cost ${c:.2}"));
        }
        if let Some(c) = ctx.credits {
            tip.push_str(&format!(" · {} used", format_credits(c)));
        }
        Some(
            h_flex()
                .id("ctx-gauge")
                .flex_none()
                .h(sz(30.))
                .px(sz(8.))
                .gap(sz(6.))
                .items_center()
                .rounded(sz(tokens::radius::MD))
                .text_size(sz(tokens::text::SM))
                .text_color(pal.text_muted)
                .hover(|d| d.bg(pal.surface_hover))
                .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
                // Short on room, the ring says it and the tooltip has the numbers.
                .when(ctx.used_tokens > 0 || compact, |d| {
                    d.child(ProgressCircle::new("ctx-ring").value(f * 100.0).color(level_color(level, cx)).size(sz(14.)))
                })
                .when(ctx.used_tokens > 0 && !compact, |d| d.child(share))
                .when_some(credits, |d, c| d.child(div().text_color(pal.text_faint).child(format_credits(c))))
                .into_any_element(),
        )
    }

    /// The model, reasoning and context-window picker, once the agent has listed its models.
    fn render_model_picker(&self, s: &SessionState, cx: &mut Context<Self>) -> Option<AnyElement> {
        if s.models.is_empty() {
            return None;
        }
        let m = &s.meta;
        let (efforts, contexts) = settings_for(&s.models, m.model.as_deref());
        let settings = RunSettings {
            agents: vec![],
            agent: Some(m.agent),
            models: s.models.clone(),
            model: m.model.clone(),
            efforts,
            effort: m.effort.clone(),
            contexts,
            context: m.context_limit.clone(),
            allow_default: false,
            compact: self.compact(m.kind),
        };
        let weak = cx.entity().downgrade();
        Some(run_settings("chat-run", settings, weak, |v: &mut ChatView, pick, window, cx| v.apply_pick(pick, window, cx), cx))
    }

    // ------------------------------------------------------------------ entries

    fn render_entry(&mut self, e: &Entry, live: bool, cx: &mut Context<Self>) -> AnyElement {
        let hub = self.store.read(cx).hub.clone();
        let theme = cx.theme().clone();
        match e {
            Entry::User { id, text, attachments, agent_ref, .. } => {
                let pal = tokens::p(cx);
                let (editable, live) = self
                    .store
                    .read(cx)
                    .session(self.id)
                    .map(|s| (s.meta.agent.supports_edit() && s.meta.parent.is_none() && agent_ref.is_some(), s.meta.status.is_live()))
                    .unwrap_or((false, false));
                let _ = live;
                let group: SharedString = format!("msg-{id}").into();
                let copy_text = text.clone();
                let edit_text = text.clone();
                let eid = id.clone();
                let being_edited = self.editing.as_deref() == Some(id.as_str());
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
                                            .on_mouse_up(MouseButton::Right, menu)
                                            .max_w_full()
                                            .min_w_0()
                                            .px(sz(16.))
                                            .py(sz(10.))
                                            .rounded(sz(tokens::radius::XL))
                                            .rounded_br(sz(tokens::radius::SM))
                                            .bg(pal.surface_hover)
                                            .border_1()
                                            .border_color(if being_edited { pal.warning.opacity(0.6) } else { pal.border })
                                            .text_size(sz(tokens::text::READ))
                                            .line_height(relative(1.55))
                                            .child(TextView::new(&state).selectable(true).style(markdown_style(cx)).code_block_actions(code_block_actions(group.clone())).on_link_click(links)),
                                    )
                                };
                                d.when(!refs.is_empty(), |d| {
                                    d.child(commit_ref::row().justify_end().children(refs.iter().enumerate().map(|(i, r)| commit_ref::card(r, ElementId::Name(format!("msg-commit-{id}-{i}").into()), &pal))))
                                })
                            })
                            .when(attachments.iter().any(|a| is_image(&a.path)), |d| {
                                d.child(h_flex().gap_2().flex_wrap().justify_end().children(
                                    attachments.iter().filter(|a| is_image(&a.path)).enumerate().map(|(i, a)| image_view(&crate::repo::local_path(&hub, &a.path, cx), format!("att-{id}-{i}"), 220., 160., cx)),
                                ))
                            })
                            .when(attachments.iter().any(|a| !is_image(&a.path)), |d| {
                                d.child(h_flex().gap_1().flex_wrap().children(attachments.iter().filter(|a| !is_image(&a.path)).map(|a| file_chip(&a.path, cx))))
                            }),
                        ),
                    )
                    .child(
                        h_flex()
                            .gap(sz(2.))
                            .invisible()
                            .group_hover(group, |d| d.visible())
                            .child(msg_action(ElementId::Name(format!("copy-{id}").into()), "copy", "Copy", &pal).on_click(move |_, window, cx| {
                                Self::copy(&copy_text, window, cx)
                            }))
                            .when(editable, |d| {
                                d.child(
                                    msg_action(ElementId::Name(format!("edit-{id}").into()), "pencil", "Edit and resend", &pal).on_click(cx.listener(
                                        move |this, _, window, cx| this.start_edit(eid.clone(), edit_text.clone(), window, cx),
                                    )),
                                )
                            }),
                    )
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
                            .line_height(relative(tokens::text::READ_LEADING))
                            .child(
                                TextView::new(&state)
                                    .selectable(true)
                                    .motion(stream_motion())
                                    .style(markdown_style(cx))
                                    .code_block_actions(code_block_actions(group.clone()))
                                    .on_link_click(links),
                            ),
                    )
                    .when(!*streaming, |d| {
                        d.child(
                            h_flex()
                                .gap(sz(2.))
                                .invisible()
                                .group_hover(group, |d| d.visible())
                                .child(msg_action(ElementId::Name(format!("copy-{id}").into()), "copy", "Copy", &pal).on_click(move |_, window, cx| {
                                    Self::copy(&copy_text, window, cx)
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
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .cursor_pointer()
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if !this.expanded.remove(&key) {
                                    this.expanded.insert(key.clone());
                                }
                                cx.notify();
                            }))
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
                                    m.item(PopupMenuItem::new(if open { "Hide thinking" } else { "Show thinking" }).icon(icon(if open { "chevrons-down-up" } else { "brain" })).on_click(move |_, _, cx| {
                                        me.update(cx, |this, cx| {
                                            if !this.expanded.remove(&key) {
                                                this.expanded.insert(key.clone());
                                            }
                                            cx.notify();
                                        })
                                        .ok();
                                    }))
                                    .item(PopupMenuItem::new("Copy thinking").icon(icon("copy")).on_click(move |_, window, cx| menus::copy_text(text.clone(), window, cx)))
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
                                .text_xs()
                                .text_color(theme.muted_foreground)
                                .line_height(relative(1.55))
                                .child(text.clone()),
                        )
                    })
                    .into_any_element()
            }
            Entry::Tool(t) => self.render_tool(t, cx),
            Entry::Image { id, path, .. } => v_flex().w_full().child(image_view(&crate::repo::local_path(&self.store.read(cx).hub, path, cx), format!("img-{id}"), 520., 380., cx)).into_any_element(),
            Entry::Artifact { id, .. } => {
                let pal = tokens::p(cx);
                let Some(shown) = artifact::find(self.store.read(cx), self.id, id) else { return div().into_any_element() };
                let target = artifact::Target { store: self.store.clone(), session: self.id, entry: id.clone(), version: None };
                let (me, entry) = (cx.entity().downgrade(), id.clone());
                // A design's pages open in the design's own window, in step with its pane.
                let design = self.store.read(cx).session(self.id).filter(|s| s.meta.kind == SessionKind::Design).map(|s| format!("design:{}", s.meta.project.display()));
                let page = shown.url.clone().zip(design).map(|(url, key)| (url, key, shown.title.clone()));
                v_flex()
                    .w_full()
                    .child(artifact::card(&shown, target, move |_, window, cx| {
                        if let Some((url, key, title)) = &page {
                            let place = crate::webview::place_for(window, cx);
                            crate::webview::show(cx, key, url, title, place);
                            return;
                        }
                        me.update(cx, |this, cx| this.open_artifact(entry.clone(), window, cx)).ok();
                    }, &pal))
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
                                    .child(div().text_sm().font_weight(FontWeight::SEMIBOLD).flex_1().child("Plan"))
                                    .child(div().text_xs().text_color(theme.muted_foreground).child(format!("{done}/{}", items.len()))),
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
                                    .text_sm()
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
                    .text_xs()
                    .text_color(color)
                    .items_start()
                    .child(icon(ic).size(sz(14.)))
                    .child(div().flex_1().child(text.clone()))
                    .context_menu(move |m, _, _| {
                        let copy = copy.clone();
                        m.item(PopupMenuItem::new("Copy").icon(icon("copy")).on_click(move |_, window, cx| menus::copy_text(copy.clone(), window, cx)))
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
                    .text_xs()
                    .text_color(theme.muted_foreground.opacity(0.7))
                    .child(div().h(sz(1.)).w(sz(18.)).bg(theme.border))
                    .child(parts.join(" · "))
                    .into_any_element()
            }
        }
    }

    /// The subagent session spawned by this tool call, if any.
    fn subagent_for(&self, tool_id: &str, cx: &App) -> Option<SessionId> {
        self.store
            .read(cx)
            .children(self.id)
            .into_iter()
            .find(|c| c.meta.subagent.as_ref().is_some_and(|i| i.tool_use_id == tool_id))
            .map(|c| c.meta.id)
    }

    /// Live strip of an orchestrator's subagents.
    /// One chip for a chat's subagents: how many run (and wait for you), opening the map.
    fn render_subagent_strip(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let pal = tokens::p(cx);
        let (running, total, needs) = self.store.read(cx).subagent_counts(self.id);
        if total == 0 {
            return None;
        }
        let open = self.agents_open;
        let label = match (running, total - running) {
            (0, done) => format!("{done} subagent{} finished", if done == 1 { "" } else { "s" }),
            (r, 0) => format!("{r} subagent{} running", if r == 1 { "" } else { "s" }),
            (r, done) => format!("{r} running · {done} finished"),
        };
        Some(
            h_flex()
                .px_4()
                .py(sz(6.))
                .gap_3()
                .items_center()
                .border_b_1()
                .border_color(pal.border)
                .bg(pal.chrome.opacity(0.5))
                .child(
                    h_flex()
                        .id("agents-chip")
                        .flex_none()
                        .gap(sz(8.))
                        .h(sz(30.))
                        .pl(sz(10.))
                        .pr(sz(12.))
                        .items_center()
                        .rounded(sz(tokens::radius::MD))
                        .border_1()
                        .border_color(if open { pal.brand.opacity(0.5) } else if needs > 0 { pal.warning.opacity(0.5) } else { pal.border })
                        .bg(if open { pal.brand_soft } else if needs > 0 { pal.warning.opacity(0.08) } else { pal.surface })
                        .cursor_pointer()
                        .hover(|d| d.border_color(pal.border_strong))
                        .tooltip(|window, cx| Tooltip::new("Show the agents as a map").build(window, cx))
                        .on_click(cx.listener(move |this, _, window, cx| this.set_agents_open(!open, window, cx)))
                        .child(icon("network").size(sz(14.)).text_color(if running > 0 { pal.brand } else { pal.text_muted }))
                        .child(div().text_size(sz(tokens::text::SM)).child(label))
                        .when(needs > 0, |d| d.child(div().text_size(sz(tokens::text::XS)).text_color(pal.warning).child(format!("{needs} waiting"))))
                        .child(icon(if open { "chevron-up" } else { "chevron-right" }).size(sz(13.)).text_color(pal.text_faint)),
                )
                .into_any_element(),
        )
    }

    /// Footer shown instead of the composer in a subagent chat.
    fn render_subagent_footer(&self, s: &SessionState, cx: &mut Context<Self>) -> AnyElement {
        let pal = tokens::p(cx);
        let parent = s.meta.parent;
        let live = s.meta.status.is_live();
        h_flex()
            .w_full()
            .gap_3()
            .px_4()
            .py_3()
            .items_center()
            .rounded(sz(tokens::radius::XL))
            .border_1()
            .border_color(pal.border)
            .bg(pal.surface)
            .child(icon("network").size(sz(16.)).text_color(pal.brand))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_size(sz(tokens::text::SM))
                    .text_color(pal.text_muted)
                    .child(if live {
                        "Runs on its own. Approve or answer its requests above."
                    } else {
                        "Finished. Its result went back to the orchestrator."
                    }),
            )
            .children(self.render_context(s, cx))
            .children(self.render_model_picker(s, cx))
            .when(live, |d| {
                d.child(
                    Button::new("stop-sub")
                        .small()
                        .danger()
                        .icon(icon("square"))
                        .label("Stop")
                        .on_click(cx.listener(|this, _, window, cx| this.dispatch(SessionCommand::Cancel, window, cx))),
                )
            })
            .when_some(parent, |d, pid| {
                d.child(
                    Button::new("open-orch")
                        .small()
                        .outline()
                        .icon(icon("arrow-up-left"))
                        .label("Orchestrator")
                        .on_click(cx.listener(move |_, _, _, cx| cx.emit(ChatEvent::Open(pid)))),
                )
            })
            .into_any_element()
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
    fn render_steps(&mut self, steps: &Steps, members: &[Entry], open: bool, cx: &mut Context<Self>) -> AnyElement {
        let pal = tokens::p(cx);
        let mut stats = DiffStats::default();
        for e in members {
            if let Entry::Tool(t) = e
                && !t.diffs.is_empty()
            {
                stats.add(self.diffs.stats(&t.diffs));
            }
        }
        let key = steps.id.clone();
        h_flex()
            .id(ElementId::Name(steps.id.clone().into()))
            .gap(sz(6.))
            .items_center()
            .text_size(sz(tokens::text::XS))
            .text_color(pal.text_muted)
            .cursor_pointer()
            .hover(|d| d.text_color(pal.text))
            .on_click(cx.listener(move |this, _, _, cx| {
                if !this.expanded.remove(&key) {
                    this.expanded.insert(key.clone());
                }
                cx.notify();
            }))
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
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if !this.expanded.remove(&key) {
                            this.expanded.insert(key.clone());
                        }
                        cx.notify();
                    }))
                    .child(icon(ic).size(sz(14.)).text_color(theme.muted_foreground))
                    .child(div().text_sm().font_weight(FontWeight::MEDIUM).flex_none().child(t.title.clone()))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_xs()
                            .font_family(theme.mono_font_family.clone())
                            .text_color(theme.muted_foreground)
                            .child(t.input.clone().unwrap_or_default()),
                    )
                    .when(stats.added + stats.removed > 0, |d| d.child(stat_label(stats, &pal)))
                    .when_some(self.subagent_for(&t.id, cx), |d, child| {
                        d.child(
                            Button::new(ElementId::Name(format!("open-sub-{}", t.id).into()))
                                .small()
                                .outline()
                                .icon(icon("arrow-up-right"))
                                .label("Open")
                                .on_click(cx.listener(move |_, _, _, cx| {
                                    cx.stop_propagation();
                                    cx.emit(ChatEvent::Open(child));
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
                                        .text_xs()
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
                                        .invisible()
                                        .group_hover(group, |d| d.visible())
                                        .on_click(move |_, window, cx| Self::copy(&copy_text, window, cx)),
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
        let has_panel = self.store.read(cx).session(self.id).is_some_and(|s| s.meta.kind == SessionKind::Chat);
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
            let b = Button::new(ElementId::Name(format!("perm-{}-{}", p.id, o.id).into())).small();
            let b = match o.kind {
                PermissionOptionKind::AllowOnce => b.primary().icon(icon("check")).label("Accept"),
                PermissionOptionKind::AllowAlways => b.outline().label(o.label.clone()),
                PermissionOptionKind::RejectOnce => b.ghost().label("Reject"),
                PermissionOptionKind::RejectAlways => b.ghost().label(o.label.clone()),
            };
            buttons = buttons.child(b.on_click(cx.listener(move |this, _, window, cx| {
                this.dispatch(SessionCommand::RespondPermission { entry_id: eid.clone(), option_id: oid.clone() }, window, cx);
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
                        .child(div().flex_1().min_w_0().truncate().text_size(sz(tokens::text::XS)).text_color(pal.text_faint).child(first.path.parent().map(tildify).unwrap_or_default()))
                        .child(stat_label(stats, &pal))
                        .when(has_panel, |d| {
                            d.child(
                                Button::new(ElementId::Name(format!("review-open-{}", p.id).into()))
                                    .ghost()
                                    .xsmall()
                                    .icon(icon("panel-right"))
                                    .tooltip("Open in Changes")
                                    .on_click(cx.listener(|this, _, _, cx| this.set_changes_open(true, cx))),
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
                        .child(div().flex_1().min_w_0().text_size(sz(tokens::text::XS)).text_color(pal.text_faint).child("Nothing is written until you accept."))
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
                .text_xs()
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
            let b = Button::new(ElementId::Name(format!("perm-{}-{}", p.id, o.id).into())).small().label(o.label.clone());
            let b = match o.kind {
                PermissionOptionKind::AllowOnce => b.primary(),
                PermissionOptionKind::AllowAlways => b.outline(),
                PermissionOptionKind::RejectOnce | PermissionOptionKind::RejectAlways => b.ghost(),
            };
            buttons = buttons.child(b.on_click(cx.listener(move |this, _, window, cx| {
                this.dispatch(SessionCommand::RespondPermission { entry_id: eid.clone(), option_id: oid.clone() }, window, cx);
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
                        .child(div().text_sm().font_weight(FontWeight::SEMIBOLD).child("Permission needed"))
                        .child(div().text_sm().text_color(theme.muted_foreground).child(p.title.clone())),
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
                            .text_xs()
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
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .child(div().flex_none().pt(sz(1.)).child(icon("circle-question-mark").size(sz(13.))))
                            .child(div().min_w_0().flex_1().child(qq.question.clone())),
                    )
                    .child(
                        div()
                            .pl(sz(21.))
                            .w_full()
                            .min_w_0()
                            .text_sm()
                            .text_color(theme.foreground)
                            .font_weight(FontWeight::MEDIUM)
                            .child(if a.is_empty() { "—".to_string() } else { a.join(", ") }),
                    )
            }))
            .into_any_element()
    }

    /// The pending question, one at a time, in place of the composer.
    fn render_question_dock(&mut self, q: &QuestionRequest, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let pal = tokens::p(cx);
        let eid = q.id.clone();
        let n = q.questions.len().max(1);
        let step = (*self.question_step.get(&eid).unwrap_or(&0)).min(n - 1);
        let Some(qq) = q.questions.get(step) else { return div().into_any_element() };
        let qi = step;
        let last = step + 1 == n;
        let selections = self.answers.entry(eid.clone()).or_insert_with(|| vec![vec![]; n]).clone();
        let picked = selections.get(qi).cloned().unwrap_or_default();
        let other = self.other_inputs.get(&(eid.clone(), qi)).cloned();
        let typed = other.as_ref().is_some_and(|i| !i.read(cx).value().trim().is_empty());
        let can_go = !picked.is_empty() || typed;

        let mut opts = v_flex().gap(sz(6.)).w_full().min_w_0();
        for o in &qq.options {
            let selected = picked.contains(&o.label);
            let label = o.label.clone();
            let eid2 = eid.clone();
            let multi = qq.multi_select;
            opts = opts.child(
                h_flex()
                    .id(ElementId::Name(format!("q-{}-{}-{}", q.id, qi, o.label).into()))
                    .w_full()
                    .min_w_0()
                    .gap_3()
                    .items_start()
                    .px_3()
                    .py(sz(8.))
                    .rounded(sz(tokens::radius::MD))
                    .border_1()
                    .cursor_pointer()
                    .border_color(if selected { theme.primary } else { theme.border })
                    .when(selected, |d| d.bg(theme.primary.opacity(0.1)))
                    .hover(|d| d.bg(theme.list_hover))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let sel = this.answers.entry(eid2.clone()).or_default();
                        while sel.len() <= qi {
                            sel.push(vec![]);
                        }
                        let s = &mut sel[qi];
                        if s.contains(&label) {
                            s.retain(|x| x != &label);
                        } else {
                            if !multi {
                                s.clear();
                            }
                            s.push(label.clone());
                        }
                        cx.notify();
                    }))
                    .child(
                        div()
                            .flex_none()
                            .mt(sz(2.))
                            .size(sz(14.))
                            .rounded(sz(if multi { 4. } else { 7. }))
                            .border_1()
                            .border_color(if selected { theme.primary } else { pal.text_faint })
                            .when(selected, |d| d.bg(theme.primary)),
                    )
                    .child(
                        v_flex()
                            .min_w_0()
                            .flex_1()
                            .child(div().text_sm().font_weight(FontWeight::MEDIUM).child(o.label.clone()))
                            .when_some(o.description.clone(), |d, desc| d.child(div().text_xs().text_color(theme.muted_foreground).child(desc))),
                    ),
            );
        }

        let eid_next = eid.clone();
        let eid_back = eid.clone();
        let eid_skip = eid.clone();
        let step_label = if n > 1 { Some(format!("{} of {}", step + 1, n)) } else { None };
        appear(
            ElementId::Name(format!("q-in-{}-{}", q.id, step).into()),
            v_flex()
                .gap_3()
                .w_full()
                .min_w_0()
                .p_4()
                .rounded(sz(tokens::radius::LG))
                .border_1()
                .border_color(theme.primary.opacity(0.45))
                .bg(pal.surface)
                .child(
                    h_flex()
                        .gap_2()
                        .items_center()
                        .child(icon("circle-question-mark").size(sz(15.)).text_color(theme.primary))
                        .child(div().text_xs().font_weight(FontWeight::SEMIBOLD).text_color(theme.primary).child(qq.header.clone().unwrap_or_else(|| "Question".into())))
                        .child(div().flex_1())
                        .when(qq.multi_select, |d| d.child(div().text_xs().text_color(theme.muted_foreground).child("choose any")))
                        .when_some(step_label, |d, l| d.child(div().text_xs().text_color(theme.muted_foreground).child(l))),
                )
                .child(div().w_full().min_w_0().text_sm().font_weight(FontWeight::SEMIBOLD).child(qq.question.clone()))
                .child(opts)
                .when_some(other, |d, input| d.child(div().w_full().min_w_0().child(Input::new(&input).small())))
                .child(
                    h_flex()
                        .gap_2()
                        .justify_end()
                        .child(
                            Button::new(ElementId::Name(format!("q-dismiss-{}", q.id).into()))
                                .ghost()
                                .small()
                                .label("Skip")
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.dispatch(SessionCommand::AnswerQuestion { entry_id: eid_skip.clone(), answers: vec![] }, window, cx);
                                })),
                        )
                        .when(step > 0, |d| {
                            d.child(
                                Button::new(ElementId::Name(format!("q-back-{}", q.id).into()))
                                    .outline()
                                    .small()
                                    .label("Back")
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        let st = this.question_step.entry(eid_back.clone()).or_insert(0);
                                        *st = st.saturating_sub(1);
                                        cx.notify();
                                    })),
                            )
                        })
                        .child(div().when(!can_go, |d| d.opacity(0.45)).child(
                            Button::new(ElementId::Name(format!("q-next-{}", q.id).into()))
                                .primary()
                                .small()
                                .icon(icon(if last { "send" } else { "arrow-right" }))
                                .label(if last { "Answer" } else { "Next" })
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    if !can_go {
                                        return;
                                    }
                                    // Fold the typed answer into this question's selection.
                                    if let Some(inp) = this.other_inputs.get(&(eid_next.clone(), qi)).cloned() {
                                        let v = inp.read(cx).value().trim().to_string();
                                        if !v.is_empty() {
                                            let sel = this.answers.entry(eid_next.clone()).or_default();
                                            while sel.len() <= qi {
                                                sel.push(vec![]);
                                            }
                                            sel[qi].push(v);
                                            inp.update(cx, |i, cx| i.set_value("", window, cx));
                                        }
                                    }
                                    if last {
                                        let mut answers = this.answers.get(&eid_next).cloned().unwrap_or_default();
                                        answers.resize(n, vec![]);
                                        this.dispatch(SessionCommand::AnswerQuestion { entry_id: eid_next.clone(), answers }, window, cx);
                                    } else {
                                        *this.question_step.entry(eid_next.clone()).or_insert(0) = qi + 1;
                                        cx.notify();
                                    }
                                })),
                        )),
                ),
        )
        .into_any_element()
    }

    fn render_composer(&mut self, s: &SessionState, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let pal = tokens::p(cx);
        let working = matches!(s.meta.status, SessionStatus::Working | SessionStatus::NeedsInput | SessionStatus::Starting);
        let ended = matches!(s.meta.status, SessionStatus::Ended | SessionStatus::Error(_));
        let compact = self.compact(s.meta.kind);
        let context = self.render_context(s, cx);
        let model_picker = self.render_model_picker(s, cx);
        let weak = cx.entity().downgrade();
        let agent = s.meta.agent;
        let mode = s.meta.permission_mode;
        // Only what the chat's model can run (Claude's auto mode needs a model with it).
        let modes = if s.models.is_empty() {
            permission_modes(agent, &self.store.read(cx).known_models(agent, s.meta.account.as_deref()), s.meta.model.as_deref())
        } else {
            s.permission_modes()
        };
        let attachments = self.attachments.clone();
        let focused = self.input.read(cx).focus_handle(cx).is_focused(window);
        let has_draft = !self.input.read(cx).value().trim().is_empty() || !attachments.is_empty() || !self.commit_refs.is_empty();
        let matches = self.slash_matches(cx);
        let sel = self.slash_sel.min(matches.len().saturating_sub(1));
        let queue = s.meta.queue.clone();
        let editing = self.editing.is_some();
        let steer = agent.supports_steering();
        if self.placeholder_state != Some((working, ended)) {
            self.placeholder_state = Some((working, ended));
            let text = match (working, steer) {
                (true, true) => "Steer… (↵ steer · Alt↵ send now · Ctrl⇧↵ queue · ⇧↵ newline)",
                (true, false) => "Queue… (↵ queue · Alt↵ send now · ⇧↵ newline)",
                _ if ended => "Reply to resume this chat… (↵ to send, ⇧↵ for a newline)",
                _ => "Reply… (↵ to send, ⇧↵ for a newline)",
            };
            self.input.update(cx, |i, cx| i.set_placeholder(text, window, cx));
        }

        // Messages waiting for the current turn to end.
        let queue_view = (!queue.is_empty()).then(|| {
            let mut col = v_flex().gap(sz(4.)).mb_2();
            for q in &queue {
                let qid = q.id.clone();
                let qid2 = q.id.clone();
                let text = q.text.clone();
                col = col.child(
                    h_flex()
                        .gap_2()
                        .px(sz(12.))
                        .py(sz(8.))
                        .items_center()
                        .rounded(sz(tokens::radius::LG))
                        .bg(pal.surface_hover)
                        .border_1()
                        .border_color(pal.border)
                        .child(icon("clock").size(sz(14.)).text_color(pal.text_faint))
                        .child(div().flex_1().min_w_0().truncate().text_size(sz(tokens::text::BASE)).text_color(pal.text_muted).child(q.text.clone()))
                        .child(
                            Button::new(ElementId::Name(format!("q-now-{qid}").into()))
                                .ghost()
                                .small()
                                .label("Send now")
                                .tooltip("Interrupt the agent and send this now")
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    let id = this.id;
                                    let qid = qid.clone();
                                    this.store.update(cx, |s, cx| {
                                        s.dispatch(AppCommand::Dequeue { id, queue_id: qid }, window, cx);
                                    });
                                    this.dispatch(SessionCommand::Prompt { text: text.clone(), attachments: vec![], delivery: Delivery::Interrupt }, window, cx);
                                })),
                        )
                        .child(
                            Button::new(ElementId::Name(format!("q-rm-{qid2}").into()))
                                .ghost()
                                .small()
                                .icon(icon("x"))
                                .tooltip("Remove from queue")
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    let id = this.id;
                                    let qid = qid2.clone();
                                    this.store.update(cx, |s, cx| {
                                        s.dispatch(AppCommand::Dequeue { id, queue_id: qid }, window, cx);
                                    });
                                })),
                        ),
                );
            }
            col
        });

        let slash_menu = (!matches.is_empty()).then(|| {
            let mut list = v_flex().p(sz(4.)).gap(sz(1.));
            for (i, c) in matches.iter().enumerate() {
                let active = i == sel;
                let cmd = c.clone();
                list = list.child(
                    h_flex()
                        .id(ElementId::Name(format!("slash-{}", c.name).into()))
                        .gap_3()
                        .px(sz(10.))
                        .py(sz(7.))
                        .rounded(sz(tokens::radius::MD))
                        .items_center()
                        .cursor_pointer()
                        .when(active, |d| d.bg(pal.surface_hover))
                        .hover(|d| d.bg(pal.surface_hover))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.pick_slash(&cmd, window, cx);
                            this.input.update(cx, |i, cx| i.focus(window, cx));
                        }))
                        .child(div().flex_none().text_size(sz(tokens::text::BASE)).font_family(tokens::FONT_MONO).text_color(pal.text).child(format!("/{}", c.name)))
                        .when_some(c.hint.clone(), |d, h| d.child(div().flex_none().text_size(sz(tokens::text::SM)).text_color(pal.text_faint).child(h)))
                        .when(c.skill, |d| d.child(skill_tag(&pal)))
                        .child(div().flex_1().min_w_0().truncate().text_size(sz(tokens::text::SM)).text_color(pal.text_muted).child(c.description.clone().unwrap_or_default())),
                );
            }
            div()
                .absolute()
                .bottom_full()
                .left_0()
                .right_0()
                .mb_2()
                .rounded(sz(tokens::radius::LG))
                .border_1()
                .border_color(pal.border_strong)
                .bg(pal.raised)
                .shadow(tokens::shadow_lg(&pal))
                .child(list)
                .child(
                    h_flex()
                        .px(sz(12.))
                        .py(sz(6.))
                        .gap_3()
                        .border_t_1()
                        .border_color(pal.border)
                        .text_size(sz(tokens::text::XS))
                        .text_color(pal.text_faint)
                        .child("↑↓ choose")
                        .child("Tab or Enter to insert")
                        .child("Esc to close"),
                )
        });

        let card = div()
            .relative()
            .w_full()
            .rounded(sz(tokens::radius::XL))
            .border_1()
            .border_color(if editing { pal.warning.opacity(0.6) } else if focused { pal.text_faint } else { pal.border_strong })
            .bg(pal.surface)
            .shadow(tokens::shadow_md(&pal))
            .on_drop(cx.listener(|this, paths: &ExternalPaths, _, cx| {
                this.attachments.extend(paths.paths().iter().cloned());
                cx.notify();
            }))
            // A commit dragged from the git graph becomes a reference.
            .drag_over::<CommitRef>({
                let brand = pal.brand;
                move |s, _, _, _| s.border_color(brand).bg(brand.opacity(0.05))
            })
            .on_drop(cx.listener(|this, r: &CommitRef, window, cx| {
                if !commit_ref::contains(&this.commit_refs, r) {
                    this.commit_refs.push(r.clone());
                }
                this.focus(window, cx);
                cx.notify();
            }))
            .when_some(slash_menu, |d, m| d.child(m))
            .when(!self.commit_refs.is_empty(), |d| {
                let mut row = commit_ref::row().px_3().pt(sz(10.));
                for (i, r) in self.commit_refs.iter().enumerate() {
                    row = row.child(
                        commit_ref::card(r, ElementId::Name(format!("compose-commit-{i}").into()), &pal).child(
                            div()
                                .id(ElementId::Name(format!("rm-commit-{i}").into()))
                                .flex_none()
                                .ml(sz(2.))
                                .size(sz(18.))
                                .flex()
                                .items_center()
                                .justify_center()
                                .rounded(sz(tokens::radius::SM))
                                .cursor_pointer()
                                .text_color(pal.text_faint)
                                .hover(move |d| d.bg(pal.surface).text_color(pal.text))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    if i < this.commit_refs.len() {
                                        this.commit_refs.remove(i);
                                    }
                                    cx.notify();
                                }))
                                .child(icon("x").size(sz(12.))),
                        ),
                    );
                }
                d.child(row)
            })
            .when(editing, |d| {
                d.child(
                    h_flex()
                        .px(sz(14.))
                        .pt(sz(10.))
                        .gap_2()
                        .items_center()
                        .text_size(sz(tokens::text::SM))
                        .text_color(pal.warning)
                        .child(icon("pencil").size(sz(13.)))
                        .child(div().flex_1().child("Editing — the chat and any file changes rewind to this message, then it's sent again"))
                        .child(
                            Button::new("cancel-edit")
                                .ghost()
                                .small()
                                .label("Cancel")
                                .on_click(cx.listener(|this, _, window, cx| this.cancel_edit(window, cx))),
                        ),
                )
            })
            .when(!attachments.is_empty(), |d| {
                d.child(h_flex().px_3().pt_2().gap_1().flex_wrap().children(attachments.iter().enumerate().map(|(i, p)| {
                    h_flex()
                        .gap_1()
                        .items_center()
                        .child(if is_image(p) { image_view(p, format!("compose-{i}"), 72., 56., cx).into_any_element() } else { file_chip(p, cx).into_any_element() })
                        .child(
                            Button::new(ElementId::Name(format!("rm-att-{i}").into()))
                                .ghost()
                                .small()
                                .icon(icon("x"))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    if i < this.attachments.len() {
                                        this.attachments.remove(i);
                                    }
                                    cx.notify();
                                })),
                        )
                })))
            })
            .child(div().px(sz(16.)).pt(sz(12.)).pb_1().text_size(sz(tokens::text::READ)).child(Textarea::new(&self.input).appearance(false)))
            .child(
                h_flex()
                    .px(sz(8.))
                    .pb(sz(8.))
                    .gap_1()
                    .items_end()
                    .child(
                        // Controls wrap when the composer is narrow; the primary button stays put.
                        h_flex()
                            .flex_1()
                            .min_w_0()
                            .min_h(sz(34.))
                            .flex_wrap()
                            .gap_1()
                            .items_center()
                            .child(
                                Button::new("attach")
                                    .ghost()
                                    .icon(icon("paperclip"))
                                    .tooltip("Attach files or images (drop or paste them too)")
                                    .on_click(cx.listener(|this, _, window, cx| this.attach(window, cx))),
                            )
                            // Offered once there's something to write on: the full-screen editor.
                            .when(self.editor_allowed && !self.input.read(cx).value().trim().is_empty(), |d| {
                                d.child(appear(
                                    "chat-editor-in",
                                    Button::new("chat-editor")
                                        .ghost()
                                        .icon(icon("maximize-2"))
                                        .when(!compact, |b| b.label("Editor"))
                                        .tooltip(format!("Write it in the full-screen Markdown editor  ({EDITOR_KEYS})"))
                                        .on_click(cx.listener(|this, _, window, cx| this.open_editor(window, cx))),
                                ))
                            })
                            .child(mode_menu("chat-mode", agent, modes, mode, Some(mode_tip(agent, mode)), weak, |this: &mut ChatView, m, window, cx| {
                                this.dispatch(SessionCommand::SetMode { mode: m }, window, cx);
                            }))
                            .child(
                                // One group, so a narrow composer wraps it whole and keeps it right.
                                h_flex()
                                    .ml_auto()
                                    .gap_1()
                                    .items_center()
                                    .children(context)
                                    .children(model_picker)
                                    .when(working && has_draft && !editing, |d| {
                                        d.when(steer, |d| {
                                            d.child(
                                                Button::new("queue")
                                                    .ghost()
                                                    .icon(icon("list-plus"))
                                                    .when(!compact, |b| b.label("Queue"))
                                                    .tooltip("Send when the agent finishes this turn  (Ctrl+Shift+Enter)")
                                                    .on_click(cx.listener(|this, _, window, cx| this.send(Delivery::Normal, window, cx))),
                                            )
                                        })
                                        .child(
                                            Button::new("send-now")
                                                .ghost()
                                                .icon(icon("zap"))
                                                .when(!compact, |b| b.label("Send now"))
                                                .tooltip("Stop the current turn and send this immediately  (Alt+Enter)")
                                                .on_click(cx.listener(|this, _, window, cx| this.send(Delivery::Interrupt, window, cx))),
                                        )
                                    })
                                    // With something typed, the primary button sends it, so Stop steps aside.
                                    .when(working && (has_draft || editing), |d| {
                                        d.child(
                                            Button::new("stop")
                                                .ghost()
                                                .icon(icon("square"))
                                                .tooltip("Stop the agent")
                                                .on_click(cx.listener(|this, _, window, cx| this.dispatch(SessionCommand::Cancel, window, cx))),
                                        )
                                    }),
                            ),
                    )
                    .child(if working && !has_draft && !editing {
                        primary_button("stop-turn", true, &pal)
                            .tooltip(|window, cx| Tooltip::new("Stop the agent").build(window, cx))
                            .on_click(cx.listener(|this, ev: &ClickEvent, window, cx| {
                                // The second click of a double-click on Send must not stop the turn
                                // the first one started.
                                if ev.click_count() < 2 {
                                    this.dispatch(SessionCommand::Cancel, window, cx);
                                }
                            }))
                            .child(div().size(sz(11.)).rounded(sz(2.5)).bg(pal.bg))
                    } else {
                        primary_button("send", has_draft, &pal)
                            .tooltip(move |window, cx| {
                                let tip = match (working && !editing, steer) {
                                    (true, true) => "Steer — the agent reads it at its next step  (Enter)",
                                    (true, false) => "Queue — sends when the agent finishes  (Enter)",
                                    _ => "Send  (Enter)",
                                };
                                Tooltip::new(tip).build(window, cx)
                            })
                            .on_click(cx.listener(|this, _, window, cx| {
                                let delivery = this.enter_delivery(cx);
                                this.send(delivery, window, cx)
                            }))
                            .child(icon(if working && !editing { if steer { "corner-down-right" } else { "list-plus" } } else { "arrow-up" }).size(sz(17.)))
                    }),
            );

        v_flex().w_full().when_some(queue_view, |d, q| d.child(q)).child(card)
    }
}

impl Render for ChatView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if let Some(editor) = self.editor() {
            return div().size_full().child(editor).into_any_element();
        }
        // Only the recent tail is built each frame: a long agent run has thousands of entries and
        // laying all of them out (and cloning them) on every streamed token made the app crawl.
        let (s, hidden) = {
            let Some(full) = self.store.read(cx).session(self.id) else {
                return div().size_full().child(empty_state("message-square", "Chat not found", "It may have been deleted.", cx)).into_any_element();
            };
            // New entries land at the end; stop at the first one already seen. A batch larger
            // than a turn produces at once is a transcript loading, and shows as it is.
            let now = Instant::now();
            let fresh: Vec<EntryId> = full.entries.iter().rev().take_while(|e| !self.known.contains(e.id())).map(|e| e.id().to_string()).collect();
            let animate = fresh.len() <= 8;
            for id in fresh {
                if animate {
                    self.arrived.insert(id.clone(), now);
                }
                self.known.insert(id);
            }
            self.arrived.retain(|_, at| now.duration_since(*at) < ENTRY_IN);
            let total = full.entries.len();
            let mut start = total.saturating_sub(self.shown);
            // A question or permission waiting on you is never tucked away.
            if let Some(p) = full.entries.iter().position(Entry::is_pending_input) {
                start = start.min(p);
            }
            let s = SessionState {
                meta: full.meta.clone(),
                entries: full.entries[start..].to_vec(),
                models: full.models.clone(),
                modes: full.modes.clone(),
                commands: full.commands.clone(),
            };
            (s, start)
        };
        // Every pending question gets its own free-text answer, however the entry arrived.
        for e in &s.entries {
            if let Entry::Question(q) = e
                && q.answers.is_none()
            {
                for i in 0..q.questions.len() {
                    self.other_inputs.entry((q.id.clone(), i)).or_insert_with(|| cx.new(|cx| InputState::new(window, cx).placeholder(OTHER_HINT)));
                }
            }
        }
        let theme = cx.theme().clone();
        let live = s.meta.status.is_live();
        let header = self.render_header(&s, cx);
        let mut transcript = v_flex().gap_4().w_full().max_w(sz(860.)).mx_auto().px_6().py_6();
        // Another computer's chats come a page at a time.
        let (loading, has_earlier, loading_earlier) = {
            let st = self.store.read(cx);
            (st.loading(self.id), st.has_earlier(self.id), st.loading_earlier(self.id))
        };
        if loading && s.entries.is_empty() {
            transcript = transcript.child(
                v_flex().items_center().pt(sz(80.)).gap_3().child(Spinner::new()).child(div().text_sm().text_color(theme.muted_foreground).child("Loading the chat…")),
            );
        } else if s.entries.is_empty() {
            transcript = transcript.child(
                v_flex().items_center().pt(sz(80.)).child(match s.meta.status {
                    SessionStatus::Starting => v_flex()
                        .items_center()
                        .gap_3()
                        .child(Spinner::new())
                        .child(div().text_sm().text_color(theme.muted_foreground).child(if s.meta.worktree.as_ref().is_some_and(|w| w.creating) {
                            "Creating worktree…".to_string()
                        } else {
                            format!("Starting {}…", s.meta.agent.display_name())
                        }))
                        .into_any_element(),
                    SessionStatus::Error(ref e) => empty_state("circle-x", "The agent couldn't start", e.clone(), cx).into_any_element(),
                    _ if s.meta.is_subagent() => empty_state("network", "Subagent starting", "Its steps will appear here as it works.", cx).into_any_element(),
                    _ => empty_state(
                        if s.meta.kind == SessionKind::Design { "palette" } else { "message-square" },
                        "Say hello",
                        format!("{} is ready in {}", s.meta.agent.display_name(), s.meta.project_name()),
                        cx,
                    )
                    .into_any_element(),
                }),
            );
        }
        // An edit under review is shown by its review card alone.
        let under_review: HashSet<&str> = s
            .entries
            .iter()
            .filter_map(|e| match e {
                Entry::Permission(p) if p.resolved.is_none() && p.kind == ToolKind::Edit && !p.diffs.is_empty() => p.tool_call_id.as_deref(),
                _ => None,
            })
            .collect();
        let settings = self.store.read(cx).hub.settings();
        let (show_thinking, chat_detail) = (settings.show_thinking, settings.chat_detail);
        if hidden == 0 && has_earlier {
            let id = self.id;
            transcript = transcript.child(
                h_flex().w_full().justify_center().child(
                    Button::new("load-earlier")
                        .small()
                        .ghost()
                        .icon(icon("chevrons-up"))
                        .label(if loading_earlier { "Loading earlier steps…" } else { "Load earlier steps" })
                        .disabled(loading_earlier)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.store.update(cx, |s, _| s.load_earlier(id));
                            // What arrives goes above what is built: let it all show.
                            this.shown += EARLIER_STEP;
                            cx.notify();
                        })),
                ),
            );
        }
        if hidden > 0 {
            let step = hidden.min(EARLIER_STEP);
            transcript = transcript.child(
                h_flex().w_full().justify_center().child(
                    Button::new("show-earlier")
                        .small()
                        .ghost()
                        .icon(icon("chevrons-up"))
                        .label(format!("Show {step} earlier of {hidden} hidden steps"))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.shown += EARLIER_STEP;
                            cx.notify();
                        })),
                ),
            );
        }
        let shown = |e: &Entry| !matches!(e, Entry::Tool(t) if under_review.contains(t.id.as_str())) && (show_thinking || !matches!(e, Entry::Thinking { .. }));
        let folds = match chat_detail {
            ChatDetail::Compact => fold_steps(&s.entries),
            ChatDetail::Full => (0..s.entries.len()).map(Fold::Entry).collect(),
        };
        for f in folds {
            match f {
                Fold::Entry(i) => {
                    let e = &s.entries[i];
                    if shown(e) {
                        let el = self.render_entry(e, live, cx);
                        transcript = transcript.child(self.arriving(e.id(), el, window, cx));
                    }
                }
                Fold::Steps(steps) => {
                    let members = &s.entries[steps.entries.clone()];
                    let open = self.expanded.contains(&steps.id);
                    let mut group = v_flex().gap_2().child(self.render_steps(&steps, members, open, cx));
                    if open {
                        let mut list = v_flex().gap_2().ml(sz(6.)).pl(sz(12.)).border_l_1().border_color(tokens::p(cx).border);
                        for e in members.iter().filter(|e| shown(e)) {
                            list = list.child(self.render_entry(e, live, cx));
                        }
                        group = group.child(list);
                    }
                    let el = group.into_any_element();
                    transcript = transcript.child(self.arriving(&steps.id, el, window, cx));
                }
            }
        }
        if s.meta.status == SessionStatus::Working {
            let streaming_text = s.entries.last().is_some_and(|e| matches!(e, Entry::Assistant { streaming: true, .. }));
            if !streaming_text {
                transcript = transcript.child(
                    h_flex()
                        .gap_2()
                        .items_center()
                        .child(working_dots("working", tokens::p(cx).brand))
                        .child(shimmer_text("Working…", "working-shimmer", cx)),
                );
            }
        }
        let pending_question = s.entries.iter().find_map(|e| match e {
            Entry::Question(q) if q.answers.is_none() => Some(q.clone()),
            _ => None,
        });
        let composer = if let Some(q) = pending_question.filter(|_| !s.meta.is_subagent()) {
            self.render_question_dock(&q, cx)
        } else if s.meta.is_subagent() {
            self.render_subagent_footer(&s, cx)
        } else {
            self.render_composer(&s, window, cx).into_any_element()
        };
        let strip = self.render_subagent_strip(cx);
        let parent_crumb = s.meta.parent.and_then(|p| self.store.read(cx).session(p).map(|ps| (p, ps.meta.title.clone())));

        let transcript_area: AnyElement = match self.agent_map.clone().filter(|_| self.agents_open) {
            Some(map) => div().flex_1().min_h_0().child(map).into_any_element(),
            None => v_flex()
                .flex_1()
                .min_h_0()
                .child(
                    div()
                        .id("transcript")
                        .flex_1()
                        .min_h_0()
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
                        .child(transcript),
                )
                .when(!self.follow, |d| {
                d.child(
                    div().relative().child(
                        div().absolute().bottom(sz(8.)).left_0().right_0().flex().justify_center().child(
                            Button::new("jump-bottom")
                                .small()
                                .outline()
                                .icon(icon("arrow-down"))
                                .label("Latest")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.follow = true;
                                    this.scroll.scroll_to_bottom();
                                    cx.notify();
                                })),
                        ),
                    ),
                )
            })
                .into_any_element(),
        };

        let chat_column = v_flex()
            .size_full()
            .min_w_0()
            .when_some(parent_crumb, |d, (pid, ptitle)| {
                let pal = tokens::p(cx);
                d.child(
                    h_flex()
                        .id("parent-crumb")
                        .px_4()
                        .py(sz(6.))
                        .gap(sz(6.))
                        .items_center()
                        .bg(pal.brand_soft)
                        .border_b_1()
                        .border_color(pal.border)
                        .text_size(sz(tokens::text::XS))
                        .text_color(pal.text_muted)
                        .cursor_pointer()
                        .hover(|d| d.text_color(pal.text))
                        .on_click(cx.listener(move |_, _, _, cx| cx.emit(ChatEvent::Open(pid))))
                        .child(icon("arrow-up-left").size(sz(12.)).text_color(pal.brand))
                        .child("Subagent of")
                        .child(div().font_weight(FontWeight::MEDIUM).text_color(pal.text).truncate().child(ptitle)),
                )
            })
            .child(header)
            .when_some(strip, |d, strip| d.child(strip))
            .child(transcript_area)
            .child(div().w_full().max_w(sz(860.)).mx_auto().px_6().pb_4().child(composer))
            .children(self.menu.element(window));

        let _ = window;
        // The terminal docks around the chat; the Changes panel stays on the right of both.
        let content = match self.terminal.clone().filter(|_| self.terminal_open) {
            Some(t) => docked(&format!("chat-terminal-{}", self.id), chat_column.into_any_element(), t.into_any_element(), window),
            None => chat_column.into_any_element(),
        };
        if let Some(graph) = self.graph.clone().filter(|_| self.graph_open) {
            return if self.graph_full {
                div().size_full().child(graph).into_any_element()
            } else {
                h_flex()
                    .size_full()
                    .child(div().flex_1().min_w(sz(360.)).h_full().child(content))
                    .child(div().w(relative(0.55)).min_w(sz(420.)).h_full().flex_none().border_l_1().border_color(theme.border).child(graph))
                    .into_any_element()
            };
        }
        if let Some(panel) = self.artifact.clone().filter(|_| self.artifact_open) {
            return h_flex()
                .size_full()
                .child(div().flex_1().min_w(sz(360.)).h_full().child(content))
                .child(div().w(relative(0.52)).min_w(sz(380.)).h_full().flex_none().border_l_1().border_color(theme.border).child(panel))
                .into_any_element();
        }
        match self.changes.clone().filter(|_| self.changes_open && s.meta.kind == SessionKind::Chat) {
            Some(panel) => h_flex()
                .size_full()
                .child(div().flex_1().min_w(sz(360.)).h_full().child(content))
                .child(div().w(relative(0.52)).min_w(sz(380.)).h_full().flex_none().border_l_1().border_color(theme.border).child(panel))
                .into_any_element(),
            None => content,
        }
    }
}

/// The composer's square button: send, or stop the running turn.
fn primary_button(id: &'static str, enabled: bool, pal: &tokens::Palette) -> Stateful<Div> {
    div()
        .id(id)
        .flex_none()
        .size(sz(34.))
        .flex()
        .items_center()
        .justify_center()
        .rounded(sz(tokens::radius::LG))
        .bg(if enabled { pal.text } else { pal.surface_hover })
        .text_color(if enabled { pal.bg } else { pal.text_faint })
        .cursor_pointer()
        .when(enabled, |d| d.hover(|d| d.opacity(0.85)))
}

/// When a running turn began, going by the last message sent into it.
fn turn_started(s: &SessionState) -> Option<Instant> {
    if !matches!(s.meta.status, SessionStatus::Working | SessionStatus::NeedsInput) {
        return None;
    }
    let sent = s.entries.iter().rev().find_map(|e| match e {
        Entry::User { at, .. } => Some(*at),
        _ => None,
    });
    let ago = sent.and_then(|at| (chrono::Utc::now() - at).to_std().ok()).unwrap_or_default();
    Some(Instant::now().checked_sub(ago).unwrap_or_else(Instant::now))
}

fn shimmer_text(text: &'static str, id: impl Into<ElementId>, cx: &App) -> impl IntoElement {
    div()
        .text_sm()
        .text_color(cx.theme().muted_foreground)
        .child(text)
        .with_animation(id, Animation::new(Duration::from_millis(1600)).repeat().with_easing(pulsating_between(0.45, 1.0)), |d, t| d.opacity(t))
}

pub(super) fn file_chip(path: &std::path::Path, cx: &App) -> impl IntoElement + use<> {
    let theme = cx.theme();
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let image = mime_for(path).is_some_and(|m| m.starts_with("image/"));
    h_flex()
        .gap_1()
        .px_2()
        .py(sz(3.))
        .rounded(sz(6.))
        .border_1()
        .border_color(theme.border)
        .text_xs()
        .items_center()
        .child(icon(if image { "image" } else { "file" }).size(sz(12.)).text_color(theme.muted_foreground))
        .child(name)
}

pub(super) fn is_image(p: &std::path::Path) -> bool {
    mime_for(p).is_some_and(|m| m.starts_with("image/"))
}

/// A tool call's right-click menu: what it ran on, what it printed, and opening it.
fn tool_menu(menu: gpui_kit::component::menu::PopupMenu, t: &ToolCall, open: bool, has_body: bool, me: WeakEntity<ChatView>) -> gpui_kit::component::menu::PopupMenu {
    let mut menu = menu;
    if has_body {
        let key = t.id.clone();
        menu = menu.item(PopupMenuItem::new(if open { "Collapse" } else { "Expand" }).icon(icon(if open { "chevrons-down-up" } else { "chevrons-up-down" })).on_click(move |_, _, cx| {
            me.update(cx, |this, cx| {
                if !this.expanded.remove(&key) {
                    this.expanded.insert(key.clone());
                }
                cx.notify();
            })
            .ok();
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
            menu = menu.item(PopupMenuItem::new("Open address").icon(icon("external-link")).on_click(move |_, _, cx| cx.open_url(&url)));
        }
        menu = menu.item(PopupMenuItem::new(what).icon(icon("copy")).on_click(move |_, window, cx| menus::copy_text(input.clone(), window, cx)));
    }
    if let Some(out) = t.output.clone().filter(|o| !o.trim().is_empty()) {
        menu = menu.item(PopupMenuItem::new("Copy output").icon(icon("clipboard-copy")).on_click(move |_, window, cx| menus::copy_text(out.clone(), window, cx)));
    }
    let mut paths: Vec<&std::path::Path> = vec![];
    for d in &t.diffs {
        if !paths.contains(&d.path.as_path()) {
            paths.push(&d.path);
        }
    }
    let diff: String = paths.iter().map(|p| unified_patch(&p.display().to_string(), &t.diffs.iter().filter(|d| d.path == *p).collect::<Vec<_>>())).collect();
    if !diff.trim().is_empty() {
        menu = menu.item(PopupMenuItem::new("Copy diff").icon(icon("file-diff")).on_click(move |_, window, cx| menus::copy_text(diff.clone(), window, cx)));
    }
    menu
}

/// A rounded, clickable image preview that fits within `max_w` × `max_h`; click opens it in
/// Mothr's image viewer.
pub(super) fn image_view(path: &std::path::Path, id: String, max_w: f32, max_h: f32, cx: &App) -> impl IntoElement + use<> {
    let theme = cx.theme();
    let open = path.to_path_buf();
    let menu = path.to_path_buf();
    div()
        .id(ElementId::Name(id.into()))
        .rounded(sz(tokens::radius::MD))
        .border_1()
        .border_color(theme.border)
        .overflow_hidden()
        .cursor_pointer()
        .on_click(move |_, window, cx| window.dispatch_action(Box::new(super::lightbox::ViewImage { path: open.clone() }), cx))
        .child(if crate::repo::is_fetching(path) {
            div().p_2().text_xs().text_color(theme.muted_foreground).child("Loading image…").into_any_element()
        } else {
            img(path.to_path_buf())
                .max_w(sz(max_w))
                .max_h(sz(max_h))
                .object_fit(ObjectFit::Contain)
                .with_fallback({
                    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                    move || div().p_2().text_xs().child(format!("Can't preview {name}")).into_any_element()
                })
                .into_any_element()
        })
        .context_menu(move |m, _, _| menus::image_items(m, &menu, true))
}

pub(super) fn mime_for(p: &std::path::Path) -> Option<String> {
    let ext = p.extension()?.to_str()?.to_ascii_lowercase();
    Some(
        match ext.as_str() {
            "png" => "image/png",
            "jpg" | "jpeg" => "image/jpeg",
            "gif" => "image/gif",
            "webp" => "image/webp",
            "pdf" => "application/pdf",
            _ => "text/plain",
        }
        .into(),
    )
}

#[allow(dead_code)]
fn _n(window: &mut Window, cx: &mut App) {
    window.push_notification(Notification::info(""), cx);
}

/// Markdown with every single newline kept as a line break, the way chat apps show it. Markdown
/// itself folds a newline inside a paragraph into a space, which turns a list of short lines into
/// one long line. Code fences keep their text as it is. Only the text before a newline decides
/// whether it gets the break (two spaces), so a reply that is still streaming only grows at its end.
fn soft_breaks(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + text.len() / 16);
    let mut fenced = false;
    let mut rest = text;
    while let Some(end) = rest.find('\n') {
        let line = rest[..end].strip_suffix('\r').unwrap_or(&rest[..end]);
        let marker = line.trim_start().starts_with("```") || line.trim_start().starts_with("~~~");
        if marker {
            fenced = !fenced;
        }
        out.push_str(line);
        if !fenced && !marker && !line.trim().is_empty() && !line.ends_with("  ") {
            out.push_str("  ");
        }
        out.push('\n');
        rest = &rest[end + 1..];
    }
    out.push_str(rest);
    out
}

/// Markdown styling for agent replies: comfortable rhythm and framed code blocks.
pub(super) fn markdown_style(cx: &App) -> gpui_kit::component::text::TextViewStyle {
    let pal = tokens::p(cx);
    // The top padding leaves room for the language label and the copy button.
    let code = StyleRefinement::default()
        .bg(pal.code_bg)
        .border_color(pal.border)
        .rounded(sz(tokens::radius::MD))
        .pt(sz(28.));
    gpui_kit::component::text::TextViewStyle {
        paragraph_gap: rems(0.8),
        highlight_theme: cx.theme().highlight_theme.clone(),
        code_block: code,
        ..Default::default()
    }
}

/// How long a copy button shows its check.
const COPIED_FOR: Duration = Duration::from_millis(1500);

/// The corner of a fenced code block: its language, and a copy button that appears while the
/// message is hovered (`group`) and turns into a check for a moment once it has copied the code,
/// without the fence.
fn code_block_actions(group: SharedString) -> impl Fn(&gpui_kit::base::text::CodeBlock, &mut Window, &mut App) -> Div + Send + Sync + 'static {
    move |block, window, cx| {
        let pal = tokens::p(cx);
        let code = block.code();
        let key = format!("copy-code-{group}-{}", block.span.map_or(0, |s| s.start));
        let copied = window.use_keyed_state(ElementId::Name(key.clone().into()), cx, |_, _| false);
        let done = *copied.read(cx);
        let button = div()
            .id(ElementId::Name(key.clone().into()))
            .size(sz(24.))
            .flex()
            .items_center()
            .justify_center()
            .rounded(sz(tokens::radius::SM))
            .cursor_pointer()
            .tooltip(move |window, cx| Tooltip::new(if done { "Copied" } else { "Copy code" }).build(window, cx))
            .on_click(move |_, window, cx| {
                cx.write_to_clipboard(ClipboardItem::new_string(code.to_string()));
                copied.update(cx, |c, cx| {
                    *c = true;
                    cx.notify();
                });
                let copied = copied.clone();
                window
                    .spawn(cx, async move |cx| {
                        cx.background_executor().timer(COPIED_FOR).await;
                        copied.update(cx, |c, cx| {
                            *c = false;
                            cx.notify();
                        });
                    })
                    .detach();
            });
        let button = if done {
            button.child(
                div()
                    .child(icon("check").size(sz(14.)).text_color(pal.success))
                    .with_animation(
                        ElementId::Name(format!("{key}-in").into()),
                        Animation::new(tokens::motion::FAST).with_easing(ease_out_quint()),
                        |d, t| d.opacity(t),
                    ),
            )
        } else {
            button
                .text_color(pal.text_faint)
                .hover(move |d| d.bg(pal.surface_hover).text_color(pal.text))
                .invisible()
                .group_hover(group.clone(), |d| d.visible())
                .child(icon("copy").size(sz(14.)))
        };
        // Out of flow, so the library's own backing for this corner collapses to nothing and
        // the block's background shows through.
        h_flex()
            .absolute()
            .top_0()
            .right_0()
            .gap(sz(4.))
            .items_center()
            .children(block.lang().filter(|l| !l.is_empty()).map(|lang| {
                div().font_family(tokens::FONT_UI).text_size(sz(tokens::text::XS)).text_color(pal.text_faint).child(lang)
            }))
            .child(button)
    }
}

/// Small icon button shown under a message on hover.
fn msg_action(id: ElementId, icon_name: &'static str, tip: &'static str, pal: &tokens::Palette) -> Stateful<Div> {
    let pal = *pal;
    div()
        .id(id)
        .size(sz(28.))
        .flex()
        .items_center()
        .justify_center()
        .rounded(sz(tokens::radius::MD))
        .text_color(pal.text_faint)
        .cursor_pointer()
        .hover(move |d| d.bg(pal.surface_hover).text_color(pal.text))
        .tooltip(move |window, cx| Tooltip::new(tip).build(window, cx))
        .child(icon(icon_name).size(sz(15.)))
}

#[cfg(test)]
mod tests {
    use super::{HeaderFit, header_fit, soft_breaks};

    #[test]
    fn a_single_newline_becomes_a_line_break() {
        assert_eq!(soft_breaks("1\n2\n3"), "1  \n2  \n3");
        assert_eq!(soft_breaks("one\n\ntwo"), "one  \n\ntwo");
    }

    #[test]
    fn code_fences_keep_their_text() {
        let text = "intro\n```py\nx = 1\ny = 2\n```\nafter\nlast";
        assert_eq!(soft_breaks(text), "intro  \n```py\nx = 1\ny = 2\n```\nafter  \nlast");
    }

    #[test]
    fn a_growing_reply_only_grows_at_its_end() {
        let full = "a\nb\n```\nc\n```\nd\n";
        let whole = soft_breaks(full);
        for end in 0..=full.len() {
            let head = soft_breaks(&full[..end]);
            assert!(whole.starts_with(&head), "cut at {end}: {head:?} vs {whole:?}");
        }
    }

    #[test]
    fn breaks_are_not_added_twice() {
        assert_eq!(soft_breaks("a  \nb\r\nc"), "a  \nb  \nc");
    }

    #[test]
    fn the_header_gives_up_tools_before_the_title() {
        // A repo chat in a pane: close, changes, graph, pull request, Actions, terminal, phone.
        let fit = |room| header_fit(room, false, 6, true, true);
        assert_eq!(fit(0.), HeaderFit::Wide, "unmeasured");
        assert_eq!(fit(900.), HeaderFit::Wide);
        assert_eq!(fit(500.), HeaderFit::Narrow);
        assert_eq!(fit(260.), HeaderFit::Tight);
        // A chat with nothing but its menu needs far less.
        assert_eq!(header_fit(400., false, 0, false, false), HeaderFit::Wide);
        // The timer widens the state, so it tips over sooner.
        let edge = (300..700).map(|r| r as f32).find(|r| header_fit(*r, false, 6, true, true) == HeaderFit::Wide).unwrap();
        assert_ne!(header_fit(edge, true, 6, true, true), HeaderFit::Wide);
    }
}
