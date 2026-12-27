//! The Changes panel: what changed in a chat's checkout. A chat in its own worktree shows every
//! file that differs from where its branch started (the agent's edit tool, scripts, formatters
//! and commits alike, as the checkout's repo reports them); a chat on the main checkout shows the
//! agent's edits, or all changes on a switch. Edits waiting for a decision come first with
//! accept / reject: they aren't on disk yet.

use super::diff::{parse_section, section_label, stat_label, styled};
use super::kit::*;
use super::tokens::{self, sz};
use super::host::HostRef;
use gpui_kit::component::{
    Sizable as _,
    button::{Button, ButtonVariants as _},
    diff::{Diff, DiffFile, DiffMode, DiffParseOptions, DiffState},
    h_flex,
    menu::ContextMenuExt as _,
    v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use mothr_core::*;
use std::collections::{HashMap, HashSet};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Duration;

/// How long to wait for more activity before reading the checkout again.
const READ_AFTER: Duration = Duration::from_millis(350);

pub enum ChangesEvent {
    Close,
}

impl EventEmitter<ChangesEvent> for ChangesPanel {}

/// Where the files of the panel come from.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Source {
    /// The edits the agent reports on its edit tool calls.
    Agent,
    /// What the checkout's repo says changed.
    Repo,
}

/// One file section of the panel.
#[derive(Clone)]
struct Section {
    label: SharedString,
    session: SessionId,
    path: PathBuf,
    stats: DiffStats,
    state: ChangeState,
    accept: Option<(String, String)>,
    reject: Option<(String, String)>,
    /// Set for files the repo reports.
    repo: Option<RepoMark>,
}

/// A file the panel shows, for lists of them.
#[derive(Clone)]
pub struct ChangedFile {
    label: SharedString,
    pub name: String,
    pub folder: String,
    pub path: PathBuf,
}

/// What the header of a file the repo reports says besides its name.
#[derive(Clone)]
struct RepoMark {
    status: GitFileStatus,
    /// "untracked", "binary", "from old/name.rs" …
    note: String,
    /// The agent's edit tool changed it too, so it is the agent's work (else a script, a tool or
    /// a person made the change).
    by_agent: bool,
}

impl Section {
    fn name(&self) -> String {
        self.path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| self.path.display().to_string())
    }

    fn folder(&self, project: &Path) -> String {
        let parent = self.path.parent().unwrap_or(Path::new(""));
        match parent.strip_prefix(project) {
            Ok(rel) => rel.display().to_string(),
            Err(_) => tildify(parent),
        }
    }
}

/// What the panel shows, built off the UI thread: line diffs of big edits take a while.
#[derive(Default)]
struct Built {
    sections: Vec<Section>,
    files: Vec<DiffFile>,
    summary: ChangeSummary,
    /// What the repo's files are compared with ("main", "HEAD").
    against: Option<String>,
    /// More files changed than the repo listed.
    omitted: usize,
    /// Why the repo couldn't be read.
    error: Option<String>,
}

pub struct ChangesPanel {
    id: SessionId,
    host: HostRef,
    diff: Entity<DiffState>,
    sections: Rc<Vec<Section>>,
    summary: ChangeSummary,
    against: Option<String>,
    omitted: usize,
    error: Option<String>,
    /// The changes the panel shows, or is building.
    fingerprint: Option<u64>,
    /// Whether the first build has landed; until then the panel shows nothing rather than "No changes".
    built: bool,
    _build: Task<()>,
    /// The chat's folder is a git repo, so "All changes" is possible on the main checkout.
    in_repo: bool,
    /// A chat on the main checkout shows all its changes instead of the agent's edits.
    all: bool,
    /// The panel is on screen; only then is the checkout read and watched.
    visible: bool,
    /// The checkout as the repo last reported it, and how often that changed.
    repo: Option<Result<GitChanges, String>>,
    repo_gen: u64,
    /// What the chat was doing when the checkout was last read (see [`Self::activity`]).
    seen_activity: u64,
    reading: bool,
    read_again: bool,
    _read: Task<()>,
    _later: Task<()>,
    _watch: Option<Task<()>>,
    /// Developer hook `MOTHR_DEV_REVIEW=accept|reject`: answer the first waiting edits.
    dev_review: Option<bool>,
    _subs: Vec<Subscription>,
}

/// Whether a chat can switch between the agent's edits and all changes: it works on the main
/// checkout of a repo (a chat in its own worktree always shows all of them).
fn switchable(meta: &SessionMeta, in_repo: bool) -> bool {
    in_repo && meta.kind == SessionKind::Chat && meta.parent.is_none() && !meta.general && meta.worktree.is_none()
}

fn source_of(meta: &SessionMeta, in_repo: bool, all: bool) -> Source {
    let own_worktree = meta.kind == SessionKind::Chat && meta.parent.is_none() && super::worktree::live(meta).is_some();
    if own_worktree || (all && switchable(meta, in_repo)) { Source::Repo } else { Source::Agent }
}

