//! A single agent conversation: header, transcript, composer and the Changes panel.

use super::agent_map::{AgentMap, AgentMapEvent};
use super::artifact::{ArtifactEvent, ArtifactPanel};
use super::changes::{ChangesEvent, ChangesPanel};
use super::commit_ref::CommitRef;
use super::diff::stat_label;
use super::git_graph::{GitGraph, GitGraphEvent};
use super::host;
use super::kit::*;
use super::panes::Panes;
use super::prompt_editor::{EditorInfo, PromptEditor, PromptEditorEvent};
use super::terminal::{TerminalEvent, TerminalView, docked};
use super::theme::edit_appearance;
use super::tokens::{self, sz};
use crate::store::{Store, StoreEvent};
use gpui_kit::component::{
    ActiveTheme as _, Selectable as _, Sizable as _,
    button::{Button, ButtonVariants as _},
    h_flex,
    menu::{DropdownMenu as _, PopupMenuItem},
    tooltip::Tooltip,
    v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use mothr_core::*;
use mothr_ui::files::{FilesEvent, FilesPanel};
use mothr_ui::composer::{Composer, ComposerEvent, context_gauge, model_picker};
use mothr_ui::message::turn_started;
use mothr_ui::question::QuestionDock;
use mothr_ui::transcript::{Transcript, TranscriptEvent};
use std::cell::Cell;
use std::collections::HashSet;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::Instant;

mod commands;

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

/// Design units the chat header's fixed parts take (padding, avatar, gaps), the width its title
/// keeps beside the full toolbar, the narrowest it gets on a row of its own, and the state pill.
const HEADER_FIXED: f32 = 32. + 34. + 12.;
const HEADER_TITLE: f32 = 130.;
const HEADER_TITLE_MIN: f32 = 100.;
const HEADER_STATUS: f32 = 96.;
/// A toolbar button (the files button's count takes little more), and the changes button's extra
/// room for its "+12 -3" count.
const HEADER_TOOL: f32 = 32.;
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
    transcript: Entity<Transcript>,
    composer: Entity<Composer>,
    /// Takes the composer's place while the agent waits for an answer.
    question: Entity<QuestionDock>,
    /// When the running turn began; it keeps counting while the agent waits on the user.
    working_since: Option<Instant>,
    /// Created the first time the Changes panel opens.
    changes: Option<Entity<ChangesPanel>>,
    changes_open: bool,
    /// What the agent made, beside the chat: created when the first artifact shows.
    artifact: Option<Entity<ArtifactPanel>>,
    artifact_open: bool,
    /// Everything the chat made, as a list, while it is open.
    files: Option<(Entity<FilesPanel>, Subscription)>,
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
    /// Totals for the header button, recomputed when the session's edits change.
    change_summary: (u64, ChangeSummary),
    _subs: Vec<Subscription>,
}

