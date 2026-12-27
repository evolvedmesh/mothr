//! The launcher: pick an agent, a project and a permission mode, then start chatting.

use super::chat::{file_chip, image_view, is_image, mime_for};
use super::kit::*;
use super::options::{Pick, RunSettings, run_settings, settings_for};
use super::prompt_editor::{EditorInfo, PromptEditor, PromptEditorEvent, SaveState};
use super::terminal::{TerminalEvent, TerminalView, docked};
use super::{clip, tokens};
use crate::store::Store;
use std::path::PathBuf;
use std::time::Duration;
use gpui_kit::component::{
    Disableable as _, WindowExt as _,
    button::{Button, ButtonVariants as _},
    h_flex,
    input::{InputEvent, Textarea, TextareaState},
    menu::{DropdownMenu as _, PopupMenuItem},
    notification::Notification,
    Sizable as _,
    v_flex,
};
use gpui_kit::*;
use super::tokens::sz;
use gpui_kit::prelude::FluentBuilder as _;
use mothr_core::*;

mod commands;

pub enum HomeEvent {
    Started(SessionId),
    PickProject,
    /// Add another project to the chat, next to the primary one.
    AddProject,
    /// The text or attachments of the draft changed.
    Changed,
    /// Pick a past chat to resume instead.
    Resume,
    /// The full-screen prompt editor opened or closed.
    Editor,
    /// Delete this draft (asked from the prompt editor).
    Delete,
}

/// How long typing has to pause before the draft is saved.
const SAVE_AFTER: Duration = Duration::from_millis(400);

impl EventEmitter<HomeEvent> for Home {}

pub struct Home {
    /// Which draft this is (the workspace keeps several; the hub keeps them on disk).
    pub id: DraftId,
    created_at: chrono::DateTime<chrono::Utc>,
    store: Entity<Store>,
    input: Entity<TextareaState>,
    attachments: Vec<PathBuf>,
    /// Commits dragged in from a git graph, sent with the first message.
    commit_refs: Vec<super::commit_ref::CommitRef>,
    agent: Option<AgentKind>,
    /// The agent's account picked for this chat (None = the workspace's).
    account: Option<AccountId>,
    project: Option<ProjectRef>,
    /// More projects the chat will work across; `project` stays the primary one (where the
    /// agent runs).
    extra: Vec<ProjectRef>,
    /// A general chat, not tied to any project folder.
    general: bool,
    /// Run the chat in a worktree of its own (None = what the settings say). It stays as picked
    /// for the next chats too.
    worktree: Option<bool>,
    /// The branch the worktree starts from (None = what the repo has checked out).
    worktree_base: Option<String>,
    /// Model for the next chat (None = the agent's own default).
    model: Option<String>,
    /// Reasoning effort / context window for the next chat (None = the agent's own default).
    effort: Option<String>,
    context: Option<String>,
    /// Permission mode picked for the next chat (None = what the agent starts in).
    mode: Option<PermissionMode>,
    slash_sel: usize,
    /// The headline being typed out.
    headline: Typewriter,
    /// A terminal in the primary repo, beside the box (it moves to the chat once started).
    terminal: Option<(Entity<TerminalView>, Subscription)>,
    terminal_open: bool,
    /// Asked before starting, when the repo is on a branch other than the protected ones.
    gate: Option<BranchGate>,
    /// The full-screen Markdown editor, while the prompt is written there.
    editor: Option<(Entity<PromptEditor>, Subscription)>,
    /// The draft as the hub last had it from here, to tell our own echo from a remote edit.
    last_saved: Option<Draft>,
    save: SaveState,
    /// A save waiting for typing to pause.
    _save: Option<Task<()>>,
    /// Deleted, with undo still possible: nothing is saved meanwhile.
    discarded: bool,
    _subs: Vec<Subscription>,
    _typing: Task<()>,
}

/// The question "this repo is on a feature branch: switch first?".
struct BranchGate {
    path: PathBuf,
    /// What the repo is on now.
    current: String,
    /// Branches to switch to (the protected ones first) and the one chosen.
    options: Vec<String>,
    target: String,
    /// "main, dev": the base branches this repo has.
    hint: String,
    /// Switching and pulling.
    busy: bool,
    error: Option<String>,
}

/// What the home page offers to do, typed out one after another.
const HEADLINES: &[&str] = &["Build something new", "Fix a bug", "Explore a codebase", "Refactor with care", "Write the tests", "Ship it"];

/// The headline's typewriter: types a phrase, holds it, erases it and moves on to the next.
#[derive(Default)]
struct Typewriter {
    phrase: usize,
    /// Characters of the phrase on screen.
    shown: usize,
    erasing: bool,
}

impl Typewriter {
    fn phrase(&self) -> &'static str {
        HEADLINES[self.phrase % HEADLINES.len()]
    }

    /// The text on screen now.
    fn text(&self) -> String {
        self.phrase().chars().take(self.shown).collect()
    }

    /// The phrase is fully typed.
    fn complete(&self) -> bool {
        self.shown >= self.phrase().chars().count()
    }

    /// Advance one step and say how long until the next.
    fn tick(&mut self) -> std::time::Duration {
        let ms = std::time::Duration::from_millis;
        let chars: Vec<char> = self.phrase().chars().collect();
        if !self.erasing {
            if self.shown < chars.len() {
                self.shown += 1;
                // A beat after each word, like a person typing.
                return if chars.get(self.shown) == Some(&' ') { ms(130) } else { ms(62 + (self.shown as u64 * 37) % 40) };
            }
            self.erasing = true;
            return ms(2600);
        }
        if self.shown > 0 {
            self.shown -= 1;
            return ms(26);
        }
        self.erasing = false;
        self.phrase = (self.phrase + 1) % HEADLINES.len();
        ms(420)
    }
}

/// "Good morning" … by the local clock.
fn greeting() -> &'static str {
    use chrono::Timelike as _;
    match chrono::Local::now().hour() {
        5..=11 => "Good morning",
        12..=17 => "Good afternoon",
        _ => "Good evening",
    }
}

impl Home {
    /// Developer hook: put text in the box (MOTHR_PREFILL on the new-chat page).
    pub fn prefill(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.input.update(cx, |i, cx| i.set_value(text.to_string(), window, cx));
        self.changed(cx);
    }

    pub fn new(id: DraftId, store: Entity<Store>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let input = cx.new(|cx| {
            TextareaState::new(window, cx)
                .auto_grow(3, 12)
                .submit_on_enter(true)
                .placeholder("Describe what you want to build, fix or explore…")
        });
        let subs = vec![
            cx.subscribe_in(&input, window, |this, _, ev: &InputEvent, window, cx| match ev {
                InputEvent::PressEnter { shift: false, .. } => this.start(window, cx),
                InputEvent::Change => {
                    this.slash_sel = 0;
                    this.changed(cx);
                    cx.notify();
                }
                _ => {}
            }),
            {
                let weak = cx.entity().downgrade();
                cx.intercept_keystrokes(move |ev, window, cx| {
                    if let Some(this) = weak.upgrade() {
                        this.update(cx, |this, cx| this.on_keystroke(ev, window, cx));
                    }
                })
            },
            cx.observe(&store, |this, _, cx| {
                this.sync_defaults(cx);
                cx.notify();
            }),
        ];
        // Drives the headline. Notifying a view that isn't on screen doesn't redraw anything.
        let typing = cx.spawn(async move |this, cx| {
            loop {
                let Ok(delay) = this.update(cx, |h, cx| {
                    let d = h.headline.tick();
                    cx.notify();
                    d
                }) else {
                    break;
                };
                cx.background_executor().timer(delay).await;
            }
        });
        let mut this = Self {
            id,
            created_at: chrono::Utc::now(),
            store,
            input,
            attachments: vec![],
            commit_refs: vec![],
            agent: None,
            account: None,
            project: None,
            extra: vec![],
            general: false,
            worktree: None,
            worktree_base: None,
            model: None,
            effort: None,
            context: None,
            mode: None,
            slash_sel: 0,
            headline: Typewriter::default(),
            terminal: None,
            terminal_open: false,
            gate: None,
            editor: None,
            last_saved: None,
            save: SaveState::Empty,
            _save: None,
            discarded: false,
            _subs: subs,
            _typing: typing,
        };
        this.sync_defaults(cx);
        this
    }