impl ChangesPanel {
    pub fn new(id: SessionId, host: HostRef, cx: &mut Context<Self>) -> Self {
        let mode = if std::env::var("MOTHR_DIFF_MODE").as_deref() == Ok("split") { DiffMode::Split } else { DiffMode::Unified };
        let diff = cx.new(|cx| DiffState::new(Vec::<DiffFile>::new(), cx).with_mode(mode));
        let subs = vec![host.observe(
            {
                let me = cx.weak_entity();
                Rc::new(move |_, cx| {
                    let _ = me.update(cx, |this, cx| {
                        this.sync(cx);
                        cx.notify();
                    });
                })
            },
            cx,
        )];
        let dev_review = std::env::var("MOTHR_DEV_REVIEW").ok().map(|v| v == "accept");
        let in_repo = host.in_repo(id, cx);
        let mut this = Self {
            id,
            host,
            diff,
            sections: Rc::new(vec![]),
            summary: ChangeSummary::default(),
            against: None,
            omitted: 0,
            error: None,
            fingerprint: None,
            built: false,
            _build: Task::ready(()),
            in_repo,
            all: std::env::var("MOTHR_DEV_CHANGES").as_deref() == Ok("all"),
            visible: true,
            repo: None,
            repo_gen: 0,
            seen_activity: 0,
            reading: false,
            read_again: false,
            _read: Task::ready(()),
            _later: Task::ready(()),
            _watch: None,
            dev_review,
            _subs: subs,
        };
        this.sync(cx);
        this
    }