/// The chat header's tools, before the header decides which row they go on.
struct ChatTools {
    /// Closes this pane, when the chat is one.
    close: Option<AnyElement>,
    /// Changes, files, git graph, pull request, Actions, terminal, Remote Control.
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

/// Keep how much of a chat the panel beside it takes, for every chat; `None` is the usual width.
fn set_side_share(store: &Entity<Store>, share: Option<f32>, cx: &mut App) {
    edit_appearance(store, |a| a.side_panel = share, cx);
}

/// The hairline island the tools sit in.
fn tool_island(pal: &tokens::Palette) -> Div {
    h_flex().flex_none().p(sz(2.)).gap(sz(2.)).items_center().rounded(sz(tokens::radius::MD + 2.)).border_1().border_color(pal.border).bg(pal.surface_hover.opacity(0.35))
}

impl ChatView {
    pub fn new(id: SessionId, store: Entity<Store>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let host = host::host(&store);
        let transcript = cx.new(|cx| Transcript::new(id, host.clone(), cx).with_changes_panel());
        let composer = cx.new(|cx| Composer::new(id, host.clone(), window, cx));
        let question = cx.new(|_| QuestionDock::new(id, host));
        let subs = vec![
            cx.subscribe_in(&transcript, window, |this, _, ev: &TranscriptEvent, window, cx| match ev {
                TranscriptEvent::OpenChat(id) => cx.emit(ChatEvent::Open(*id)),
                TranscriptEvent::OpenArtifact(entry) => this.show_artifact(this.id, entry.clone(), window, cx),
                TranscriptEvent::OpenChanges => this.set_changes_open(true, cx),
                TranscriptEvent::Edit { entry, text } => this.composer.update(cx, |c, cx| c.start_edit(entry.clone(), text.clone(), window, cx)),
                TranscriptEvent::Quote(text) => this.composer.update(cx, |c, cx| c.quote(text, window, cx)),
            }),
            cx.subscribe_in(&composer, window, |this, composer, ev: &ComposerEvent, window, cx| match ev {
                ComposerEvent::Sent => this.transcript.update(cx, |t, cx| {
                    t.set_editing(None, cx);
                    t.scroll_to_end(cx);
                }),
                ComposerEvent::Editing => {
                    let editing = composer.read(cx).editing().cloned();
                    this.transcript.update(cx, |t, cx| t.set_editing(editing, cx));
                }
                ComposerEvent::Attach => this.pick_files(cx),
                ComposerEvent::OpenEditor => this.open_editor(window, cx),
            }),
            cx.subscribe_in(&store, window, move |this, _, ev: &StoreEvent, window, cx| {
                if let StoreEvent::Session(sid, e) = ev {
                    if *sid != this.id {
                        return;
                    }
                    if let SessionEvent::Upsert { entry: Entry::Artifact { id, .. } } = e
                        && this.artifacts_seen.insert(id.clone())
                    {
                        // A new artifact opens the panel once; closing it keeps it closed. In a
                        // design chat the design's own pane shows the pages it links.
                        if this.store.read(cx).session(this.id).is_some_and(|s| s.meta.kind != SessionKind::Design) {
                            this.open_artifact(this.id, id.clone(), window, cx);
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
                    this.transcript.update(cx, |t, cx| t.changed(cx));
                    this.push_info(cx);
                    cx.notify();
                }
            }),
        ];
        let mut this = Self {
            id,
            store,
            transcript,
            composer,
            question,
            working_since: None,
            changes: None,
            changes_open: false,
            artifact: None,
            artifact_open: false,
            files: None,
            artifacts_seen: HashSet::new(),
            graph: None,
            graph_open: false,
            graph_full: false,
            pane: false,
            header_width: Rc::new(Cell::new(0.)),
            agent_map: None,
            agents_open: false,
            terminal: None,
            terminal_open: false,
            editor: None,
            change_summary: (0, ChangeSummary::default()),
            _subs: subs,
        };
        // The header counts the chat's files.
        this.store.update(cx, |s, cx| s.load_files(id, cx));
        // A chat opened mid-turn counts from the message that started it.
        this.working_since = this.store.read(cx).session(id).and_then(turn_started);
        if let Some(s) = this.store.read(cx).session(id) {
            this.artifacts_seen = s.entries.iter().filter(|e| matches!(e, Entry::Artifact { .. })).map(|e| e.id().to_string()).collect();
        }
        this
    }

    pub fn focus(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.composer.update(cx, |c, cx| c.focus(window, cx));
    }

    /// Whether the composer (or anything in the chat's input) has the keyboard.
    pub fn has_focus(&self, window: &Window, cx: &App) -> bool {
        self.composer.read(cx).has_focus(window, cx)
    }

    /// The full-screen editor, while it's open.
    pub fn editor(&self) -> Option<Entity<PromptEditor>> {
        self.editor.as_ref().map(|(e, _)| e.clone())
    }

    /// Turn the full-screen editor off (a host with no room for it).
    pub fn disallow_editor(&mut self, cx: &mut Context<Self>) {
        self.composer.update(cx, |c, _| c.set_editor_allowed(false));
    }

    /// Whether this chat's composer takes a message: not a subagent, which runs on its own.
    fn can_write(&self, cx: &App) -> bool {
        self.composer.read(cx).editor_allowed() && self.store.read(cx).session(self.id).is_some_and(|s| !s.meta.is_subagent())
    }

    fn editor_info(&self, cx: &App) -> EditorInfo {
        let Some(s) = self.store.read(cx).session(self.id) else { return EditorInfo::default() };
        let m = &s.meta;
        let composer = self.composer.read(cx);
        let editing = composer.editing().is_some();
        let running = composer.is_busy(cx) && !editing;
        let place = if m.general { "General".to_string() } else { m.project.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default() };
        let title = if editing { "Editing a message".to_string() } else { m.title.clone() };
        EditorInfo {
            agent: Some(m.agent),
            title,
            place,
            attachments: composer.extras(),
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
            let text = self.composer.read(cx).text(cx);
            let info = self.editor_info(cx);
            let editor = cx.new(|cx| PromptEditor::new(&text, info, window, cx));
            let sub = cx.subscribe_in(&editor, window, |this, editor, ev: &PromptEditorEvent, window, cx| match ev {
                PromptEditorEvent::Changed => {
                    // The composer holds the same text, so nothing is lost wherever the editor ends.
                    let text = editor.read(cx).text(cx);
                    this.composer.update(cx, |c, cx| c.set_text(&text, window, cx));
                }
                PromptEditorEvent::Close => this.close_editor(window, cx),
                PromptEditorEvent::Send => {
                    let delivery = this.composer.read(cx).enter_delivery(cx);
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
        self.composer.update(cx, |c, cx| {
            c.set_text(&text, window, cx);
            c.focus(window, cx);
        });
        cx.emit(ChatEvent::Editor);
        cx.notify();
    }

    /// Send what the editor holds (with the composer's attachments) and go back to the chat.
    fn send_from_editor(&mut self, delivery: Delivery, window: &mut Window, cx: &mut Context<Self>) {
        let empty = self.editor.as_ref().is_none_or(|(e, _)| e.read(cx).text(cx).trim().is_empty()) && self.composer.read(cx).extras() == 0;
        if empty {
            return;
        }
        self.close_editor(window, cx);
        self.composer.update(cx, |c, cx| c.send(delivery, window, cx));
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

    /// Show the repo's git graph beside the chat (or hide it).
    pub fn set_graph_open(&mut self, open: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.graph_open = open;
        if open {
            // One side panel at a time.
            self.set_changes_open(false, cx);
            self.artifact_open = false;
            self.files = None;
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

    /// Show the list of everything the chat made beside it (or hide it).
    pub fn set_files_open(&mut self, open: bool, window: &mut Window, cx: &mut Context<Self>) {
        if !open {
            self.files = None;
        } else if self.files.is_none() {
            // One side panel at a time.
            self.set_changes_open(false, cx);
            self.graph_open = false;
            self.graph_full = false;
            self.artifact_open = false;
            let (id, host) = (self.id, host::host(&self.store));
            let panel = cx.new(|cx| FilesPanel::new(id, host, window, cx));
            let sub = cx.subscribe_in(&panel, window, |this, _, ev: &FilesEvent, window, cx| match ev {
                FilesEvent::Close => this.set_files_open(false, window, cx),
                FilesEvent::Open(file) => this.show_artifact(file.session, file.entry.clone(), window, cx),
                FilesEvent::Mention(path) => this.composer.update(cx, |c, cx| c.mention(path, window, cx)),
            });
            self.files = Some((panel, sub));
        }
        cx.notify();
    }

    /// How many files the chat made, as far as is known.
    fn file_count(&self, cx: &App) -> usize {
        self.store.read(cx).chat_files(self.id).map_or(0, <[ChatFile]>::len)
    }

    /// Show an artifact of this chat, or a file one of its subagents made, in the panel beside
    /// the chat (opening the panel if it is closed).
    pub fn open_artifact(&mut self, session: SessionId, entry: EntryId, window: &mut Window, cx: &mut Context<Self>) {
        self.artifact_open = true;
        // One side panel at a time.
        self.set_changes_open(false, cx);
        self.graph_open = false;
        self.graph_full = false;
        self.files = None;
        match &self.artifact {
            Some(panel) => panel.update(cx, |p, cx| p.show(session, entry, cx)),
            None => {
                let store = self.store.clone();
                let panel = cx.new(|cx| ArtifactPanel::new(session, entry, store, cx));
                self._subs.push(cx.subscribe_in(&panel, window, |this, _, ev: &ArtifactEvent, window, cx| match ev {
                    ArtifactEvent::Files => this.set_files_open(true, window, cx),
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

    /// Show or hide the Changes panel.
    pub fn set_changes_open(&mut self, open: bool, cx: &mut Context<Self>) {
        self.changes_open = open;
        if open {
            self.graph_open = false;
            self.graph_full = false;
            self.artifact_open = false;
            self.files = None;
        }
        if open && self.changes.is_none() {
            let (id, store) = (self.id, self.store.clone());
            let panel = cx.new(|cx| ChangesPanel::new(id, host::host(&store), cx));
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
    fn refresh_change_summary(&mut self, cx: &mut Context<Self>) -> ChangeSummary {
        let store = self.store.read(cx);
        let sessions: Vec<&SessionState> = store.session(self.id).into_iter().chain(store.children(self.id)).collect();
        let fingerprint = sessions.iter().fold(0u64, |acc, s| acc.rotate_left(7) ^ s.changes_fingerprint());
        if self.change_summary.0 != fingerprint {
            let changes: Vec<FileChange> = sessions.iter().flat_map(|s| s.file_changes()).collect();
            let summary = self.transcript.update(cx, |transcript, _| ChangeSummary::with_stats(&changes, |c| transcript.stats(&c.diffs)));
            self.change_summary = (fingerprint, summary);
        }
        self.change_summary.1
    }

    fn dispatch(&self, command: SessionCommand, window: &mut Window, cx: &mut Context<Self>) {
        let id = self.id;
        self.store.update(cx, |s, cx| {
            s.dispatch(AppCommand::Session { id, command }, window, cx);
        });
    }

    /// Developer hook: commits waiting in the composer, as if dragged in.
    pub fn dev_commit_refs(&mut self, refs: Vec<CommitRef>, cx: &mut Context<Self>) {
        self.composer.update(cx, |c, cx| c.dev_commit_refs(refs, cx));
    }

    /// Put text in the composer and focus it (dev hooks, shortcuts).
    pub fn prefill(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.composer.update(cx, |c, cx| c.prefill(text, window, cx));
    }

    fn pick_files(&mut self, cx: &mut Context<Self>) {
        let rx = cx.prompt_for_paths(PathPromptOptions { files: true, directories: false, multiple: true, prompt: Some("Attach".into()) });
        let composer = self.composer.downgrade();
        cx.spawn(async move |_, cx| {
            if let Ok(Ok(Some(paths))) = rx.await {
                composer.update(cx, |c, cx| c.attach(paths, cx)).ok();
            }
        })
        .detach();
    }

    /// Open an artifact from its card: beside the chat, or a design's pages in the design's own
    /// window, in step with its pane.
    fn show_artifact(&mut self, session: SessionId, entry: EntryId, window: &mut Window, cx: &mut Context<Self>) {
        let page = self.store.read(cx).session(session).filter(|s| s.meta.kind == SessionKind::Design).and_then(|s| {
            let shown = mothr_ui::artifact::find_in(s, &entry)?;
            Some((shown.url?, format!("design:{}", s.meta.project.display()), shown.title))
        });
        match page {
            Some((url, key, title)) => {
                let place = crate::webview::place_for(window, cx);
                crate::webview::show(cx, &key, &url, &title, place);
            }
            None => self.open_artifact(session, entry, window, cx),
        }
    }

    /// The panel beside the chat, the part of the width it usually takes, and its smallest width.
    fn side_panel(&self, cx: &App) -> Option<(AnyView, f32, f32)> {
        if let Some(graph) = self.graph.clone().filter(|_| self.graph_open) {
            return Some((graph.into(), 0.55, 420.));
        }
        if let Some(artifact) = self.artifact.clone().filter(|_| self.artifact_open) {
            return Some((artifact.into(), 0.52, 380.));
        }
        if let Some((files, _)) = &self.files {
            return Some((files.clone().into(), 0.44, 360.));
        }
        let chat = self.store.read(cx).session(self.id).is_some_and(|s| s.meta.kind == SessionKind::Chat);
        self.changes.clone().filter(|_| self.changes_open && chat).map(|changes| (changes.into(), 0.52, 380.))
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
                        this.transcript.update(cx, |t, cx| t.scroll_to_end(cx));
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
                            .when_some(m.pr.clone(), |d, pr| d.child(div().flex_none().child(super::pr::chip(host::host(&self.store), id, &pr, Anchor::BottomLeft, cx))))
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

    /// Changes, files, terminal, Remote Control and the chat's menu: equal quiet buttons for one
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
        let files = self.file_count(cx);
        let open = self.files.is_some();
        if files > 0 || open {
            buttons.push(
                tool("files-toggle")
                    .selected(open)
                    .child(
                        h_flex()
                            .gap(sz(5.))
                            .px(sz(2.))
                            .items_center()
                            .text_size(sz(tokens::text::SM))
                            .text_color(pal.text_muted)
                            .child(icon("files").size(sz(14.)))
                            .when(files > 0, |d| d.child(files.to_string())),
                    )
                    .tooltip("Files this chat made")
                    .on_click(cx.listener(move |this, _, window, cx| this.set_files_open(!open, window, cx)))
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
            buttons.push(super::pr::ship_button(host::host(&self.store), id, Anchor::BottomRight, cx));
        }
        buttons.extend(super::github::actions_button("github-actions", m.project.clone(), host::host(&self.store), Anchor::BottomRight, cx));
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
                            super::worktree::ask(host::host(&s4), id, false, window, cx);
                        }))
                })
                .map(|menu| super::accounts::switch_menu(menu, store.clone(), id, &accounts, account.clone(), busy, window, cx))
                .separator()
                .item(PopupMenuItem::new("Archive").icon(icon("archive")).on_click(move |_, w, cx| {
                    s2.update(cx, |s, cx| {
                        s.dispatch(AppCommand::Archive { id, archived: true }, w, cx);
                    });
                }))
                .item(PopupMenuItem::new("Delete").icon(icon("delete")).on_click(move |_, w, cx| super::worktree::delete_chat(&host::host(&s3), id, w, cx)))
            })
            .into_any_element();
        ChatTools { close, buttons, more, changes: has_changes }
    }

    /// Next to a side panel or a design the chat is narrow: its header and composer say less.
    fn compact(&self, kind: SessionKind) -> bool {
        let terminal_beside = self.terminal_open && tokens::appearance().terminal_dock.is_side();
        self.changes_open || self.artifact_open || self.files.is_some() || terminal_beside || kind == SessionKind::Design
    }

    // ------------------------------------------------------------------ run controls

    // ------------------------------------------------------------------ entries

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
            .children(context_gauge(&s.meta, self.compact(s.meta.kind), cx))
            .children(model_picker(&host::host(&self.store), s, self.compact(s.meta.kind), cx))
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
}

impl Render for ChatView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if let Some(editor) = self.editor() {
            return div().size_full().child(editor).into_any_element();
        }
        let Some(s) = self.store.read(cx).session(self.id).map(|s| SessionState { entries: vec![], meta: s.meta.clone(), models: s.models.clone(), modes: s.modes.clone(), commands: vec![] }) else {
            return div().size_full().child(empty_state("message-square", "Chat not found", "It may have been deleted.", cx)).into_any_element();
        };
        let theme = cx.theme().clone();
        let header = self.render_header(&s, cx);
        let asking = self.store.read(cx).session(self.id).and_then(mothr_ui::question::pending).is_some();
        let composer = if s.meta.is_subagent() {
            self.render_subagent_footer(&s, cx)
        } else if asking {
            self.question.clone().into_any_element()
        } else {
            let compact = self.compact(s.meta.kind);
            self.composer.update(cx, |c, _| c.set_compact(compact));
            self.composer.clone().into_any_element()
        };
        let strip = self.render_subagent_strip(cx);
        let parent_crumb = s.meta.parent.and_then(|p| self.store.read(cx).session(p).map(|ps| (p, ps.meta.title.clone())));

        let transcript_area: AnyElement = match self.agent_map.clone().filter(|_| self.agents_open) {
            Some(map) => div().flex_1().min_h_0().child(map).into_any_element(),
            None => div().flex_1().min_h_0().child(self.transcript.clone()).into_any_element(),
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
            .child(div().w_full().max_w(sz(860.)).mx_auto().px_6().pb_4().child(composer));

        let _ = window;
        // The terminal docks around the chat; the Changes panel stays on the right of both.
        let content = match self.terminal.clone().filter(|_| self.terminal_open) {
            Some(t) => docked(&format!("chat-terminal-{}", self.id), chat_column.into_any_element(), t.into_any_element(), window),
            None => chat_column.into_any_element(),
        };
        if let Some(graph) = self.graph.clone().filter(|_| self.graph_open && self.graph_full) {
            return div().size_full().child(graph).into_any_element();
        }
        match self.side_panel(cx) {
            Some((panel, usual, min)) => {
                let share = tokens::appearance().side_share(usual);
                let store = self.store.clone();
                Panes::new(SharedString::from(format!("chat-side-{}", self.id)), theme.border, move |shares, _, cx| set_side_share(&store, shares.and_then(|s| s.last().copied()), cx))
                .pane(1. - share, sz(360.), content)
                .pane(share, sz(min), panel)
                .into_any_element()
            }
            None => content,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{HeaderFit, header_fit};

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