    /// A draft kept from before (a restart, or written on the phone).
    pub fn restore(draft: Draft, store: Entity<Store>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut this = Self::new(draft.id, store, window, cx);
        this.created_at = draft.created_at;
        this.apply_draft(&draft, window, cx);
        if draft.editor_open {
            this.open_editor(window, cx);
        }
        this
    }

    /// Take everything from `draft` (its text, choices and attachments).
    fn apply_draft(&mut self, draft: &Draft, window: &mut Window, cx: &mut Context<Self>) {
        let text = draft.text.clone();
        self.input.update(cx, |i, cx| i.set_value(text.clone(), window, cx));
        if let Some((e, _)) = &self.editor {
            e.update(cx, |e, cx| e.set_text(&text, window, cx));
        }
        self.attachments = draft.attachments.clone();
        self.commit_refs = draft.commits.iter().cloned().map(Into::into).collect();
        if draft.agent.is_some() {
            self.agent = draft.agent;
            self.model = draft.model.clone();
            self.effort = draft.effort.clone();
            self.context = draft.context.clone();
            self.account = draft.account.clone();
        }
        self.general = draft.general;
        self.worktree = draft.worktree;
        if draft.project.is_some() {
            self.project = draft.project.clone();
        }
        self.extra = draft.extra_projects.clone();
        self.last_saved = Some(draft.clone());
        self.save = SaveState::Saved(draft.updated_at.with_timezone(&chrono::Local));
        self.push_info(cx);
        cx.notify();
    }

    /// The draft as it is now.
    pub fn snapshot(&self, cx: &App) -> Draft {
        Draft {
            id: self.id,
            text: self.input.read(cx).value().to_string(),
            attachments: self.attachments.clone(),
            commits: self.commit_refs.iter().cloned().map(Into::into).collect(),
            agent: self.agent,
            model: self.model.clone(),
            effort: self.effort.clone(),
            context: self.context.clone(),
            project: self.project.clone(),
            extra_projects: self.extra.clone(),
            general: self.general,
            worktree: self.worktree,
            account: self.account.clone(),
            editor_open: self.editor.is_some(),
            created_at: self.created_at,
            updated_at: chrono::Utc::now(),
        }
    }