    /// The chat and its subagents: their edits land in the same project.
    fn sessions<'a>(&self, cx: &'a App) -> Vec<&'a SessionState> {
        self.host.session(self.id, cx).into_iter().chain(self.host.children(self.id, cx)).collect()
    }

    fn source(&self, cx: &App) -> Source {
        self.host.session(self.id, cx).map_or(Source::Agent, |s| source_of(&s.meta, self.in_repo, self.all))
    }

    /// The panel is shown or hidden (it is kept while hidden).
    pub fn set_visible(&mut self, visible: bool, cx: &mut Context<Self>) {
        if self.visible == visible {
            return;
        }
        self.visible = visible;
        self.sync(cx);
        cx.notify();
    }

    pub fn set_all(&mut self, all: bool, cx: &mut Context<Self>) {
        if self.all == all {
            return;
        }
        self.all = all;
        // The new list replaces the old one only once it's built.
        self.built = false;
        self.fingerprint = None;
        self.sync(cx);
        cx.notify();
    }

    /// A number that changes when the chat does something that may have written files: it starts
    /// or finishes a turn, or a tool call ends (a shell command, a script).
    fn activity(&self, cx: &App) -> u64 {
        let mut h = DefaultHasher::new();
        for s in self.sessions(cx) {
            std::mem::discriminant(&s.meta.status).hash(&mut h);
            s.entries.iter().filter(|e| matches!(e, Entry::Tool(t) if matches!(t.status, ToolStatus::Completed | ToolStatus::Failed))).count().hash(&mut h);
        }
        h.finish()
    }

    fn sync(&mut self, cx: &mut Context<Self>) {
        let source = self.source(cx);
        self.watch(source == Source::Repo && self.visible, cx);
        if source == Source::Repo && self.visible {
            let activity = self.activity(cx);
            if self.repo.is_none() {
                self.seen_activity = activity;
                self.read(cx);
            } else if activity != self.seen_activity {
                self.seen_activity = activity;
                self.read_soon(cx);
            }
        }
        self.rebuild(source, cx);
    }

    /// Watch the checkout's files while the panel shows them, so what a script writes appears
    /// without waiting for the next tool call to end.
    fn watch(&mut self, on: bool, cx: &mut Context<Self>) {
        if !on {
            self._watch = None;
            return;
        }
        if self._watch.is_some() {
            return;
        }
        let Some(watch) = self.host.watch_checkout(self.id, cx) else { return };
        let rx = watch.rx.clone();
        self._watch = Some(cx.spawn(async move |this, cx| {
            // Dropping the task ends the watch.
            let _keep = watch;
            while rx.recv().await.is_ok() {
                if this.update(cx, |this, cx| this.read_soon(cx)).is_err() {
                    break;
                }
            }
        }));
    }

    /// Read the checkout after a quiet moment; more activity in the meantime restarts the wait.
    fn read_soon(&mut self, cx: &mut Context<Self>) {
        self._later = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(READ_AFTER).await;
            let _ = this.update(cx, |this, cx| this.read(cx));
        });
    }

    /// Read what changed in the checkout, off the UI thread. One read runs at a time; a request
    /// that comes in meanwhile runs once more afterwards.
    fn read(&mut self, cx: &mut Context<Self>) {
        if self.reading {
            self.read_again = true;
            return;
        }
        self.reading = true;
        let result = self.host.changes(self.id, ChangesQuery { patches: true, ..Default::default() }, cx);
        self._read = cx.spawn(async move |this, cx| {
            let result = result.await;
            let _ = this.update(cx, |this, cx| {
                this.reading = false;
                if this.repo.as_ref() != Some(&result) {
                    this.repo = Some(result);
                    this.repo_gen += 1;
                }
                if std::mem::take(&mut this.read_again) {
                    this.read(cx);
                }
                this.sync(cx);
                cx.notify();
            });
        });
    }

    /// Build the sections again when what they come from changed.
    fn rebuild(&mut self, source: Source, cx: &mut Context<Self>) {
        let sessions = self.sessions(cx);
        let mut h = DefaultHasher::new();
        source.hash(&mut h);
        if source == Source::Repo {
            if self.repo.is_none() {
                // The first read hasn't landed.
                return;
            }
            self.repo_gen.hash(&mut h);
        }
        for s in &sessions {
            s.changes_fingerprint().hash(&mut h);
        }
        let fingerprint = h.finish();
        if self.fingerprint == Some(fingerprint) {
            return;
        }
        let mut changes: Vec<(SessionId, FileChange)> = vec![];
        for s in &sessions {
            changes.extend(s.file_changes().into_iter().map(|c| (s.meta.id, c)));
        }
        let cwd = self.host.session(self.id, cx).map(|s| s.meta.cwd().to_path_buf()).unwrap_or_default();
        let repo = if source == Source::Repo { self.repo.clone() } else { None };
        self.fingerprint = Some(fingerprint);
        // Replacing the task drops a build that a newer change made stale.
        self._build = cx.spawn(async move |this, cx| {
            let built = cx
                .background_executor()
                .spawn(async move {
                    match repo {
                        Some(repo) => build_repo(&cwd, repo, changes),
                        None => build(changes),
                    }
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.apply(built, cx);
                cx.notify();
            });
        });
    }

    fn apply(&mut self, built: Built, cx: &mut Context<Self>) {
        // Edits that never reached the disk stay out of the way until asked for.
        let dropped: Vec<SharedString> =
            built.sections.iter().filter(|s| matches!(s.state, ChangeState::Rejected | ChangeState::Failed)).map(|s| s.label.clone()).collect();
        self.sections = Rc::new(built.sections);
        self.summary = built.summary;
        self.against = built.against;
        self.omitted = built.omitted;
        self.error = built.error;
        self.built = true;
        self.diff.update(cx, |d, cx| {
            d.set_files(built.files, cx);
            for label in &dropped {
                d.set_file_collapsed(label, true, cx);
            }
        });
    }

    fn respond(&self, session: SessionId, choice: &(String, String), window: &mut Window, cx: &mut Context<Self>) {
        let command = SessionCommand::RespondPermission { entry_id: choice.0.clone(), option_id: choice.1.clone() };
        self.host.dispatch(AppCommand::Session { id: session, command }, window, cx);
    }

    /// Accept or reject everything waiting. One tool call can span several file sections.
    fn respond_all(&self, accept: bool, window: &mut Window, cx: &mut Context<Self>) {
        let mut done: Vec<String> = vec![];
        for s in self.sections.iter() {
            let Some(choice) = (if accept { &s.accept } else { &s.reject }) else { continue };
            if !done.contains(&choice.0) {
                done.push(choice.0.clone());
                self.respond(s.session, choice, window, cx);
            }
        }
    }

    pub fn mode(&self, cx: &App) -> DiffMode {
        self.diff.read(cx).mode()
    }

    /// Whether it shows all changes in the repo instead of the agent's edits; `None` when it
    /// can't switch between them.
    pub fn shows_all(&self, cx: &App) -> Option<bool> {
        self.host.session(self.id, cx).filter(|s| switchable(&s.meta, self.in_repo)).map(|_| self.all)
    }

    /// The files in the panel, in its order.
    pub fn files(&self, cx: &App) -> Vec<ChangedFile> {
        let project = self.host.session(self.id, cx).map(|s| s.meta.cwd().to_path_buf()).unwrap_or_default();
        self.sections.iter().map(|s| ChangedFile { label: s.label.clone(), name: s.name(), folder: s.folder(&project), path: s.path.clone() }).collect()
    }

    pub fn scroll_to_file(&mut self, file: &ChangedFile, cx: &mut Context<Self>) {
        self.diff.update(cx, |d, cx| d.scroll_to_file(&file.label, cx));
    }

    pub fn set_mode(&self, mode: DiffMode, cx: &mut Context<Self>) {
        self.diff.update(cx, |d, cx| d.set_mode(mode, cx));
        cx.notify();
    }

    fn render_header(&self, summary: ChangeSummary, source: Source, switch: bool, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let pal = tokens::p(cx);
        let mode = self.diff.read(cx).mode();
        let all = self.all;
        let against = self.against.clone().filter(|_| source == Source::Repo);
        let touch = tokens::touch();
        let title = h_flex()
            .flex_none()
            .h(sz(if touch { 54. } else { 48. }))
            .pl(sz(16.))
            .pr(sz(8.))
            .gap(sz(10.))
            .items_center()
            .border_b_1()
            .border_color(pal.border)
            .when(touch, |d| {
                d.pl(sz(6.)).child(
                    div()
                        .id("close-changes")
                        .flex_none()
                        .size(sz(42.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .cursor_pointer()
                        .active(|d| d.opacity(0.6))
                        .on_click(cx.listener(|_, _, _, cx| cx.emit(ChangesEvent::Close)))
                        .child(icon("arrow-left").size(sz(20.))),
                )
            })
            .child(div().text_size(sz(tokens::text::LG)).font_weight(FontWeight::SEMIBOLD).child("Changes"))
            .when(summary.files > 0, |d| {
                d.child(
                    div()
                        .flex_none()
                        .text_size(sz(tokens::text::SM))
                        .text_color(pal.text_faint)
                        .child(format!("{} file{}", summary.files, if summary.files == 1 { "" } else { "s" })),
                )
                .child(stat_label(summary.stats, &pal))
            })
            .when_some(against, |d, against| {
                d.child(div().min_w_0().truncate().text_size(sz(tokens::text::SM)).text_color(pal.text_faint).child(format!("vs {against}")))
            })
            .child(div().flex_1())
            // A phone has no room for two columns, and goes back instead.
            .when(!touch, |d| {
                d.child(
                    segment_track(&pal)
                        .child(segment("diff-unified", "Unified", mode == DiffMode::Unified, &pal).on_click(cx.listener(|this, _, _, cx| this.set_mode(DiffMode::Unified, cx))))
                        .child(segment("diff-split", "Split", mode == DiffMode::Split, &pal).on_click(cx.listener(|this, _, _, cx| this.set_mode(DiffMode::Split, cx)))),
                )
                .child(Button::new("close-changes").ghost().small().icon(icon("x")).tooltip("Close").on_click(cx.listener(|_, _, _, cx| cx.emit(ChangesEvent::Close))))
            });
        // A chat on the main checkout picks what the list holds: the agent's edits, or everything
        // the checkout's repo says changed (which may include the user's own work).
        v_flex().flex_none().child(title).when(switch, |d| {
            d.child(
                h_flex().flex_none().h(sz(38.)).px(sz(16.)).gap(sz(10.)).items_center().border_b_1().border_color(pal.border).child(
                    segment_track(&pal)
                        .child(segment("changes-agent", "Agent edits", !all, &pal).on_click(cx.listener(|this, _, _, cx| this.set_all(false, cx))))
                        .child(segment("changes-all", "All changes", all, &pal).on_click(cx.listener(|this, _, _, cx| this.set_all(true, cx)))),
                ),
            )
        })
    }

    /// The decision bar, shown while edits are waiting.
    fn render_review_bar(&self, pending: usize, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let pal = tokens::p(cx);
        h_flex()
            .flex_none()
            .px(sz(16.))
            .py(sz(9.))
            .gap(sz(8.))
            .items_center()
            .bg(pal.warning.opacity(0.08))
            .border_b_1()
            .border_color(pal.warning.opacity(0.25))
            .child(icon("shield-alert").size(sz(15.)).text_color(pal.warning))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(sz(tokens::text::BASE))
                    .child(if pending == 1 { "1 edit is waiting for you".to_string() } else { format!("{pending} edits are waiting for you") }),
            )
            .when(pending > 1, |d| {
                d.child(
                    Button::new("reject-all")
                        .ghost()
                        .small().tappable()
                        .label("Reject all")
                        .on_click(cx.listener(|this, _, window, cx| this.respond_all(false, window, cx))),
                )
                .child(
                    Button::new("accept-all")
                        .primary()
                        .small().tappable()
                        .label("Accept all")
                        .on_click(cx.listener(|this, _, window, cx| this.respond_all(true, window, cx))),
                )
            })
    }

    fn render_file_list(&self, project: &Path, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let pal = tokens::p(cx);
        let local = self.host.is_local(cx);
        let mut list = v_flex().p(sz(4.));
        for (i, s) in self.sections.iter().enumerate() {
            let label = s.label.clone();
            let full = if s.path.is_absolute() { s.path.clone() } else { project.join(&s.path) };
            let rel_path = full.strip_prefix(project).map(Path::to_path_buf).unwrap_or_else(|_| full.clone());
            let (menu_label, me) = (label.clone(), cx.entity().downgrade());
            let folder = s.folder(project);
            let (ic, color) = section_mark(s, &pal);
            list = list.child(
                h_flex()
                    .id(ElementId::Name(format!("change-file-{i}").into()))
                    .h(sz(28.))
                    .px(sz(10.))
                    .gap(sz(8.))
                    .items_center()
                    .rounded(sz(tokens::radius::SM))
                    .cursor_pointer()
                    .hover(|d| d.bg(pal.surface_hover))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.diff.update(cx, |d, cx| d.scroll_to_file(&label, cx));
                    }))
                    .child(icon(ic).flex_none().size(sz(13.)).text_color(color))
                    .child(div().flex_none().max_w(relative(0.6)).truncate().text_size(sz(tokens::text::SM)).child(s.name()))
                    .child(div().flex_1().min_w_0().truncate().text_size(sz(tokens::text::XS)).text_color(pal.text_faint).child(folder))
                    .child(stat_label(s.stats, &pal))
                    .context_menu(move |m, _, _| {
                        let (label, me, full, rel_path) = (menu_label.clone(), me.clone(), full.clone(), rel_path.clone());
                        let (copy_full, reveal) = (full.clone(), full.clone());
                        let m = m
                            .item(super::menus::item("Show diff").icon(icon("file-diff")).on_click(move |_, _, cx| {
                                me.update(cx, |this, cx| this.diff.update(cx, |d, cx| d.scroll_to_file(&label, cx))).ok();
                            }))
                            .separator()
                            .item(super::menus::item("Copy path").icon(icon("copy")).on_click(move |_, window, cx| super::menus::copy_text(copy_full.display().to_string(), window, cx)))
                            .item(super::menus::item("Copy relative path").icon(icon("copy")).on_click(move |_, window, cx| super::menus::copy_text(rel_path.display().to_string(), window, cx)));
                        // The file is on the hub's computer: only a hub on this one can show it.
                        if local { m.item(super::menus::item("Show in folder").icon(icon("folder-open")).on_click(move |_, _, cx| cx.reveal_path(&reveal))) } else { m }
                    }),
            );
        }
        div()
            .id("change-files")
            .flex_none()
            .max_h(sz(148.))
            .overflow_y_scroll()
            .border_b_1()
            .border_color(pal.border)
            .bg(pal.chrome)
            .child(list)
    }

    /// Says what the current permission mode means for edits, with the way to change it.
    fn render_mode_note(&self, agent: AgentKind, mode: PermissionMode, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let pal = tokens::p(cx);
        let label = agent.mode_label(mode);
        let applies_directly = !matches!(mode, PermissionMode::Ask | PermissionMode::ReadOnly | PermissionMode::Plan);
        let note = match mode {
            PermissionMode::Ask | PermissionMode::ReadOnly => format!("{label}: you accept or reject each edit before it's written."),
            PermissionMode::Plan => format!("{label}: the agent can't change files."),
            _ => format!("{label} writes edits without asking, so there's nothing to accept."),
        };
        let ask = agent.mode_label(PermissionMode::Ask);
        let id = self.id;
        h_flex()
            .flex_none()
            .min_h(sz(38.))
            .px(sz(16.))
            .py(sz(5.))
            .gap(sz(8.))
            .items_center()
            .border_t_1()
            .border_color(pal.border)
            .bg(pal.chrome)
            .child(icon(super::options::mode_icon(mode)).flex_none().size(sz(13.)).text_color(pal.text_faint))
            .child(div().flex_1().min_w_0().text_size(sz(tokens::text::XS)).text_color(pal.text_muted).child(note))
            .when(applies_directly, |d| {
                d.child(
                    Button::new("review-first")
                        .ghost()
                        .xsmall().tappable()
                        .label(format!("Switch to {ask}"))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            let command = SessionCommand::SetMode { mode: PermissionMode::Ask };
                            this.host.dispatch(AppCommand::Session { id, command }, window, cx);
                        })),
                )
            })
    }
}

/// Sections, parsed diffs and totals for `changes`: what needs a decision first, then the most
/// recent work.
fn build(mut changes: Vec<(SessionId, FileChange)>) -> Built {
    changes.reverse();
    changes.sort_by_key(|(_, c)| !c.is_pending());
    let mut sections = vec![];
    let mut files = vec![];
    let mut change_stats: HashMap<&str, DiffStats> = HashMap::new();
    for (session, change) in &changes {
        let option = |o: Option<(&str, &PermissionOption)>| o.map(|(p, o)| (p.to_string(), o.id.clone()));
        let mut total = DiffStats::default();
        for (path, diffs) in change.files() {
            let mut stats = DiffStats::default();
            diffs.iter().for_each(|d| stats.add(d.stats()));
            total.add(stats);
            let label = section_label(sections.len(), path);
            let Some(file) = parse_section(&label, &diffs) else { continue };
            files.push(file);
            sections.push(Section {
                label: label.into(),
                session: *session,
                path: path.to_path_buf(),
                stats,
                state: change.state.clone(),
                accept: option(change.accept_option()),
                reject: option(change.reject_option()),
                repo: None,
            });
        }
        change_stats.insert(change.id.as_str(), total);
    }
    let summary = ChangeSummary::with_stats(changes.iter().map(|(_, c)| c), |c| change_stats.get(c.id.as_str()).copied().unwrap_or_else(|| c.stats()));
    Built { sections, files, summary, ..Default::default() }
}