    /// Something in the draft changed: tell the sidebar, and save once typing pauses.
    fn changed(&mut self, cx: &mut Context<Self>) {
        cx.emit(HomeEvent::Changed);
        if self.discarded {
            return;
        }
        if self.has_draft(cx) || self.last_saved.is_some() {
            self.save = SaveState::Pending;
        }
        self.push_info(cx);
        self._save = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SAVE_AFTER).await;
            let _ = this.update(cx, |h, cx| h.save_now(cx));
        }));
    }

    /// Save a change still waiting (on quit, or before the draft leaves the screen).
    pub fn flush(&mut self, cx: &mut Context<Self>) {
        if self._save.is_some() {
            self.save_now(cx);
        }
    }

    /// Hand the draft to the hub, which writes it to disk and shares it with remote views. An
    /// emptied draft is deleted.
    fn save_now(&mut self, cx: &mut Context<Self>) {
        self._save = None;
        if self.discarded {
            return;
        }
        let mut draft = self.snapshot(cx);
        let hub = self.store.read(cx).hub.clone();
        let result = if draft.is_empty() {
            if self.last_saved.take().is_none() {
                self.save = SaveState::Empty;
                self.push_info(cx);
                return;
            }
            hub.dispatch(AppCommand::DeleteDraft { id: self.id }).map(|_| SaveState::Empty)
        } else if let Some(last) = self.last_saved.as_ref().filter(|l| Draft { updated_at: l.updated_at, ..draft.clone() } == **l) {
            // Nothing new (an agent re-picked, then put back).
            draft.updated_at = last.updated_at;
            Ok(SaveState::Saved(last.updated_at.with_timezone(&chrono::Local)))
        } else {
            let d = draft.clone();
            hub.dispatch(AppCommand::SaveDraft { draft: d }).map(|_| {
                self.last_saved = Some(draft.clone());
                SaveState::Saved(chrono::Local::now())
            })
        };
        self.save = match result {
            Ok(s) => s,
            Err(e) => {
                tracing::warn!("couldn't save draft {}: {e:#}", self.id);
                SaveState::Failed(e.to_string())
            }
        };
        self.push_info(cx);
        cx.notify();
    }

    /// The hub has a newer version of this draft (edited on the phone). Typing here wins: a
    /// change waiting to be saved is kept and overwrites it.
    pub fn apply_remote(&mut self, draft: &Draft, window: &mut Window, cx: &mut Context<Self>) {
        if self.discarded || self._save.is_some() || self.last_saved.as_ref() == Some(draft) {
            return;
        }
        let mut theirs = draft.clone();
        theirs.editor_open = self.editor.is_some();
        self.apply_draft(&theirs, window, cx);
        cx.emit(HomeEvent::Changed);
    }

    /// Whether a change made here is still waiting to be saved.
    pub fn saving(&self) -> bool {
        self._save.is_some()
    }

    /// Deleted (undo is still possible): delete it in the hub and stop saving.
    pub fn discard(&mut self, cx: &mut Context<Self>) {
        self.discarded = true;
        self._save = None;
        if self.editor.take().is_some() {
            cx.emit(HomeEvent::Editor);
        }
        let hub = self.store.read(cx).hub.clone();
        if let Err(e) = hub.dispatch(AppCommand::DeleteDraft { id: self.id }) {
            tracing::warn!("couldn't delete draft {}: {e:#}", self.id);
        }
    }

    /// Undo [`Home::discard`]: save it again.
    pub fn undiscard(&mut self, cx: &mut Context<Self>) {
        self.discarded = false;
        self.last_saved = None;
        self.save_now(cx);
    }

    /// The full-screen editor, while it's open.
    pub fn editor(&self) -> Option<Entity<PromptEditor>> {
        self.editor.as_ref().map(|(e, _)| e.clone())
    }

    fn editor_info(&self) -> EditorInfo {
        EditorInfo { agent: self.agent, title: "New chat".into(), place: self.project_name(), attachments: self.attachments.len(), save: Some(self.save.clone()), ..Default::default() }
    }

    fn push_info(&self, cx: &mut Context<Self>) {
        if let Some((e, _)) = &self.editor {
            let info = self.editor_info();
            e.update(cx, |e, cx| e.set_info(info, cx));
        }
    }

    /// Write the prompt in the full-screen Markdown editor.
    pub fn open_editor(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.editor.is_none() {
            let text = self.input.read(cx).value().to_string();
            let info = self.editor_info();
            let editor = cx.new(|cx| PromptEditor::new(&text, info, window, cx));
            let sub = cx.subscribe_in(&editor, window, |this, editor, ev: &PromptEditorEvent, window, cx| match ev {
                PromptEditorEvent::Changed => {
                    // The box under the editor holds the same text, so sending, the sidebar and
                    // saving all read one place.
                    let text = editor.read(cx).text(cx);
                    this.input.update(cx, |i, cx| i.set_value(text, window, cx));
                    this.changed(cx);
                }
                PromptEditorEvent::Close => this.close_editor(window, cx),
                PromptEditorEvent::Send => {
                    this.close_editor(window, cx);
                    this.start(window, cx);
                }
                PromptEditorEvent::Delete => cx.emit(HomeEvent::Delete),
                // Only a running chat offers these.
                PromptEditorEvent::Queue | PromptEditorEvent::SendNow => {}
            });
            self.editor = Some((editor, sub));
            cx.emit(HomeEvent::Editor);
            self.changed(cx);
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
        cx.emit(HomeEvent::Editor);
        self.changed(cx);
        cx.notify();
    }

    /// Fill in the agent (and the last project) once they are known.
    fn sync_defaults(&mut self, cx: &mut Context<Self>) {
        let store = self.store.clone();
        if self.agent.is_none() {
            let s = store.read(cx);
            let settings = s.hub.settings();
            let pref = settings.preferred_agent();
            self.agent = pref.filter(|k| s.available_agents().contains(k)).or_else(|| s.available_agents().first().copied());
            self.model = self.agent.and_then(|a| settings.preferred_model(a));
            self.effort = self.agent.and_then(|a| settings.preferred_effort(a));
            self.context = self.agent.and_then(|a| settings.preferred_context(a));
        }
        self.normalize_options(cx);
        if self.project.is_none() && !self.general {
            self.project = store.read(cx).recent.first().cloned();
        }
    }

    /// There is something written (or attached) here.
    pub fn has_draft(&self, cx: &App) -> bool {
        !self.input.read(cx).value().trim().is_empty() || !self.attachments.is_empty() || !self.commit_refs.is_empty()
    }

    /// First line of the draft, for the sidebar.
    pub fn preview(&self, cx: &App) -> String {
        let text = self.input.read(cx).value();
        let line = text.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or("");
        // A Markdown heading reads as its words.
        let line = line.trim_start_matches('#').trim();
        if line.is_empty() {
            return match self.attachments.len() {
                0 => String::new(),
                1 => "1 attachment".into(),
                n => format!("{n} attachments"),
            };
        }
        let mut out: String = line.chars().take(60).collect();
        if line.chars().count() > 60 {
            out.push('…');
        }
        out
    }

    pub fn agent(&self) -> Option<AgentKind> {
        self.agent
    }

    pub fn project_name(&self) -> String {
        if self.general {
            return "General".into();
        }
        let name = self.project.as_ref().map(|p| p.name.clone()).unwrap_or_default();
        if self.extra.is_empty() || name.is_empty() { name } else { format!("{name} +{}", self.extra.len()) }
    }

    /// Where a terminal for this draft runs: the primary repo, or home for a general chat.
    fn terminal_dir(&self) -> PathBuf {
        match &self.project {
            Some(p) if !self.general => p.path.clone(),
            _ => mothr_core::config::home_dir(),
        }
    }

    pub fn toggle_terminal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.terminal_open = !self.terminal_open;
        if self.terminal_open {
            self.sync_terminal(window, cx);
            if let Some((t, _)) = &self.terminal {
                t.update(cx, |t, cx| t.focus(window, cx));
            }
        } else {
            self.focus(window, cx);
        }
        cx.notify();
    }

    /// Keep the terminal in the primary repo: picking another one starts it again there.
    fn sync_terminal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let dir = self.terminal_dir();
        if self.terminal.as_ref().is_some_and(|(t, _)| t.read(cx).cwd() != dir) {
            self.terminal = None;
        }
        if self.terminal.is_none() && self.terminal_open {
            let store = self.store.clone();
            // A draft has no chat id yet; the terminal is filed under the chat once it starts.
            let view = cx.new(|cx| TerminalView::new(store, TerminalId::new_v4(), dir, true, window, cx));
            let sub = cx.subscribe_in(&view, window, |this, _, ev: &TerminalEvent, window, cx| match ev {
                TerminalEvent::Hide => {
                    this.terminal_open = false;
                    this.focus(window, cx);
                    cx.notify();
                }
            });
            self.terminal = Some((view, sub));
        }
    }

    /// Hand the terminal to the chat this draft became, and whether it was showing.
    pub fn take_terminal(&mut self, cx: &mut Context<Self>) -> Option<(Entity<TerminalView>, bool)> {
        let open = std::mem::take(&mut self.terminal_open);
        cx.notify();
        self.terminal.take().map(|(t, _)| (t, open))
    }

    pub fn focus(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.input.update(cx, |i, cx| i.focus(window, cx));
    }

    pub fn set_project(&mut self, p: ProjectRef, cx: &mut Context<Self>) {
        self.extra.retain(|x| x.path != p.path);
        self.worktree_base = None;
        self.project = Some(p);
        self.general = false;
        self.changed(cx);
        cx.notify();
    }

    /// Add a project next to the primary one (or make it the primary when there's none).
    pub fn add_project(&mut self, p: ProjectRef, cx: &mut Context<Self>) {
        match &self.project {
            Some(primary) if !self.general => {
                if primary.path != p.path && !self.extra.iter().any(|x| x.path == p.path) {
                    self.extra.push(p);
                }
            }
            _ => {
                self.worktree_base = None;
                self.project = Some(p);
                self.general = false;
            }
        }
        self.changed(cx);
        cx.notify();
    }

    /// Make one of the other projects the primary one; the old primary joins the others.
    fn make_primary(&mut self, i: usize, cx: &mut Context<Self>) {
        if i >= self.extra.len() {
            return;
        }
        let p = self.extra.remove(i);
        self.worktree_base = None;
        if let Some(old) = self.project.replace(p) {
            self.extra.insert(i, old);
        }
        self.changed(cx);
        cx.notify();
    }

    fn remove_extra(&mut self, i: usize, cx: &mut Context<Self>) {
        if i < self.extra.len() {
            self.extra.remove(i);
            self.changed(cx);
            cx.notify();
        }
    }

    /// Switch the launcher to a general chat (no project folder).
    pub fn set_general(&mut self, cx: &mut Context<Self>) {
        self.general = true;
        self.changed(cx);
        cx.notify();
    }

    /// The primary project is a git repo a worktree can be made of.
    fn can_worktree(&self, cx: &App) -> bool {
        !self.general && self.project.as_ref().is_some_and(|p| crate::repo::is_repo(&self.store.read(cx).hub, &p.path))
    }

    /// Whether the chat will run in a worktree: asked for, or the settings' default.
    fn use_worktree(&self, cx: &App) -> bool {
        self.can_worktree(cx) && self.worktree.unwrap_or_else(|| self.store.read(cx).hub.settings().worktree_by_default)
    }

    fn set_worktree(&mut self, on: bool, cx: &mut Context<Self>) {
        self.worktree = Some(on);
        self.changed(cx);
        cx.notify();
    }

    fn set_worktree_base(&mut self, base: Option<String>, cx: &mut Context<Self>) {
        self.worktree = Some(true);
        self.worktree_base = base;
        self.changed(cx);
        cx.notify();
    }

    /// Where the chat runs: the repo's own checkout, or a worktree (and which branch it starts
    /// from), behind one quiet chip. Only offered for a git repo.
    fn worktree_chip(&self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        if !self.can_worktree(cx) {
            return None;
        }
        let on = self.use_worktree(cx);
        let base = self.worktree_base.clone();
        let repo = self.project.as_ref().map(|p| p.path.clone()).unwrap_or_default();
        let git = crate::repo::Repo::new(self.store.read(cx).hub.clone());
        let weak = cx.entity().downgrade();
        let label = match (&base, on) {
            (_, false) => "This checkout".to_string(),
            (Some(b), true) => format!("Worktree · {b}"),
            (None, true) => "New worktree".to_string(),
        };
        let tip = if on {
            "Runs on a new branch in a worktree of its own, so other chats on this repo don't touch these files"
        } else {
            "Runs in the repo's own checkout, next to anything else working in it"
        };
        Some(
            Button::new("home-worktree")
                .ghost()
                .icon(icon(if on { "git-fork" } else { "folder" }))
                .label(label)
                .tooltip(tip)
                .dropdown_menu(move |mut menu, _, _| {
                    menu = menu.label("Where it runs");
                    let w = weak.clone();
                    menu = menu.item(PopupMenuItem::new("This checkout — the repo's own folder").icon(icon("folder")).checked(!on).on_click(move |_, _, cx| {
                        if let Some(e) = w.upgrade() {
                            e.update(cx, |h, cx| h.set_worktree(false, cx));
                        }
                    }));
                    let w = weak.clone();
                    menu = menu.item(PopupMenuItem::new("New worktree — its own branch and folder").icon(icon("git-fork")).checked(on && base.is_none()).on_click(move |_, _, cx| {
                        if let Some(e) = w.upgrade() {
                            e.update(cx, |h, cx| h.set_worktree_base(None, cx));
                        }
                    }));
                    if on {
                        // Cheap: a handful of branch names, read when the menu opens.
                        let branches: Vec<String> = git.local_branches(&repo).into_iter().take(12).collect();
                        if !branches.is_empty() {
                            menu = menu.separator().label("Start from branch");
                            for b in branches {
                                let w = weak.clone();
                                let pick = b.clone();
                                menu = menu.item(PopupMenuItem::new(b.clone()).icon(icon("git-branch")).checked(base.as_deref() == Some(b.as_str())).on_click(move |_, _, cx| {
                                    if let Some(e) = w.upgrade() {
                                        let pick = pick.clone();
                                        e.update(cx, |h, cx| h.set_worktree_base(Some(pick), cx));
                                    }
                                }));
                            }
                        }
                    }
                    menu
                }),
        )
    }

    fn select_agent(&mut self, agent: AgentKind, cx: &mut Context<Self>) {
        if self.agent != Some(agent) {
            self.agent = Some(agent);
            self.account = None;
            self.mode = None;
            let settings = self.store.read(cx).hub.settings();
            self.model = settings.preferred_model(agent);
            self.effort = settings.preferred_effort(agent);
            self.context = settings.preferred_context(agent);
            self.normalize_options(cx);
            self.store.read(cx).record_selection(agent, None);
            self.changed(cx);
        }
        cx.notify();
    }

    /// The models `agent` offers on the account this chat will run on.
    fn known_models(&self, agent: AgentKind, cx: &App) -> Vec<ModelInfo> {
        let store = self.store.read(cx);
        store.known_models(agent, store.account_for_new(agent, self.account.as_ref()).as_deref())
    }

    /// Which of the agent's accounts the chat runs on. Only there with several to choose from.
    fn account_chip(&self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        let agent = self.agent?;
        let store = self.store.read(cx);
        let choices: Vec<AgentAccount> = account_choices(&store.accounts, agent).into_iter().cloned().collect();
        let current = store.account_for_new(agent, self.account.as_ref());
        let account = find_account(&choices, agent, current.as_deref())?;
        let signed_out = account.signed_in == Some(false);
        let danger = tokens::p(cx).warning;
        let tip = match account.detail() {
            d if d.is_empty() => format!("The {} account this chat runs on", agent.display_name()),
            d => format!("The {} account this chat runs on: {d}", agent.display_name()),
        };
        let weak = cx.entity().downgrade();
        Some(
            Button::new("home-account")
                .ghost()
                .icon(icon("circle-user"))
                .label(account.label())
                .when(signed_out, |b| b.text_color(danger))
                .tooltip(tip)
                .dropdown_menu(move |menu, _, _| {
                    let weak = weak.clone();
                    super::accounts::items(menu.label("Account"), &choices, Some(current.as_deref()), false, move |id, _, cx| {
                        weak.update(cx, |h, cx| h.select_account(id, cx)).ok();
                    })
                }),
        )
    }

    fn select_account(&mut self, id: AccountId, cx: &mut Context<Self>) {
        self.account = Some(id);
        self.normalize_options(cx);
        self.changed(cx);
        cx.notify();
    }

    fn select_model(&mut self, model: Option<String>, cx: &mut Context<Self>) {
        self.model = model;
        self.normalize_options(cx);
        self.remember(cx);
        self.changed(cx);
        cx.notify();
    }

    fn select_effort(&mut self, effort: Option<String>, cx: &mut Context<Self>) {
        self.effort = effort;
        self.remember(cx);
        self.changed(cx);
        cx.notify();
    }

    fn select_context(&mut self, context: Option<String>, cx: &mut Context<Self>) {
        self.context = context;
        self.remember(cx);
        self.changed(cx);
        cx.notify();
    }

    /// Save the picks so the next new chat starts with them.
    fn remember(&self, cx: &App) {
        if let Some(agent) = self.agent {
            let store = self.store.read(cx);
            store.record_model(agent, self.model.as_deref());
            store.record_options(agent, self.effort.as_deref(), self.context.as_deref());
        }
    }

    /// Drop a reasoning / context pick the chosen model doesn't offer (once the list is known).
    fn normalize_options(&mut self, cx: &App) {
        let Some(agent) = self.agent else { return };
        let models = self.known_models(agent, cx);
        if models.is_empty() {
            return;
        }
        if self.model.as_ref().is_some_and(|m| !models.iter().any(|x| &x.id == m)) {
            self.model = None;
        }
        let (efforts, contexts) = settings_for(&models, self.model.as_deref());
        if self.effort.as_ref().is_some_and(|e| !efforts.contains(e)) {
            self.effort = None;
        }
        if self.context.as_ref().is_some_and(|c| !contexts.iter().any(|x| &x.id == c)) {
            self.context = None;
        }
    }

    /// Agent, model, reasoning and context behind one chip.
    fn run_settings_chip(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let store = self.store.read(cx);
        let agents = store.agents.clone();
        let models = self.agent.map(|a| self.known_models(a, cx)).unwrap_or_default();
        let (efforts, contexts) = settings_for(&models, self.model.as_deref());
        let s = RunSettings {
            agents,
            agent: self.agent,
            models,
            model: self.model.clone(),
            efforts,
            effort: self.effort.clone(),
            contexts,
            context: self.context.clone(),
            allow_default: true,
            compact: false,
        };
        run_settings("home-run", s, cx.entity().downgrade(), |h: &mut Home, pick, _, cx| match pick {
            Pick::Agent(k) => h.select_agent(k, cx),
            Pick::Model(m) => h.select_model(m, cx),
            Pick::Effort(e) => h.select_effort(e, cx),
            Pick::Context(c) => h.select_context(c, cx),
        }, cx)
    }

    fn slash_matches(&self, cx: &App) -> Vec<CommandInfo> {
        let text = self.input.read(cx).value();
        let Some(query) = text.strip_prefix('/') else { return vec![] };
        if query.contains(char::is_whitespace) {
            return vec![];
        }
        let Some(agent) = self.agent else { return vec![] };
        rank_commands(&self.store.read(cx).known_commands(agent), query)
    }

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
            // A pasted screenshot or copied file becomes an attachment; text goes to the box.
            let pasted = clip::attachments_from_clipboard(cx);
            if !pasted.is_empty() {
                self.add_attachments(pasted, cx);
                cx.stop_propagation();
            }
            return;
        }
        if k.modifiers.modified() {
            return;
        }
        let matches = self.slash_matches(cx);
        if matches.is_empty() {
            return;
        }
        match ev.keystroke.key.as_str() {
            "up" => self.slash_sel = (self.slash_sel + matches.len() - 1) % matches.len(),
            "down" => self.slash_sel = (self.slash_sel + 1) % matches.len(),
            "tab" | "enter" => {
                let value = format!("/{} ", matches[self.slash_sel.min(matches.len() - 1)].name);
                self.input.update(cx, |i, cx| i.set_value(value, window, cx));
            }
            "escape" => self.input.update(cx, |i, cx| i.set_value("", window, cx)),
            _ => return,
        }
        if matches!(ev.keystroke.key.as_str(), "tab" | "enter" | "escape") {
            self.changed(cx);
        }
        cx.stop_propagation();
        cx.notify();
    }

    fn add_attachments(&mut self, paths: Vec<PathBuf>, cx: &mut Context<Self>) {
        for p in paths {
            if !self.attachments.contains(&p) {
                self.attachments.push(p);
            }
        }
        self.changed(cx);
        cx.notify();
    }

    fn attach(&mut self, cx: &mut Context<Self>) {
        let rx = cx.prompt_for_paths(PathPromptOptions { files: true, directories: false, multiple: true, prompt: Some("Attach".into()) });
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(Some(paths))) = rx.await {
                let _ = this.update(cx, |this, cx| this.add_attachments(paths, cx));
            }
        })
        .detach();
    }

    /// The permission mode the next chat with `agent` starts in: the one picked here, else the
    /// agent's start mode (the last one chosen, when remembering is on).
    fn new_mode(&self, agent: AgentKind, cx: &App) -> PermissionMode {
        self.mode.unwrap_or_else(|| self.store.read(cx).hub.settings().new_chat_mode(agent))
    }

    /// Send the first message, unless the repo is on a branch worth a second thought first.
    fn start(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.gate.is_some() {
            return;
        }
        if self.agent.is_some() && self.has_draft(cx) && self.open_gate(cx) {
            return;
        }
        self.start_now(window, cx);
    }

    /// Whether to ask about the branch (and then do): the repo isn't on one of the protected
    /// branches.
    fn open_gate(&mut self, cx: &mut Context<Self>) -> bool {
        let settings = self.store.read(cx).hub.settings();
        // A worktree that starts from a branch of your choice doesn't care what the repo is on.
        let own_base = self.worktree_base.is_some() && self.use_worktree(cx);
        let Some(project) = self.project.as_ref().filter(|_| !self.general && !own_base && settings.warn_off_base_branch && !settings.base_branches.is_empty()) else { return false };
        let path = project.path.clone();
        let git = crate::repo::Repo::new(self.store.read(cx).hub.clone());
        let Some(head) = git.head(&path) else { return false };
        if matches!(&head, mothr_projects::git::Head::Branch(b) if settings.base_branches.iter().any(|p| p == b)) {
            return false;
        }
        let mut options = git.local_branches(&path);
        // A repo with none of your base branches has nowhere to suggest.
        let have: Vec<&String> = settings.base_branches.iter().filter(|p| options.contains(p)).collect();
        if have.is_empty() {
            return false;
        }
        let hint = have.iter().take(3).map(|b| b.as_str()).collect::<Vec<_>>().join(", ");
        if let mothr_projects::git::Head::Branch(b) = &head {
            options.retain(|o| o != b);
        }
        // Your base branches first, in the order you listed them.
        options.sort_by_key(|o| settings.base_branches.iter().position(|p| p == o).unwrap_or(usize::MAX));
        let target = options.first().cloned().unwrap_or_default();
        self.gate = Some(BranchGate { path, current: head.label(), options, target, hint, busy: false, error: None });
        cx.notify();
        true
    }

    /// Switch to the chosen branch and pull, then start.
    fn switch_then_start(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(g) = self.gate.as_mut().filter(|g| !g.busy && !g.target.is_empty()) else { return };
        g.busy = true;
        g.error = None;
        let (path, branch) = (g.path.clone(), g.target.clone());
        cx.notify();
        let git = crate::repo::Repo::new(self.store.read(cx).hub.clone());
        let result = cx.background_executor().spawn(async move { git.switch_and_pull(&path, &branch) });
        cx.spawn_in(window, async move |this, cx| {
            let result = result.await;
            let _ = this.update_in(cx, |this, window, cx| match result {
                Ok(msg) => {
                    this.gate = None;
                    this.store.update(cx, |_, cx| cx.emit(crate::store::StoreEvent::Toast(NoticeLevel::Info, msg)));
                    this.start_now(window, cx);
                }
                Err(e) => {
                    if let Some(g) = this.gate.as_mut() {
                        g.busy = false;
                        g.error = Some(e.to_string());
                    }
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn start_now(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = super::commit_ref::with_refs(self.input.read(cx).value().trim(), &self.commit_refs);
        let Some(agent) = self.agent else {
            window.push_notification(Notification::warning("No agent is installed. Install Claude Code, Codex, Copilot, OpenCode or Hermes."), cx);
            return;
        };
        if text.is_empty() && self.attachments.is_empty() {
            return;
        }
        let project = match &self.project {
            _ if self.general => std::path::PathBuf::new(),
            Some(p) => p.path.clone(),
            None => {
                cx.emit(HomeEvent::PickProject);
                return;
            }
        };
        let mode = self.new_mode(agent, cx).for_agent(agent);
        let worktree = self.use_worktree(cx).then(|| WorktreeRequest { base: self.worktree_base.clone() });
        self.remember(cx);
        // Attachments travel with the first message, so it goes as a prompt of its own.
        let hub = self.store.read(cx).hub.clone();
        let mut attachments: Vec<Attachment> = vec![];
        for path in &self.attachments {
            match crate::repo::to_hub(&hub, path) {
                Ok(sent) => attachments.push(Attachment { mime: mime_for(path), path: sent }),
                Err(e) => {
                    window.push_notification(Notification::error(format!("Couldn't send {}: {e:#}", path.display())), cx);
                    return;
                }
            }
        }
        let prompt = if attachments.is_empty() { Some(text.clone()) } else { None };
        let cmd = AppCommand::NewSession {
            agent,
            kind: SessionKind::Chat,
            project,
            mode,
            model: self.model.clone(),
            effort: self.effort.clone(),
            context: self.context.clone(),
            prompt,
            workspace: self.store.read(cx).active_workspace_id(),
            extra_projects: if self.general { vec![] } else { self.extra.iter().map(|p| p.path.clone()).collect() },
            worktree,
            // One removed since it was picked: the workspace's.
            account: self.account.clone().filter(|a| find_account(&self.store.read(cx).accounts, agent, Some(a)).is_some()),
        };
        let id = self.store.update(cx, |s, cx| s.dispatch(cmd, window, cx));
        if let Some(id) = id {
            if !attachments.is_empty() {
                let command = SessionCommand::Prompt { text, attachments, delivery: Delivery::Normal };
                self.store.update(cx, |s, cx| {
                    s.dispatch(AppCommand::Session { id, command }, window, cx);
                });
            }
            self.attachments.clear();
            self.commit_refs.clear();
            self.input.update(cx, |i, cx| i.set_value("", window, cx));
            // Sent: the draft is done, and the box starts a new one.
            self._save = None;
            if let Err(e) = self.store.read(cx).hub.dispatch(AppCommand::DeleteDraft { id: self.id }) {
                tracing::warn!("couldn't remove the sent draft {}: {e:#}", self.id);
            }
            self.id = DraftId::new_v4();
            self.created_at = chrono::Utc::now();
            self.last_saved = None;
            // The account was picked for this chat only.
            self.account = None;
            self.save = SaveState::Empty;
            if self.editor.take().is_some() {
                cx.emit(HomeEvent::Editor);
            }
            cx.emit(HomeEvent::Started(id));
        }
    }
}

#[cfg(target_os = "macos")]
pub(super) const EDITOR_KEYS: &str = "⌘⇧E";
#[cfg(not(target_os = "macos"))]
pub(super) const EDITOR_KEYS: &str = "Ctrl+Shift+E";

/// Button that picks one of the detected agents.
pub fn agent_menu<T: 'static>(
    id: &'static str,
    agents: Vec<AgentInstall>,
    current: Option<AgentKind>,
    weak: WeakEntity<T>,
    set: impl Fn(&mut T, AgentKind, &mut Context<T>) + Clone + 'static,
) -> impl IntoElement {
    Button::new(id)
        .ghost()
        .when_some(current, |b, k| b.icon(agent_logo(k)))
        .label(current.map(|k| k.display_name()).unwrap_or("No agent"))
        .dropdown_caret(true)
        .dropdown_menu(move |mut menu, _, _| {
            menu = menu.label("Agent");
            for a in &agents {
                let weak = weak.clone();
                let set = set.clone();
                let kind = a.kind;
                let note = if a.available() { a.version.clone().map(|v| format!("  v{v}")).unwrap_or_default() } else { "  — not installed".into() };
                menu = menu.item(
                    PopupMenuItem::new(format!("{}{}", kind.display_name(), note))
                        .icon(agent_logo(kind))
                        .checked(current == Some(kind))
                        .disabled(!a.available())
                        .on_click(move |_, _, cx| {
                            if let Some(e) = weak.upgrade() {
                                e.update(cx, |t, cx| set(t, kind, cx));
                            }
                        }),
                );
            }
            menu
        })
}

/// Permission-mode picker. In a composer it is a quiet chip (`chip`: no caret, and the mode's
/// description as its tooltip); in Settings it reads as a form control.
pub fn mode_menu<T: 'static>(
    id: impl Into<ElementId>,
    agent: AgentKind,
    modes: Vec<PermissionMode>,
    mode: PermissionMode,
    chip: Option<String>,
    weak: WeakEntity<T>,
    set: impl Fn(&mut T, PermissionMode, &mut Window, &mut Context<T>) + Clone + 'static,
) -> impl IntoElement {
    let danger = mode.is_dangerous();
    Button::new(id)
        .ghost()
        .icon(icon(mode_icon(mode)))
        .label(agent.mode_label(mode))
        .map(|b| match &chip {
            Some(tip) => b.tooltip(tip.clone()),
            None => b.dropdown_caret(true),
        })
        .when(danger, |b| b.text_color(hex(0xEF4444)))
        .dropdown_menu(move |mut menu, _, _| {
            menu = menu.label("Permissions");
            for m in &modes {
                let m = *m;
                let spec = agent.mode_spec(m);
                let weak = weak.clone();
                let set = set.clone();
                menu = menu.item(
                    PopupMenuItem::new(format!("{} — {}", spec.label, spec.description))
                        .icon(icon(mode_icon(m)))
                        .checked(m == mode)
                        .on_click(move |_, window, cx| {
                            if let Some(e) = weak.upgrade() {
                                e.update(cx, |t, cx| set(t, m, window, cx));
                            }
                        }),
                );
            }
            menu
        })
}

/// The tooltip of a mode picker: what `agent` calls the mode, and what it does.
pub fn mode_tip(agent: AgentKind, mode: PermissionMode) -> String {
    let spec = agent.mode_spec(mode);
    format!("{} — {}", spec.label, spec.description)
}

pub fn mode_icon(m: PermissionMode) -> &'static str {
    match m {
        PermissionMode::Ask => "shield-check",
        PermissionMode::AcceptEdits => "file-pen",
        PermissionMode::Auto => "zap",
        PermissionMode::Plan => "map",
        PermissionMode::AllowAll => "shield-alert",
        PermissionMode::Autopilot => "plane",
        PermissionMode::DontAsk => "file-check",
        PermissionMode::ReadOnly => "eye",
    }
}

impl Home {
    /// Developer hook: type a message and send it, to see the branch question.
    pub fn dev_send(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.input.update(cx, |i, cx| i.set_value(text.to_string(), window, cx));
        self.start(window, cx);
    }

    /// The branch question, above the message box.
    fn render_gate(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let g = self.gate.as_ref()?;
        let pal = tokens::p(cx);
        let weak = cx.entity().downgrade();
        let (options, target, busy) = (g.options.clone(), g.target.clone(), g.busy);
        let repo = g.path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let switch_label = if target.is_empty() { "No other branch".to_string() } else { format!("Switch to {target} and pull") };
        Some(
            v_flex()
                .gap(sz(8.))
                .m(sz(10.))
                .mb_0()
                .p(sz(12.))
                .rounded(sz(tokens::radius::LG))
                .border_1()
                .border_color(pal.warning.opacity(0.5))
                .bg(pal.warning.opacity(0.07))
                .child(
                    h_flex()
                        .gap(sz(8.))
                        .items_center()
                        .child(icon("git-branch").size(sz(15.)).text_color(pal.warning))
                        .child(div().text_size(sz(tokens::text::BASE)).font_weight(FontWeight::MEDIUM).child(format!("{repo} is on {}", g.current))),
                )
                .child(div().text_size(sz(tokens::text::SM)).text_color(pal.text_muted).child(format!("New chats usually start from {}. Switch first, or start here.", g.hint)))
                .when_some(g.error.clone(), |d, e| d.child(div().text_size(sz(tokens::text::SM)).text_color(pal.danger).child(e)))
                .child(
                    h_flex()
                        .gap(sz(8.))
                        .items_center()
                        .flex_wrap()
                        .child(
                            Button::new("gate-switch")
                                .small()
                                .primary()
                                .loading(busy)
                                .disabled(target.is_empty() || busy)
                                .icon(icon("git-pull-request-arrow"))
                                .label(switch_label)
                                .on_click(cx.listener(|this, _, window, cx| this.switch_then_start(window, cx))),
                        )
                        .when(options.len() > 1, |d| {
                            d.child(Button::new("gate-pick").small().ghost().disabled(busy).dropdown_caret(true).label("Other branch").dropdown_menu(move |menu, _, _| {
                                let mut menu = menu;
                                for o in &options {
                                    let (weak, name) = (weak.clone(), o.clone());
                                    menu = menu.item(PopupMenuItem::new(o.clone()).checked(*o == target).on_click(move |_, _, cx| {
                                        weak.update(cx, |h, cx| {
                                            if let Some(g) = h.gate.as_mut() {
                                                g.target = name.clone();
                                            }
                                            cx.notify();
                                        })
                                        .ok();
                                    }));
                                }
                                menu
                            }))
                        })
                        .child(div().flex_1())
                        .child(Button::new("gate-here").small().outline().disabled(busy).label(format!("Start on {}", g.current)).on_click(cx.listener(|this, _, window, cx| {
                            this.gate = None;
                            this.start_now(window, cx);
                        })))
                        .child(Button::new("gate-cancel").small().ghost().disabled(busy).label("Cancel").on_click(cx.listener(|this, _, _, cx| {
                            this.gate = None;
                            cx.notify();
                        }))),
                )
                .into_any_element(),
        )
    }
}

impl Render for Home {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.sync_terminal(window, cx);
        let terminal = self.terminal.as_ref().filter(|_| self.terminal_open).map(|(t, _)| t.clone());
        let terminal_open = self.terminal_open;
        let terminal_dir = self.terminal_dir();
        let pal = tokens::p(cx);
        let run_chip = self.run_settings_chip(cx);
        let worktree_chip = self.worktree_chip(cx);
        let account_chip = self.account_chip(cx);
        let attachments = self.attachments.clone();
        let store = self.store.read(cx);
        let no_agents = store.agents_scanned && store.available_agents().is_empty();
        let general = self.general;
        let weak = cx.entity().downgrade();
        let focused = self.input.read(cx).focus_handle(cx).is_focused(window);
        // What the chosen agent and model can run; the start mode falls back to its nearest.
        let (mode_agent, modes) = match self.agent {
            Some(a) => (a, permission_modes(a, &self.known_models(a, cx), self.model.as_deref())),
            None => (AgentKind::ClaudeCode, AgentKind::ClaudeCode.supported_modes()),
        };
        let mode = self.new_mode(mode_agent, cx).closest_in(&modes);
        let mode_tip = mode_tip(mode_agent, mode);
        let extra = if general { vec![] } else { self.extra.clone() };
        let project_label = match &self.project {
            _ if general => "General".to_string(),
            Some(p) if !extra.is_empty() => format!("{} · primary", p.name),
            Some(p) => p.name.clone(),
            None => "Choose repo".into(),
        };
        let can_add = !general && self.project.is_some();
        let send_enabled = self.agent.is_some() && (self.has_draft(cx));
        let typing = !self.input.read(cx).value().trim().is_empty();

        let matches = self.slash_matches(cx);
        let sel = self.slash_sel.min(matches.len().saturating_sub(1));
        let slash_menu = (!matches.is_empty()).then(|| {
            let mut list = v_flex().p(sz(4.)).gap(sz(1.));
            for (i, c) in matches.iter().enumerate() {
                let name = c.name.clone();
                list = list.child(
                    h_flex()
                        .id(ElementId::Name(format!("hslash-{}", c.name).into()))
                        .gap_3()
                        .px(sz(10.))
                        .py(sz(7.))
                        .rounded(sz(tokens::radius::MD))
                        .items_center()
                        .cursor_pointer()
                        .when(i == sel, |d| d.bg(pal.surface_hover))
                        .hover(|d| d.bg(pal.surface_hover))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            let v = format!("/{name} ");
                            this.input.update(cx, |inp, cx| {
                                inp.set_value(v, window, cx);
                                inp.focus(window, cx);
                            });
                        }))
                        .child(div().flex_none().text_size(sz(tokens::text::BASE)).font_family(tokens::FONT_MONO).child(format!("/{}", c.name)))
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
        });
        let gate_card = self.render_gate(cx);
        let composer = v_flex()
            .relative()
            .w_full()
            .rounded(sz(tokens::radius::XL))
            .border_1()
            .border_color(if focused { pal.text_faint } else { pal.border_strong })
            .bg(pal.surface)
            .shadow(tokens::shadow_md(&pal))
            .on_drop(cx.listener(|this, paths: &ExternalPaths, _, cx| this.add_attachments(paths.paths().to_vec(), cx)))
            // A commit dragged from a git graph becomes a reference.
            .drag_over::<super::commit_ref::CommitRef>({
                let brand = pal.brand;
                move |s, _, _, _| s.border_color(brand).bg(brand.opacity(0.05))
            })
            .on_drop(cx.listener(|this, r: &super::commit_ref::CommitRef, _, cx| {
                if !super::commit_ref::contains(&this.commit_refs, r) {
                    this.commit_refs.push(r.clone());
                }
                this.changed(cx);
                cx.notify();
            }))
            .when(!self.commit_refs.is_empty(), |d| {
                let mut row = super::commit_ref::row().px_3().pt(sz(10.));
                for (i, r) in self.commit_refs.iter().enumerate() {
                    row = row.child(
                        super::commit_ref::card(r, ElementId::Name(format!("home-commit-{i}").into()), &pal).child(
                            div()
                                .id(ElementId::Name(format!("home-rm-commit-{i}").into()))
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
                                    this.changed(cx);
                                    cx.notify();
                                }))
                                .child(icon("x").size(sz(12.))),
                        ),
                    );
                }
                d.child(row)
            })
            .when_some(slash_menu, |d, m| d.child(m))
            .when_some(gate_card, |d, c| d.child(c))
            .when(!attachments.is_empty(), |d| {
                d.child(h_flex().px_3().pt_3().gap_1().flex_wrap().children(attachments.iter().enumerate().map(|(i, p)| {
                    h_flex()
                        .gap_1()
                        .items_center()
                        .child(if is_image(p) { image_view(p, format!("home-att-{i}"), 72., 56., cx).into_any_element() } else { file_chip(p, cx).into_any_element() })
                        .child(
                            Button::new(ElementId::Name(format!("home-rm-att-{i}").into()))
                                .ghost()
                                .small()
                                .icon(icon("x"))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    if i < this.attachments.len() {
                                        this.attachments.remove(i);
                                    }
                                    this.changed(cx);
                                    cx.notify();
                                })),
                        )
                })))
            })
            .child(div().px(sz(18.)).pt(sz(16.)).pb_1().text_size(sz(tokens::text::READ)).child(Textarea::new(&self.input).appearance(false)))
            .child(
                h_flex()
                    .px(sz(10.))
                    .pb(sz(10.))
                    .pt_1()
                    .gap_1()
                    .items_end()
                    .child(
                        // Controls wrap when the composer is narrow; the send button stays put.
                        h_flex()
                            .flex_1()
                            .min_w_0()
                            .min_h(sz(36.))
                            .flex_wrap()
                            .gap_1()
                            .items_center()
                            .child(
                                Button::new("home-attach")
                                    .ghost()
                                    .icon(icon("paperclip"))
                                    .tooltip("Attach files or images (drop or paste them too)")
                                    .on_click(cx.listener(|this, _, _, cx| this.attach(cx))),
                            )
                            // Offered once there's something to write on: the full-screen editor.
                            .when(typing, |d| {
                                d.child(appear(
                                    "home-editor-in",
                                    Button::new("home-editor")
                                        .ghost()
                                        .icon(icon("maximize-2"))
                                        .label("Editor")
                                        .tooltip(format!("Write it in the full-screen Markdown editor  ({EDITOR_KEYS})"))
                                        .on_click(cx.listener(|this, _, window, cx| this.open_editor(window, cx))),
                                ))
                            })
                            .child(mode_menu("home-mode", mode_agent, modes, mode, Some(mode_tip), weak.clone(), |h: &mut Home, m, _, cx| {
                                h.mode = Some(m);
                                cx.notify();
                            }))
                            .children(worktree_chip)
                            .children(account_chip)
                            .child(div().flex_1())
                            .child(run_chip),
                    )
                    .child(
                        div()
                            .id("start")
                            .flex_none()
                            .size(sz(36.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded(sz(tokens::radius::LG))
                            .bg(if send_enabled { pal.text } else { pal.surface_hover })
                            .text_color(if send_enabled { pal.bg } else { pal.text_faint })
                            .when(send_enabled, |d| d.hover(|d| d.opacity(0.85)))
                            .cursor_pointer()
                            .on_click(cx.listener(|this, _, window, cx| this.start(window, cx)))
                            .child(icon("arrow-up").size(sz(18.))),
                    ),
            );

        let headline = self.headline.text();
        let typed = self.headline.complete();
        let subtitle = match (&self.project, general, self.agent) {
            (_, true, Some(a)) => format!("{} · a general chat", a.display_name()),
            (Some(p), false, Some(a)) if !extra.is_empty() => format!("{} in {} and {} more", a.display_name(), p.name, extra.len()),
            (Some(p), false, Some(a)) => format!("{} in {}", a.display_name(), p.name),
            (_, _, Some(a)) => a.display_name().to_string(),
            _ => String::new(),
        };
        let hero = v_flex()
            .items_center()
            .gap(sz(14.))
            .px_6()
            .child(
                div()
                    .text_size(sz(tokens::text::SM))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(pal.text_faint)
                    .child(greeting()),
            )
            .child(
                h_flex()
                    .h(sz(tokens::text::DISPLAY * 1.3))
                    .items_center()
                    .text_size(sz(tokens::text::DISPLAY))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(pal.text)
                    .child(headline)
                    .child({
                        // The caret: steady while typing, blinking while the phrase rests.
                        let caret = div().ml(sz(3.)).w(sz(3.)).h(sz(tokens::text::DISPLAY * 0.95)).rounded(sz(1.5)).bg(pal.brand);
                        if typed {
                            caret
                                .with_animation(
                                    "home-caret",
                                    Animation::new(Duration::from_millis(1100)).repeat().with_easing(pulsating_between(0.15, 1.0)),
                                    |d, t| d.opacity(t),
                                )
                                .into_any_element()
                        } else {
                            caret.into_any_element()
                        }
                    }),
            )
            .when(!subtitle.is_empty(), |d| {
                d.child(div().text_size(sz(tokens::text::BASE)).text_color(pal.text_muted).child(subtitle))
            })
            .when(no_agents, |d| {
                d.child(
                    div()
                        .pt_2()
                        .text_size(sz(tokens::text::SM))
                        .text_color(pal.warning)
                        .child("No agents found. Install Claude Code, Codex, Copilot CLI, OpenCode or Hermes, then rescan in Settings."),
                )
            })
            .with_animation(
                "home-hero",
                Animation::new(Duration::from_millis(320)).with_easing(ease_out_quint()),
                |d, t| d.opacity(t).mt(sz((1.0 - t) * 8.0)),
            );

        let page = v_flex()
            .size_full()
            .child(
                // The headline sits in the open space above the box.
                div().id("home-scroll").flex_1().min_h_0().overflow_y_scroll().child(
                    v_flex().size_full().min_h(sz(220.)).items_center().justify_center().pb(sz(24.)).child(hero),
                ),
            )
            .child(
                v_flex()
                    .flex_none()
                    .w_full()
                    .max_w(sz(760.))
                    .mx_auto()
                    .px_6()
                    .pb(sz(22.))
                    .gap(sz(6.))
                    .child(composer)
                    .child(
                        // Where the chat runs sits under the box, not among the per-message controls.
                        h_flex()
                            .px(sz(6.))
                            .gap(sz(2.))
                            .flex_wrap()
                            .items_center()
                            .child(
                                Button::new("project-pick")
                                    .ghost()
                                    .small()
                                    .max_w(sz(260.))
                                    .text_color(pal.text_muted)
                                    .icon(icon(if general { "globe" } else { "folder" }))
                                    .label(project_label)
                                    .dropdown_caret(true)
                                    .tooltip(if extra.is_empty() { "Choose repo  (Ctrl+P)" } else { "The primary repo: the agent runs here  (Ctrl+P to change)" })
                                    .on_click(cx.listener(|_, _, _, cx| cx.emit(HomeEvent::PickProject))),
                            )
                            .children(extra.iter().enumerate().map(|(i, p)| {
                                let weak = weak.clone();
                                Button::new(ElementId::Name(format!("project-extra-{i}").into()))
                                    .ghost()
                                    .small()
                                    .max_w(sz(200.))
                                    .text_color(pal.text_muted)
                                    .icon(icon("folder-plus"))
                                    .label(p.name.clone())
                                    .tooltip(tildify(&p.path))
                                    .dropdown_menu(move |menu, _, _| {
                                        let (w1, w2) = (weak.clone(), weak.clone());
                                        menu.item(PopupMenuItem::new("Make primary").icon(icon("star")).on_click(move |_, _, cx| {
                                            if let Some(h) = w1.upgrade() {
                                                h.update(cx, |h, cx| h.make_primary(i, cx));
                                            }
                                        }))
                                        .item(PopupMenuItem::new("Remove from chat").icon(icon("x")).on_click(move |_, _, cx| {
                                            if let Some(h) = w2.upgrade() {
                                                h.update(cx, |h, cx| h.remove_extra(i, cx));
                                            }
                                        }))
                                    })
                            }))
                            .when(can_add, |d| {
                                d.child(
                                    Button::new("project-add")
                                        .ghost()
                                        .small()
                                        .text_color(pal.text_faint)
                                        .icon(icon("plus"))
                                        .when(extra.is_empty(), |b| b.label("Add repo"))
                                        .tooltip("Work across another repo too; the agent can read and edit it")
                                        .on_click(cx.listener(|_, _, _, cx| cx.emit(HomeEvent::AddProject))),
                                )
                            })
                            .child(div().flex_1())
                            .child(
                                Button::new("home-terminal")
                                    .ghost()
                                    .small()
                                    .text_color(if terminal_open { pal.text } else { pal.text_faint })
                                    .icon(icon("square-terminal"))
                                    .label("Terminal")
                                    .tooltip(format!("A terminal in {}  (Ctrl+`)", tildify(&terminal_dir)))
                                    .on_click(cx.listener(|this, _, window, cx| this.toggle_terminal(window, cx))),
                            )
                            .child(
                                Button::new("home-resume")
                                    .ghost()
                                    .small()
                                    .text_color(pal.text_faint)
                                    .icon(icon("rotate-ccw-clock"))
                                    .label("Resume a chat")
                                    .tooltip("Pick up a conversation from Claude Code, Codex, Copilot, OpenCode or Hermes  (Ctrl+Shift+R)")
                                    .on_click(cx.listener(|_, _, _, cx| cx.emit(HomeEvent::Resume))),
                            ),
                    ),
            );
        match terminal {
            Some(t) => docked(&format!("home-terminal-{}", self.id), page.into_any_element(), t.into_any_element(), window),
            None => page.into_any_element(),
        }
    }
}