/// The checkout's files as the repo reports them, after the edits still waiting for a decision.
fn build_repo(cwd: &Path, repo: Result<GitChanges, String>, changes: Vec<(SessionId, FileChange)>) -> Built {
    // What the agent's edit tool wrote (or is writing), to tell its files from the rest.
    let edited: HashSet<PathBuf> = changes
        .iter()
        .filter(|(_, c)| matches!(c.state, ChangeState::Applied | ChangeState::Running))
        .flat_map(|(_, c)| c.diffs.iter().map(|d| d.path.strip_prefix(cwd).unwrap_or(&d.path).to_path_buf()))
        .collect();
    // Edits that haven't been written can't show up in the repo: they keep their review here.
    let mut built = build(changes.into_iter().filter(|(_, c)| c.is_pending()).collect());
    let mut summary = ChangeSummary { pending: built.summary.pending, ..Default::default() };
    match repo {
        Err(e) => built.error = Some(e),
        Ok(repo) => {
            for f in &repo.files {
                let file = parse_repo_file(f);
                let label = file.as_ref().map_or_else(|| f.path.clone(), |d| d.path().to_string());
                built.files.extend(file);
                built.sections.push(Section {
                    label: label.into(),
                    session: SessionId::nil(),
                    path: cwd.join(&f.path),
                    stats: DiffStats { added: f.added, removed: f.removed },
                    state: ChangeState::Applied,
                    accept: None,
                    reject: None,
                    repo: Some(RepoMark { status: f.status, note: repo_note(f), by_agent: edited.contains(Path::new(&f.path)) }),
                });
            }
            summary.files = repo.files.len() + repo.omitted;
            summary.total = summary.files;
            summary.stats = GitFile::total(&repo.files);
            built.against = Some(repo.against);
            built.omitted = repo.omitted;
        }
    }
    built.summary = summary;
    built
}

/// A repo file as a diff the kit can show. Files without lines to show (binary, too large, only
/// a mode change) still get their header, so they appear in the list in order.
fn parse_repo_file(f: &GitFile) -> Option<DiffFile> {
    let header;
    let patch = if f.patch.is_empty() {
        header = format!("diff --git a/{0} b/{0}\n", f.path);
        &header
    } else {
        &f.patch
    };
    // A cut patch ends inside a hunk.
    match DiffFile::parse_with(patch, DiffParseOptions::new().truncated_hunks(true)) {
        Ok(files) => files.into_iter().next(),
        Err(e) => {
            tracing::warn!("couldn't display the diff for {}: {e}", f.path);
            None
        }
    }
}

/// "untracked · mode 644 → 755": what the header of a repo file says besides its name.
fn repo_note(f: &GitFile) -> String {
    let short = |m: &str| m.strip_prefix("100").unwrap_or(m).to_string();
    let mut parts: Vec<String> = vec![];
    parts.extend(f.old_path.as_ref().map(|old| format!("from {old}")));
    if f.untracked {
        parts.push("untracked".into());
    }
    if f.binary {
        parts.push("binary".into());
    }
    parts.extend(f.mode.as_ref().map(|(a, b)| format!("mode {} → {}", short(a), short(b))));
    if f.clipped {
        parts.push(if f.patch.is_empty() { "too large to show" } else { "cut short" }.into());
    }
    parts.join(" · ")
}

/// Icon and color for a change's state.
fn state_mark(state: &ChangeState, pal: &tokens::Palette) -> (&'static str, Hsla) {
    match state {
        ChangeState::Pending { .. } => ("circle-dot", pal.warning),
        ChangeState::Running => ("loader-circle", pal.brand),
        ChangeState::Applied => ("circle-check", pal.success),
        ChangeState::Rejected => ("circle-slash", pal.text_faint),
        ChangeState::Failed => ("circle-x", pal.danger),
    }
}

/// Icon and color for a section: what happened to a repo file, or the state of an edit.
fn section_mark(s: &Section, pal: &tokens::Palette) -> (&'static str, Hsla) {
    match &s.repo {
        Some(r) => match r.status {
            GitFileStatus::Added => ("file-plus", pal.success),
            GitFileStatus::Deleted => ("file-minus", pal.danger),
            GitFileStatus::Renamed => ("file-symlink", pal.text_muted),
            GitFileStatus::Modified => ("file-pen", pal.text_muted),
        },
        None => state_mark(&s.state, pal),
    }
}

fn state_label(state: &ChangeState) -> &'static str {
    match state {
        ChangeState::Pending { .. } => "Waiting",
        ChangeState::Running => "Applying",
        ChangeState::Applied => "Applied",
        ChangeState::Rejected => "Rejected",
        ChangeState::Failed => "Failed",
    }
}

impl Render for ChangesPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let pal = tokens::p(cx);
        let Some(session) = self.host.session(self.id, cx) else { return div().into_any_element() };
        let project = session.meta.cwd().to_path_buf();
        let mode = session.meta.permission_mode;
        let agent = session.meta.agent;
        let source = source_of(&session.meta, self.in_repo, self.all);
        let switch = switchable(&session.meta, self.in_repo);
        let summary = self.summary;
        if let Some(accept) = self.dev_review.take_if(|_| summary.pending > 0) {
            cx.defer_in(window, move |this, window, cx| this.respond_all(accept, window, cx));
        }
        let by_label: HashMap<SharedString, Section> = self.sections.iter().map(|s| (s.label.clone(), s.clone())).collect();
        let weak = cx.entity().downgrade();
        let header_project = project.clone();

        let body = if !self.built {
            div().flex_1().into_any_element()
        } else if self.sections.is_empty() {
            let empty = match (source, &self.error) {
                (Source::Repo, Some(e)) => empty_state("triangle-alert", "Couldn't read this checkout", e.clone(), cx),
                (Source::Repo, None) => empty_state(
                    "file-diff",
                    "No changes",
                    format!("Nothing differs from {} in this checkout.", self.against.as_deref().unwrap_or("its last commit")),
                    cx,
                ),
                (Source::Agent, _) => empty_state("file-diff", "No file changes yet", "Edits the agent makes in this chat will appear here.", cx),
            };
            div().flex_1().flex().items_center().justify_center().child(empty).into_any_element()
        } else {
            let diff = styled(Diff::new(&self.diff)).border_0().render_header(move |file: &DiffFile, _, cx: &mut App| {
                let pal = tokens::p(cx);
                let Some(s) = by_label.get(file.path()).cloned() else { return div().into_any_element() };
                let (ic, color) = section_mark(&s, &pal);
                let folder = s.folder(&header_project);
                let key = s.label.clone();
                let actions = s.accept.is_some() || s.reject.is_some();
                let session = s.session;
                let (accept, reject) = (s.accept.clone(), s.reject.clone());
                let (w1, w2) = (weak.clone(), weak.clone());
                let mark = s.repo.clone();
                h_flex()
                    .w_full()
                    .min_w_0()
                    .h(sz(28.))
                    .pr(sz(22.))
                    .gap(sz(8.))
                    .items_center()
                    .child(icon(ic).flex_none().size(sz(14.)).text_color(color))
                    .child(div().min_w_0().truncate().text_size(sz(tokens::text::BASE)).font_weight(FontWeight::MEDIUM).child(s.name()))
                    .child(div().flex_1().min_w_0().truncate().text_size(sz(tokens::text::XS)).text_color(pal.text_faint).child(folder))
                    .when_some(mark.clone().filter(|m| !m.note.is_empty()), |d, m| d.child(div().min_w_0().truncate().text_size(sz(tokens::text::XS)).text_color(pal.text_muted).child(m.note)))
                    .child(stat_label(s.stats, &pal))
                    .when_some(mark, |d, m| {
                        d.child(div().flex_none().text_size(sz(tokens::text::XS)).text_color(pal.text_faint).child(if m.by_agent { "Agent edit" } else { "Other" }))
                    })
                    .when(!actions && s.repo.is_none(), |d| d.child(div().flex_none().text_size(sz(tokens::text::XS)).text_color(color).child(state_label(&s.state))))
                    .when_some(reject, |d, choice| {
                        d.child(Button::new(ElementId::Name(format!("reject-{key}").into())).ghost().xsmall().tappable().label("Reject").on_click(move |_, window, cx| {
                            cx.stop_propagation();
                            if let Some(p) = w1.upgrade() {
                                p.update(cx, |p, cx| p.respond(session, &choice, window, cx));
                            }
                        }))
                    })
                    .when_some(accept, |d, choice| {
                        d.child(Button::new(ElementId::Name(format!("accept-{key}").into())).primary().xsmall().tappable().label("Accept").on_click(move |_, window, cx| {
                            cx.stop_propagation();
                            if let Some(p) = w2.upgrade() {
                                p.update(cx, |p, cx| p.respond(session, &choice, window, cx));
                            }
                        }))
                    })
                    .into_any_element()
            });
            div().flex_1().min_h_0().child(diff).into_any_element()
        };
        let omitted = self.omitted;

        v_flex()
            .size_full()
            .bg(pal.bg)
            .child(self.render_header(summary, source, switch, cx))
            .when(summary.pending > 0, |d| d.child(self.render_review_bar(summary.pending, cx)))
            .when(self.sections.len() > 1, |d| d.child(self.render_file_list(&project, cx)))
            .child(body)
            .when(omitted > 0, |d| {
                d.child(
                    div()
                        .flex_none()
                        .px(sz(16.))
                        .py(sz(6.))
                        .border_t_1()
                        .border_color(pal.border)
                        .text_size(sz(tokens::text::XS))
                        .text_color(pal.text_faint)
                        .child(format!("{omitted} more changed file{} aren't shown.", if omitted == 1 { "" } else { "s" })),
                )
            })
            .child(self.render_mode_note(agent, mode, cx))
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::{build_repo, parse_repo_file};
    use mothr_core::{ChangeState, FileChange, FileDiff, GitChanges, GitFile, GitFileStatus, SessionId};
    use std::path::Path;
    use std::process::Command;

    fn git(dir: &Path, args: &[&str]) {
        let out = Command::new("git").arg("-C").arg(dir).args(args).output().unwrap();
        assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
    }

    /// Every shape of change the repo reports is a patch the kit parses, with the path the
    /// section is looked up by.
    #[test]
    fn the_kit_shows_every_file_the_repo_reports() {
        let t = tempfile::tempdir().unwrap();
        let repo = t.path();
        git(repo, &["init", "-b", "main"]);
        for (k, v) in [("user.name", "T"), ("user.email", "t@example.com"), ("commit.gpgsign", "false")] {
            git(repo, &["config", k, v]);
        }
        let write = |name: &str, body: &[u8]| {
            std::fs::create_dir_all(repo.join(name).parent().unwrap()).unwrap();
            std::fs::write(repo.join(name), body).unwrap();
        };
        write("edit.rs", b"a\nb\nc\n");
        write("gone.rs", b"x\n");
        write("move.rs", b"one\ntwo\nthree\nfour\nfive\n");
        write("pic.bin", &[0, 1, 2]);
        write("run.sh", b"echo\n");
        write("my notes é.txt", b"hi\n");
        git(repo, &["add", "-A"]);
        git(repo, &["commit", "-m", "first"]);
        write("edit.rs", b"a\nB\nc\nd\n");
        std::fs::remove_file(repo.join("gone.rs")).unwrap();
        git(repo, &["mv", "move.rs", "moved.rs"]);
        write("pic.bin", &[9, 0, 0]);
        write("new/out.rs", b"fn main() {}\n");
        write("new/empty.txt", b"");
        write("new/blob.bin", &[0, 255, 0]);
        write("new/no newline.txt", b"last line");
        write("my notes é.txt", b"changed\n");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            std::fs::set_permissions(repo.join("run.sh"), std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        let changes = mothr_git::changes::changes(repo, None, mothr_git::changes::Options { patches: true, only: None }).unwrap();
        assert!(changes.files.len() >= 10, "{:?}", changes.files.iter().map(|f| &f.path).collect::<Vec<_>>());
        for f in &changes.files {
            let file = parse_repo_file(f).unwrap_or_else(|| panic!("{} didn't parse:\n{}", f.path, f.patch));
            assert_eq!(file.path().as_ref() as &str, f.path, "{}", f.patch);
        }
        // Also a patch cut inside a hunk, and a file with no patch at all.
        let long = GitFile {
            path: "long.txt".into(),
            old_path: None,
            status: GitFileStatus::Added,
            added: 5,
            removed: 0,
            binary: false,
            untracked: true,
            mode: None,
            clipped: true,
            patch: "diff --git a/long.txt b/long.txt\nnew file mode 100644\n--- /dev/null\n+++ b/long.txt\n@@ -0,0 +1,5 @@\n+1\n+2\n".into(),
        };
        assert!(parse_repo_file(&long).is_some());
        assert!(parse_repo_file(&GitFile { patch: String::new(), ..long }).is_some());
    }

    fn listed(path: &str) -> GitFile {
        GitFile { path: path.into(), old_path: None, status: GitFileStatus::Modified, added: 2, removed: 1, binary: false, untracked: false, mode: None, clipped: false, patch: String::new() }
    }

    #[test]
    fn edits_waiting_for_a_decision_come_first_and_files_are_told_apart() {
        let cwd = Path::new("/work/app");
        let edit = |path: &str, state| (SessionId::nil(), FileChange { id: path.into(), diffs: vec![FileDiff { path: cwd.join(path), old_text: Some("x\n".into()), new_text: "y\n".into(), start_line: None }], state });
        let waiting = ChangeState::Pending { permission_id: "p".into(), options: vec![] };
        let changes = vec![edit("a.rs", ChangeState::Applied), edit("c.rs", waiting), edit("d.rs", ChangeState::Rejected)];
        let repo = GitChanges { against: "main".into(), worktree: true, files: vec![listed("a.rs"), listed("b.rs")], omitted: 3 };

        let built = build_repo(cwd, Ok(repo), changes);
        let paths: Vec<String> = built.sections.iter().map(|s| s.path.strip_prefix(cwd).unwrap().display().to_string()).collect();
        // The waiting edit isn't on disk, so it only exists here; the rejected one is nowhere.
        assert_eq!(paths, ["c.rs", "a.rs", "b.rs"]);
        assert!(built.sections[0].accept.is_none() && built.sections[0].repo.is_none(), "no accept without a permission option, and not a repo file");
        let marks: Vec<bool> = built.sections.iter().filter_map(|s| s.repo.as_ref().map(|r| r.by_agent)).collect();
        assert_eq!(marks, [true, false], "a.rs went through the edit tool, b.rs didn't");
        assert_eq!((built.summary.files, built.summary.pending, built.summary.stats.added, built.summary.stats.removed), (5, 1, 4, 2));
        assert_eq!((built.against.as_deref(), built.omitted), (Some("main"), 3));
    }

    #[test]
    fn a_checkout_that_cant_be_read_says_so() {
        let built = build_repo(Path::new("/work/app"), Err("not a git repository".into()), vec![]);
        assert!(built.sections.is_empty());
        assert_eq!(built.error.as_deref(), Some("not a git repository"));
    }
}
