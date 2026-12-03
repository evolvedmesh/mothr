//! The git graph: a repo's history as lanes and commits, with the details and diffs of a commit
//! and the usual git actions on a right-click. It refreshes itself when the repo changes, and
//! fetches when it opens (at most every [`FETCH_COOLDOWN`] per repo).

use super::kit::*;
use super::tokens::{self, sz};
use crate::store::{Store, StoreEvent};
use gpui_kit::component::{
    Disableable as _, Selectable as _, Sizable as _,
    button::{Button, ButtonVariants as _},
    diff::{Diff, DiffFile, DiffState},
    h_flex,
    input::{Input, InputEvent, InputState},
    menu::{ContextMenuExt as _, DropdownMenu as _, PopupMenuItem},
    spinner::Spinner,
    v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use mothr_core::NoticeLevel;
use mothr_git::{Action, Commit, Details, FileChange, FileStatus, Filter, GraphRow, PatchOf, RefKind, ResetMode, Snapshot};
use parking_lot::Mutex;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::LazyLock;
use std::time::{Duration, Instant};

/// How often a repo may be fetched, however it is asked for: the button, opening the graph or
/// reopening it.
pub const FETCH_COOLDOWN: Duration = Duration::from_secs(30);
/// Commits loaded first, and added by "Load more".
const PAGE: usize = 300;
const ROW_H: f32 = 28.;
const LANE_W: f32 = 16.;
const MAX_LANES: usize = 14;

static LAST_FETCH: LazyLock<Mutex<HashMap<PathBuf, Instant>>> = LazyLock::new(Default::default);

/// How long until `repo` may be fetched again (None: now).
fn fetch_wait(repo: &PathBuf) -> Option<Duration> {
    let last = *LAST_FETCH.lock().get(repo)?;
    FETCH_COOLDOWN.checked_sub(last.elapsed()).filter(|d| !d.is_zero())
}

pub enum GitGraphEvent {
    /// Close the panel it is shown in.
    Close,
    /// Switch between the side panel and the full area.
    ToggleFull,
}

impl EventEmitter<GitGraphEvent> for GitGraph {}

/// What a click on a row selected.
#[derive(Clone, PartialEq)]
enum Selected {
    Uncommitted,
    Commit(String),
}

/// A question asked under the toolbar before something happens.
enum Prompt {
    Confirm { action: Action, text: String },
    Name { branch: bool, at: String, input: Entity<InputState> },
}

/// The files of the selected commit (or of a comparison), and the diff of one of them.
struct Panel {
    title: String,
    details: Option<Details>,
    files: Vec<FileChange>,
    loading: bool,
    error: Option<String>,
    open: Option<OpenFile>,
}

struct OpenFile {
    change: FileChange,
    state: Option<Entity<DiffState>>,
    error: Option<String>,
}

pub struct GitGraph {
    store: Entity<Store>,
    repo: PathBuf,
    name: String,
    /// In a side panel (with close and expand buttons), or taking a whole page.
    panel: bool,
    full: bool,
    snap: Snapshot,
    filter: Filter,
    loaded: bool,
    loading: bool,
    /// A change came in while loading: load again after.
    stale: bool,
    error: Option<String>,
    selected: Option<Selected>,
    compare: Option<String>,
    detail: Option<Panel>,
    prompt: Option<Prompt>,
    busy: Option<String>,
    fetching: bool,
    search: Entity<InputState>,
    query: String,
    matches: Vec<usize>,
    match_at: usize,
    scroll: UniformListScrollHandle,
    _watch: Option<notify::RecommendedWatcher>,
    _tasks: Vec<Task<()>>,
    _subs: Vec<Subscription>,
}

impl GitGraph {
    pub fn new(store: Entity<Store>, repo: PathBuf, panel: bool, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let search = cx.new(|cx| InputState::new(window, cx).placeholder("Find a commit, author or hash"));
        let subs = vec![cx.subscribe_in(&search, window, |this, input, ev: &InputEvent, _, cx| match ev {
            InputEvent::Change => {
                this.query = input.read(cx).value().to_string();
                this.find(cx);
            }
            InputEvent::PressEnter { .. } => this.next_match(cx),
            _ => {}
        })];
        let name = repo.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let mut this = Self {
            store,
            repo: repo.clone(),
            name,
            panel,
            full: false,
            snap: Snapshot::default(),
            filter: Filter { limit: PAGE, ..Default::default() },
            loaded: false,
            loading: false,
            stale: false,
            error: None,
            selected: None,
            compare: None,
            detail: None,
            prompt: None,
            busy: None,
            fetching: false,
            search,
            query: String::new(),
            matches: vec![],
            match_at: 0,
            scroll: UniformListScrollHandle::new(),
            _watch: None,
            _tasks: vec![],
            _subs: subs,
        };
        this.reload(cx);
        this.watch_repo(cx);
        // Fetch when it opens, if the cooldown allows.
        this.fetch(false, cx);
        this
    }

    pub fn set_full(&mut self, full: bool, cx: &mut Context<Self>) {
        self.full = full;
        cx.notify();
    }

    // ------------------------------------------------------------------ loading

    fn reload(&mut self, cx: &mut Context<Self>) {
        if self.loading {
            self.stale = true;
            return;
        }
        self.loading = true;
        let (repo, filter) = (self.repo.clone(), self.filter.clone());
        let task = cx.spawn(async move |this, cx| {
            let result = cx.background_executor().spawn(async move { mothr_git::snapshot(&repo, &filter) }).await;
            let _ = this.update(cx, |this, cx| {
                this.loading = false;
                this.loaded = true;
                match result {
                    Ok(snap) => {
                        this.error = None;
                        this.snap = snap;
                        this.find(cx);
                        // The selected commit may be gone (a reset, a deleted branch).
                        if let Some(Selected::Commit(h)) = &this.selected
                            && !this.snap.commits.iter().any(|c| &c.hash == h)
                        {
                            this.selected = None;
                            this.detail = None;
                        }
                        // The uncommitted row may have gone, or appeared.
                        if this.selected == Some(Selected::Uncommitted) && this.snap.uncommitted.files == 0 {
                            this.selected = None;
                            this.detail = None;
                        }
                    }
                    Err(e) => this.error = Some(e.to_string()),
                }
                // Developer hook (MOTHR_DEV_GRAPH=select): the newest commit and its first file, for screenshots.
                if this.selected.is_none() && std::env::var("MOTHR_DEV_GRAPH").is_ok_and(|v| v == "select") && let Some(c) = this.snap.commits.get(3) {
                    this.select(Selected::Commit(c.hash.clone()), false, cx);
                }
                cx.notify();
                if std::mem::take(&mut this.stale) {
                    this.reload(cx);
                }
            });
        });
        self._tasks.push(task);
    }

    /// Reload whenever the repo changes underneath (commits, checkouts, fetches, edits).
    fn watch_repo(&mut self, cx: &mut Context<Self>) {
        match mothr_git::watch(&self.repo) {
            Ok((watcher, rx)) => {
                self._watch = Some(watcher);
                let task = cx.spawn(async move |this, cx| {
                    while rx.recv().await.is_ok() {
                        if this.update(cx, |this, cx| this.reload(cx)).is_err() {
                            break;
                        }
                    }
                });
                self._tasks.push(task);
            }
            Err(e) => tracing::warn!("can't watch {}: {e}", self.repo.display()),
        }
    }

    fn toast(&self, level: NoticeLevel, text: String, cx: &mut Context<Self>) {
        self.store.update(cx, |_, cx| cx.emit(StoreEvent::Toast(level, text)));
    }

    /// `git fetch`, unless one ran lately for this repo (`user`: someone asked, so say why not).
    fn fetch(&mut self, user: bool, cx: &mut Context<Self>) {
        if self.fetching {
            return;
        }
        if let Some(wait) = fetch_wait(&self.repo) {
            if user {
                self.toast(NoticeLevel::Info, format!("Fetched a moment ago. Again in {}s.", wait.as_secs() + 1), cx);
            }
            return;
        }
        self.fetching = true;
        LAST_FETCH.lock().insert(self.repo.clone(), Instant::now());
        let repo = self.repo.clone();
        let task = cx.spawn(async move |this, cx| {
            let result = cx.background_executor().spawn(async move { mothr_git::fetch(&repo) }).await;
            let _ = this.update(cx, |this, cx| {
                this.fetching = false;
                if let Err(e) = result {
                    // No remote, offline, or it needs a login: the history on disk still shows.
                    if user {
                        this.toast(NoticeLevel::Warning, format!("Fetch failed: {e}"), cx);
                    }
                }
                this.reload(cx);
                cx.notify();
            });
            // The button comes back when the cooldown ends.
            cx.background_executor().timer(FETCH_COOLDOWN + Duration::from_millis(200)).await;
            let _ = this.update(cx, |_, cx| cx.notify());
        });
        self._tasks.push(task);
        cx.notify();
    }

    fn set_branch(&mut self, branch: Option<String>, cx: &mut Context<Self>) {
        self.filter.branch = branch;
        self.filter.limit = PAGE;
        self.reload(cx);
    }

    fn load_more(&mut self, cx: &mut Context<Self>) {
        self.filter.limit += PAGE;
        self.reload(cx);
    }

    // ------------------------------------------------------------------ search

    fn find(&mut self, cx: &mut Context<Self>) {
        let q = self.query.trim().to_lowercase();
        self.matches = if q.is_empty() {
            vec![]
        } else {
            self.snap
                .commits
                .iter()
                .enumerate()
                .filter(|(_, c)| c.hash.starts_with(&q) || c.subject.to_lowercase().contains(&q) || c.author.to_lowercase().contains(&q) || c.refs.iter().any(|r| r.name.to_lowercase().contains(&q)))
                .map(|(i, _)| i)
                .collect()
        };
        self.match_at = 0;
        cx.notify();
    }

    fn next_match(&mut self, cx: &mut Context<Self>) {
        if self.matches.is_empty() {
            return;
        }
        self.match_at = (self.match_at + 1) % self.matches.len();
        let ix = self.matches[self.match_at];
        self.scroll.scroll_to_item(ix + self.offset(), ScrollStrategy::Center);
        cx.notify();
    }

    // ------------------------------------------------------------------ selection

    /// Rows above the commits: the uncommitted changes.
    fn offset(&self) -> usize {
        usize::from(self.snap.uncommitted.files > 0)
    }

    fn select(&mut self, what: Selected, compare: bool, cx: &mut Context<Self>) {
        let repo = self.repo.clone();
        if compare && let (Some(Selected::Commit(a)), Selected::Commit(b)) = (self.selected.clone(), what.clone()) {
            // Two commits: what changed from the first to the second.
            self.compare = Some(b.clone());
            let (older, newer) = self.order(&a, &b);
            self.detail = Some(Panel { title: format!("{} … {}", short(&older), short(&newer)), details: None, files: vec![], loading: true, error: None, open: None });
            let task = cx.spawn(async move |this, cx| {
                let files = cx.background_executor().spawn(async move { mothr_git::compare(&repo, &older, &newer) }).await;
                let _ = this.update(cx, |this, cx| this.fill_panel(files, None, cx));
            });
            self._tasks.push(task);
            cx.notify();
            return;
        }
        self.compare = None;
        self.selected = Some(what.clone());
        match what {
            Selected::Uncommitted => {
                self.detail = Some(Panel { title: "Uncommitted changes".into(), details: None, files: vec![], loading: true, error: None, open: None });
                let task = cx.spawn(async move |this, cx| {
                    let files = cx.background_executor().spawn(async move { mothr_git::uncommitted_files(&repo) }).await;
                    let _ = this.update(cx, |this, cx| this.fill_panel(files, None, cx));
                });
                self._tasks.push(task);
            }
            Selected::Commit(hash) => {
                self.detail = Some(Panel { title: short(&hash), details: None, files: vec![], loading: true, error: None, open: None });
                let task = cx.spawn(async move |this, cx| {
                    let d = cx.background_executor().spawn(async move { mothr_git::details(&repo, &hash) }).await;
                    let _ = this.update(cx, |this, cx| match d {
                        Ok(d) => {
                            let files = d.files.clone();
                            this.fill_panel(Ok(files), Some(d), cx);
                        }
                        Err(e) => this.fill_panel(Err(e), None, cx),
                    });
                });
                self._tasks.push(task);
            }
        }
        cx.notify();
    }

    /// The older of two commits first, by their place in the history (newest first).
    fn order(&self, a: &str, b: &str) -> (String, String) {
        let pos = |h: &str| self.snap.commits.iter().position(|c| c.hash == h).unwrap_or(usize::MAX);
        if pos(a) > pos(b) { (a.to_string(), b.to_string()) } else { (b.to_string(), a.to_string()) }
    }

    fn fill_panel(&mut self, files: anyhow::Result<Vec<FileChange>>, details: Option<Details>, cx: &mut Context<Self>) {
        let mut first = None;
        if let Some(p) = &mut self.detail {
            p.loading = false;
            match files {
                Ok(f) => {
                    first = f.first().cloned();
                    (p.files, p.details) = (f, details)
                }
                Err(e) => p.error = Some(e.to_string()),
            }
        }
        if let Some(f) = first.filter(|_| std::env::var("MOTHR_DEV_GRAPH").is_ok_and(|v| v == "select")) {
            self.open_file(f, cx);
        }
        cx.notify();
    }

    fn open_file(&mut self, change: FileChange, cx: &mut Context<Self>) {
        let Some(panel) = &mut self.detail else { return };
        panel.open = Some(OpenFile { change: change.clone(), state: None, error: None });
        let repo = self.repo.clone();
        let what = match (&self.selected, &self.compare) {
            (Some(Selected::Uncommitted), _) => (None, None),
            (Some(Selected::Commit(a)), Some(b)) => {
                let (o, n) = self.order(a, b);
                (Some(o), Some(n))
            }
            (Some(Selected::Commit(h)), None) => (Some(h.clone()), None),
            _ => return,
        };
        let task = cx.spawn(async move |this, cx| {
            let c = change.clone();
            let patch = cx
                .background_executor()
                .spawn(async move {
                    match &what {
                        (None, _) => mothr_git::file_patch(&repo, PatchOf::WorkingTree, &c),
                        (Some(h), None) => mothr_git::file_patch(&repo, PatchOf::Commit(h), &c),
                        (Some(a), Some(b)) => mothr_git::file_patch(&repo, PatchOf::Between(a, b), &c),
                    }
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                let Some(open) = this.detail.as_mut().and_then(|p| p.open.as_mut()).filter(|o| o.change == change) else { return };
                match patch {
                    Ok(p) if p.trim().is_empty() => open.error = Some(if change.binary { "Binary file".into() } else { "No textual changes".into() }),
                    Ok(p) => match DiffFile::parse(&p) {
                        Ok(files) => open.state = Some(cx.new(|cx| DiffState::new(files, cx))),
                        Err(e) => open.error = Some(format!("Can't show this diff: {e}")),
                    },
                    Err(e) => open.error = Some(e.to_string()),
                }
                cx.notify();
            });
        });
        self._tasks.push(task);
        cx.notify();
    }

    // ------------------------------------------------------------------ actions

    /// Run an action (after asking, if it can lose work).
    fn act(&mut self, action: Action, cx: &mut Context<Self>) {
        if action.destructive() {
            let text = describe(&action, &self.snap);
            self.prompt = Some(Prompt::Confirm { action, text });
            cx.notify();
        } else {
            self.perform(action, cx);
        }
    }

    fn perform(&mut self, action: Action, cx: &mut Context<Self>) {
        if matches!(action, Action::Fetch) {
            return self.fetch(true, cx);
        }
        self.prompt = None;
        self.busy = Some(describe(&action, &self.snap));
        let repo = self.repo.clone();
        let task = cx.spawn(async move |this, cx| {
            let result = cx.background_executor().spawn(async move { mothr_git::perform(&repo, &action) }).await;
            let _ = this.update(cx, |this, cx| {
                this.busy = None;
                match result {
                    Ok(out) if !out.is_empty() => this.toast(NoticeLevel::Info, out.lines().next().unwrap_or("Done").to_string(), cx),
                    Ok(_) => {}
                    Err(e) => this.toast(NoticeLevel::Error, e.to_string(), cx),
                }
                this.reload(cx);
                cx.notify();
            });
        });
        self._tasks.push(task);
        cx.notify();
    }

    fn ask_name(&mut self, branch: bool, at: String, window: &mut Window, cx: &mut Context<Self>) {
        let input = cx.new(|cx| InputState::new(window, cx).placeholder(if branch { "New branch name" } else { "New tag name" }));
        self._subs.push(cx.subscribe(&input, |this, _, ev: &InputEvent, cx| {
            if let InputEvent::PressEnter { .. } = ev {
                this.confirm_prompt(cx);
            }
        }));
        input.update(cx, |i, cx| i.focus(window, cx));
        self.prompt = Some(Prompt::Name { branch, at, input });
        cx.notify();
    }

    fn confirm_prompt(&mut self, cx: &mut Context<Self>) {
        match self.prompt.take() {
            Some(Prompt::Confirm { action, .. }) => self.perform(action, cx),
            Some(Prompt::Name { branch, at, input }) => {
                let name = input.read(cx).value().trim().to_string();
                if name.is_empty() {
                    self.prompt = Some(Prompt::Name { branch, at, input });
                    return;
                }
                self.perform(if branch { Action::CreateBranch { name, at, checkout: true } } else { Action::CreateTag { name, at } }, cx)
            }
            None => {}
        }
        cx.notify();
    }
}

fn short(hash: &str) -> String {
    hash.chars().take(7).collect()
}

/// A sentence for an action, for the confirmation and the busy line.
fn describe(action: &Action, snap: &Snapshot) -> String {
    let here = snap.branch.clone().unwrap_or_else(|| "the checked-out commit".into());
    match action {
        Action::Checkout(t) => format!("Checking out {}…", short(t)),
        Action::CreateBranch { name, .. } => format!("Creating branch {name}…"),
        Action::DeleteBranch { name, force } => format!("Delete branch {name}{}? Commits only on it can be lost.", if *force { " (forced)" } else { "" }),
        Action::Merge(t) => format!("Merging {t} into {here}…"),
        Action::Rebase(t) => format!("Rebase {here} onto {t}? It rewrites {here}'s commits."),
        Action::CherryPick(h) => format!("Cherry-picking {}…", short(h)),
        Action::Revert(h) => format!("Reverting {}…", short(h)),
        Action::Reset { to, mode: ResetMode::Hard } => format!("Hard reset {here} to {}? Uncommitted changes and later commits are discarded.", short(to)),
        Action::Reset { to, .. } => format!("Resetting {here} to {}…", short(to)),
        Action::CreateTag { name, .. } => format!("Creating tag {name}…"),
        Action::DeleteTag(t) => format!("Delete tag {t}?"),
        Action::Fetch => "Fetching…".into(),
        Action::Pull => "Pulling…".into(),
        Action::PushBranch(b) => format!("Push {b} to origin?"),
    }
}

// ---------------------------------------------------------------------------- painting

fn lane_colors(pal: &tokens::Palette) -> [Hsla; 8] {
    [pal.brand, pal.success, pal.warning, pal.danger, pal.info, pal.ansi[5], pal.ansi[6], pal.ansi[13]]
}

/// A line from `a` to `b`; a bend is a smooth S.
fn stroke(window: &mut Window, a: Point<Pixels>, b: Point<Pixels>, color: Hsla) {
    let mut path = PathBuilder::stroke(sz(1.8));
    path.move_to(a);
    if (a.x - b.x).abs() < px(0.5) {
        path.line_to(b);
    } else {
        let dy = (b.y - a.y) * 0.55;
        path.cubic_bezier_to(b, point(a.x, a.y + dy), point(b.x, b.y - dy));
    }
    if let Ok(p) = path.build() {
        window.paint_path(p, color);
    }
}

fn paint_row(bounds: Bounds<Pixels>, row: &GraphRow, parents: usize, head: bool, pal: &tokens::Palette, window: &mut Window) {
    let colors = lane_colors(pal);
    let lane_w = sz(LANE_W);
    let x = |col: usize| bounds.origin.x + lane_w * (col.min(MAX_LANES - 1) as f32 + 0.5);
    let (top, mid, bottom) = (bounds.origin.y, bounds.origin.y + bounds.size.height / 2., bounds.origin.y + bounds.size.height);
    let color = |c: u8| colors[c as usize % colors.len()];
    for l in &row.pass {
        stroke(window, point(x(l.col), top), point(x(l.col), bottom), color(l.color));
    }
    for l in &row.up {
        stroke(window, point(x(l.col), top), point(x(row.node), mid), color(l.color));
    }
    for l in &row.down {
        stroke(window, point(x(row.node), mid), point(x(l.col), bottom), color(l.color));
    }
    let (cx, r) = (x(row.node), sz(4.5));
    let c = color(row.color);
    if head {
        let ring = r + sz(2.5);
        window.paint_quad(fill(Bounds::new(point(cx - ring, mid - ring), size(ring * 2., ring * 2.)), pal.text).corner_radii(ring));
        window.paint_quad(fill(Bounds::new(point(cx - ring + sz(1.5), mid - ring + sz(1.5)), size((ring - sz(1.5)) * 2., (ring - sz(1.5)) * 2.)), pal.bg).corner_radii(ring));
    }
    window.paint_quad(fill(Bounds::new(point(cx - r, mid - r), size(r * 2., r * 2.)), c).corner_radii(r));
    if parents > 1 {
        // A merge is a hollow node.
        let inner = r - sz(1.8);
        window.paint_quad(fill(Bounds::new(point(cx - inner, mid - inner), size(inner * 2., inner * 2.)), pal.bg).corner_radii(inner));
    }
}

fn format_time(t: i64) -> String {
    chrono::DateTime::from_timestamp(t, 0).map(|d| d.with_timezone(&chrono::Local).format("%b %d, %Y %H:%M").to_string()).unwrap_or_default()
}

// ---------------------------------------------------------------------------- rendering

impl Render for GitGraph {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let pal = tokens::p(cx);
        let rows = self.offset() + self.snap.commits.len() + usize::from(self.snap.more);
        let lanes = self.snap.rows.iter().map(|r| r.cols).max().unwrap_or(1).clamp(1, MAX_LANES);
        let graph_w = sz(lanes as f32 * LANE_W + 10.);
        let body = if !self.loaded {
            div().flex_1().flex().items_center().justify_center().child(Spinner::new()).into_any_element()
        } else if let Some(e) = &self.error {
            empty_state("git-graph", "Can't read this repo", e.clone(), cx).flex_1().into_any_element()
        } else if rows == 0 {
            empty_state("git-graph", "No commits yet", "Commit something and it shows up here.", cx).flex_1().into_any_element()
        } else {
            v_flex()
                .flex_1()
                .min_h_0()
                .child(
                    h_flex()
                        .flex_none()
                        .h(sz(26.))
                        .px(sz(12.))
                        .items_center()
                        .border_b_1()
                        .border_color(pal.border)
                        .text_size(sz(tokens::text::XS))
                        .text_color(pal.text_faint)
                        .child(div().w(graph_w).flex_none().child("Graph"))
                        .child(div().flex_1().child("Description"))
                        .child(div().w(sz(130.)).flex_none().child("Date"))
                        .child(div().w(sz(110.)).flex_none().child("Author"))
                        .child(div().w(sz(60.)).flex_none().child("Commit")),
                )
                .child(
                    uniform_list(
                        "git-rows",
                        rows,
                        cx.processor(move |this, range: std::ops::Range<usize>, _window, cx| range.map(|ix| this.render_row(ix, graph_w, cx)).collect::<Vec<_>>()),
                    )
                    .track_scroll(&self.scroll)
                    .flex_1(),
                )
                .into_any_element()
        };
        let detail = self.detail.is_some().then(|| self.render_detail(cx));
        v_flex()
            .size_full()
            .bg(pal.bg)
            .child(self.render_toolbar(cx))
            .when_some(self.render_prompt(cx), |d, p| d.child(p))
            .child(body)
            .when_some(detail, |d, p| d.child(p))
    }
}

impl GitGraph {
    fn render_toolbar(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let pal = tokens::p(cx);
        let me = cx.entity().downgrade();
        let branches = self.snap.branches.clone();
        let current = self.filter.branch.clone();
        let label = current.clone().unwrap_or_else(|| "All branches".into());
        let wait = fetch_wait(&self.repo);
        let can_fetch = !self.fetching && wait.is_none() && !self.snap.remotes.is_empty();
        let fetch_tip = if self.snap.remotes.is_empty() {
            "No remotes to fetch from".to_string()
        } else if self.fetching {
            "Fetching…".to_string()
        } else if let Some(w) = wait {
            format!("Fetched a moment ago. Again in {}s", w.as_secs() + 1)
        } else {
            "Fetch from the remotes".to_string()
        };
        let (remotes, tags) = (self.filter.remotes, self.filter.tags);
        let (m1, m2, m3, m4, m5) = (me.clone(), me.clone(), me.clone(), me.clone(), me.clone());
        let matches = (!self.query.trim().is_empty()).then(|| if self.matches.is_empty() { "No match".to_string() } else { format!("{} of {}", self.match_at + 1, self.matches.len()) });
        h_flex()
            .flex_none()
            .px(sz(12.))
            .py(sz(8.))
            .gap(sz(8.))
            .items_center()
            .border_b_1()
            .border_color(pal.border)
            .child(icon("git-graph").size(sz(15.)).text_color(pal.brand))
            .child(div().font_weight(FontWeight::MEDIUM).child(self.name.clone()))
            .when_some(self.snap.branch.clone(), |d, b| {
                d.child(h_flex().gap(sz(4.)).items_center().text_size(sz(tokens::text::SM)).text_color(pal.text_faint).child(icon("git-branch").size(sz(12.))).child(b))
            })
            .child(div().flex_1())
            .child(
                Button::new("gg-branch").ghost().small().dropdown_caret(true).icon(icon("git-branch")).label(label).dropdown_menu(move |menu, _, _| {
                    let mut menu = menu.item(PopupMenuItem::new("All branches").checked(current.is_none()).on_click({
                        let me = m1.clone();
                        move |_, _, cx| {
                            me.update(cx, |t, cx| t.set_branch(None, cx)).ok();
                        }
                    }));
                    for b in &branches {
                        let (me, name) = (m1.clone(), b.clone());
                        menu = menu.item(PopupMenuItem::new(b.clone()).checked(current.as_deref() == Some(b.as_str())).on_click(move |_, _, cx| {
                            me.update(cx, |t, cx| t.set_branch(Some(name.clone()), cx)).ok();
                        }));
                    }
                    menu
                }),
            )
            .child(
                Button::new("gg-remotes")
                    .ghost()
                    .small()
                    .selected(remotes)
                    .icon(icon("cloud"))
                    .tooltip(if remotes { "Hide remote branches" } else { "Show remote branches" })
                    .on_click(move |_, _, cx| {
                        m2.update(cx, |t, cx| {
                            t.filter.remotes = !t.filter.remotes;
                            t.reload(cx);
                        })
                        .ok();
                    }),
            )
            .child(
                Button::new("gg-tags").ghost().small().selected(tags).icon(icon("tag")).tooltip(if tags { "Hide tags" } else { "Show tags" }).on_click(move |_, _, cx| {
                    m3.update(cx, |t, cx| {
                        t.filter.tags = !t.filter.tags;
                        t.reload(cx);
                    })
                    .ok();
                }),
            )
            .child(div().w(sz(190.)).child(Input::new(&self.search).small().prefix(icon("search").small())))
            .when_some(matches, |d, m| d.child(div().flex_none().text_size(sz(tokens::text::XS)).text_color(pal.text_faint).child(m)))
            .child(
                Button::new("gg-fetch")
                    .ghost()
                    .small()
                    .loading(self.fetching)
                    .disabled(!can_fetch)
                    .icon(icon("cloud-download"))
                    .tooltip(fetch_tip)
                    .on_click(move |_, _, cx| {
                        m4.update(cx, |t, cx| t.fetch(true, cx)).ok();
                    }),
            )
            .child(Button::new("gg-refresh").ghost().small().icon(icon("refresh-cw")).tooltip("Reload").on_click(move |_, _, cx| {
                m5.update(cx, |t, cx| t.reload(cx)).ok();
            }))
            .when(self.panel, |d| {
                let full = self.full;
                d.child(
                    Button::new("gg-full")
                        .ghost()
                        .small()
                        .icon(icon(if full { "minimize-2" } else { "maximize-2" }))
                        .tooltip(if full { "Back to the side" } else { "Full screen" })
                        .on_click(cx.listener(|_, _, _, cx| cx.emit(GitGraphEvent::ToggleFull))),
                )
                .child(Button::new("gg-close").ghost().small().icon(icon("x")).tooltip("Close").on_click(cx.listener(|_, _, _, cx| cx.emit(GitGraphEvent::Close))))
            })
    }

    /// A confirmation or a name to type, or what is running.
    fn render_prompt(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let pal = tokens::p(cx);
        let bar = |child: AnyElement| h_flex().flex_none().px(sz(12.)).py(sz(8.)).gap(sz(10.)).items_center().bg(pal.surface).border_b_1().border_color(pal.border).child(child);
        match (&self.prompt, &self.busy) {
            (Some(Prompt::Confirm { text, .. }), _) => Some(
                bar(div().flex_1().text_size(sz(tokens::text::SM)).child(text.clone()).into_any_element())
                    .child(Button::new("gg-yes").small().danger().label("Do it").on_click(cx.listener(|this, _, _, cx| this.confirm_prompt(cx))))
                    .child(Button::new("gg-no").small().ghost().label("Cancel").on_click(cx.listener(|this, _, _, cx| {
                        this.prompt = None;
                        cx.notify();
                    })))
                    .into_any_element(),
            ),
            (Some(Prompt::Name { branch, at, input }), _) => Some(
                bar(div().text_size(sz(tokens::text::SM)).child(format!("{} at {}", if *branch { "New branch" } else { "New tag" }, short(at))).into_any_element())
                    .child(div().flex_1().child(Input::new(input).small()))
                    .child(Button::new("gg-make").small().primary().label("Create").on_click(cx.listener(|this, _, _, cx| this.confirm_prompt(cx))))
                    .child(Button::new("gg-nomake").small().ghost().label("Cancel").on_click(cx.listener(|this, _, _, cx| {
                        this.prompt = None;
                        cx.notify();
                    })))
                    .into_any_element(),
            ),
            (None, Some(b)) => Some(bar(h_flex().gap(sz(8.)).items_center().child(Spinner::new().small()).child(div().text_size(sz(tokens::text::SM)).text_color(pal.text_muted).child(b.clone())).into_any_element()).into_any_element()),
            (None, None) => None,
        }
    }

    fn render_row(&self, ix: usize, graph_w: Pixels, cx: &mut Context<Self>) -> AnyElement {
        let pal = tokens::p(cx);
        let offset = self.offset();
        if ix < offset {
            return self.render_uncommitted(graph_w, cx);
        }
        let ci = ix - offset;
        let Some(c) = self.snap.commits.get(ci) else {
            return h_flex()
                .id("gg-more")
                .w_full()
                .h(sz(ROW_H))
                .px(sz(12.))
                .items_center()
                .justify_center()
                .cursor_pointer()
                .text_size(sz(tokens::text::SM))
                .text_color(pal.text_muted)
                .hover(|d| d.text_color(pal.text))
                .on_click(cx.listener(|this, _, _, cx| this.load_more(cx)))
                .child("Load more commits")
                .into_any_element();
        };
        let row = self.snap.rows[ci].clone();
        let selected = self.selected == Some(Selected::Commit(c.hash.clone()));
        let compared = self.compare.as_deref() == Some(c.hash.as_str());
        let found = self.matches.contains(&ci);
        let is_head = self.snap.head.as_deref() == Some(c.hash.as_str());
        let hash = c.hash.clone();
        let parents = c.parents.len();
        let palette = pal;
        let menu_commit = c.clone();
        let me = cx.entity().downgrade();
        let snap_branch = self.snap.branch.clone();
        h_flex()
            .id(ElementId::Name(format!("gg-{}", c.hash).into()))
            .w_full()
            .h(sz(ROW_H))
            .px(sz(12.))
            .items_center()
            .cursor_pointer()
            .text_size(sz(tokens::text::SM))
            .when(found, |d| d.bg(pal.warning.opacity(0.08)))
            .when(compared, |d| d.bg(pal.info.opacity(0.14)))
            .when(selected, |d| d.bg(pal.brand_soft))
            .when(!selected && !compared, |d| d.hover(move |d| d.bg(pal.surface_hover)))
            .on_click(cx.listener(move |this, ev: &ClickEvent, _, cx| {
                let compare = ev.modifiers().shift || ev.modifiers().control || ev.modifiers().platform;
                this.select(Selected::Commit(hash.clone()), compare, cx)
            }))
            .child(canvas(|_, _, _| (), move |bounds, _, window, _| paint_row(bounds, &row, parents, is_head, &palette, window)).w(graph_w).h_full().flex_none())
            .child(
                h_flex()
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .gap(sz(6.))
                    .items_center()
                    .children(c.refs.iter().map(|r| ref_chip(r, &pal)))
                    .child(div().min_w_0().truncate().child(c.subject.clone())),
            )
            .child(div().w(sz(130.)).flex_none().text_size(sz(tokens::text::XS)).text_color(pal.text_faint).child(format_time(c.time)))
            .child(div().w(sz(110.)).flex_none().truncate().text_size(sz(tokens::text::XS)).text_color(pal.text_muted).child(c.author.clone()))
            .child(div().w(sz(60.)).flex_none().font_family(tokens::FONT_MONO).text_size(sz(tokens::text::XS)).text_color(pal.text_faint).child(c.short().to_string()))
            .context_menu(move |menu, window, cx| commit_menu(menu, &menu_commit, snap_branch.clone(), me.clone(), window, cx))
            .into_any_element()
    }

    fn render_uncommitted(&self, graph_w: Pixels, cx: &mut Context<Self>) -> AnyElement {
        let pal = tokens::p(cx);
        let selected = self.selected == Some(Selected::Uncommitted);
        let n = self.snap.uncommitted.files;
        // Its dashed stem joins the checked-out commit when that is the newest row.
        let joins = self.snap.rows.first().filter(|_| self.snap.commits.first().map(|c| c.hash.as_str()) == self.snap.head.as_deref()).map(|r| r.node);
        h_flex()
            .id("gg-uncommitted")
            .w_full()
            .h(sz(ROW_H))
            .px(sz(12.))
            .items_center()
            .cursor_pointer()
            .text_size(sz(tokens::text::SM))
            .when(selected, |d| d.bg(pal.brand_soft))
            .when(!selected, |d| d.hover(move |d| d.bg(pal.surface_hover)))
            .on_click(cx.listener(|this, _, _, cx| this.select(Selected::Uncommitted, false, cx)))
            .child(
                canvas(
                    |_, _, _| (),
                    move |bounds, _, window, _| {
                        let x = |col: usize| bounds.origin.x + sz(LANE_W) * (col.min(MAX_LANES - 1) as f32 + 0.5);
                        let col = joins.unwrap_or(0);
                        let (mid, r) = (bounds.origin.y + bounds.size.height / 2., sz(4.5));
                        if joins.is_some() {
                            stroke(window, point(x(col), mid), point(x(col), bounds.origin.y + bounds.size.height), pal.text_faint);
                        }
                        // A hollow node: nothing is recorded yet.
                        window.paint_quad(fill(Bounds::new(point(x(col) - r, mid - r), size(r * 2., r * 2.)), pal.text_faint).corner_radii(r));
                        let inner = r - sz(1.8);
                        window.paint_quad(fill(Bounds::new(point(x(col) - inner, mid - inner), size(inner * 2., inner * 2.)), pal.bg).corner_radii(inner));
                    },
                )
                .w(graph_w)
                .h_full()
                .flex_none(),
            )
            .child(div().flex_1().text_color(pal.text_muted).child(format!("Uncommitted changes ({n})")))
            .into_any_element()
    }

    fn render_detail(&self, cx: &mut Context<Self>) -> AnyElement {
        let pal = tokens::p(cx);
        let Some(p) = &self.detail else { return div().into_any_element() };
        let me = cx.entity().downgrade();
        let header = h_flex()
            .flex_none()
            .px(sz(12.))
            .py(sz(6.))
            .gap(sz(8.))
            .items_center()
            .border_b_1()
            .border_color(pal.border)
            .child(div().font_weight(FontWeight::MEDIUM).font_family(tokens::FONT_MONO).text_size(sz(tokens::text::SM)).child(p.title.clone()))
            .when_some(p.details.as_ref(), |d, det| {
                let hash = det.hash.clone();
                d.child(
                    Button::new("gg-copy-hash")
                        .ghost()
                        .small()
                        .icon(icon("copy"))
                        .tooltip("Copy the full hash")
                        .on_click(move |_, _, cx| cx.write_to_clipboard(ClipboardItem::new_string(hash.clone()))),
                )
            })
            .child(div().flex_1())
            .child(div().text_size(sz(tokens::text::XS)).text_color(pal.text_faint).child(if self.compare.is_some() { "Shift-click another commit to compare" } else { "Shift-click a second commit to compare" }))
            .child(Button::new("gg-detail-close").ghost().small().icon(icon("x")).on_click(cx.listener(|this, _, _, cx| {
                this.detail = None;
                this.selected = None;
                this.compare = None;
                cx.notify();
            })));
        let mut files = v_flex().id("gg-files").w(sz(320.)).flex_none().h_full().overflow_y_scroll().border_r_1().border_color(pal.border).py(sz(4.));
        if p.loading {
            files = files.child(div().p(sz(12.)).child(Spinner::new()));
        }
        if let Some(e) = &p.error {
            files = files.child(div().p(sz(12.)).text_size(sz(tokens::text::SM)).text_color(pal.danger).child(e.clone()));
        }
        if let Some(d) = &p.details {
            files = files.child(
                v_flex()
                    .px(sz(12.))
                    .pb(sz(8.))
                    .gap(sz(2.))
                    .child(div().text_size(sz(tokens::text::SM)).child(d.message.clone()))
                    .child(div().text_size(sz(tokens::text::XS)).text_color(pal.text_faint).child(format!("{} <{}> · {}", d.author, d.email, format_time(d.time))))
                    .when(d.committer != d.author && !d.committer.is_empty(), |x| x.child(div().text_size(sz(tokens::text::XS)).text_color(pal.text_faint).child(format!("Committed by {} · {}", d.committer, format_time(d.commit_time)))))
                    .when(!d.parents.is_empty(), |x| x.child(div().text_size(sz(tokens::text::XS)).font_family(tokens::FONT_MONO).text_color(pal.text_faint).child(format!("Parents {}", d.parents.iter().map(|p| short(p)).collect::<Vec<_>>().join(" ")))))
                    .child(div().h(px(1.)).mt(sz(6.)).bg(pal.border)),
            );
        }
        let open_path = p.open.as_ref().map(|o| o.change.path.clone());
        for (i, f) in p.files.iter().enumerate() {
            let change = f.clone();
            let (tag, tint) = match f.status {
                FileStatus::Added => ("A", pal.success),
                FileStatus::Deleted => ("D", pal.danger),
                FileStatus::Renamed => ("R", pal.info),
                FileStatus::Modified => ("M", pal.warning),
                FileStatus::Other => ("?", pal.text_faint),
            };
            let on = open_path.as_deref() == Some(f.path.as_str());
            files = files.child(
                h_flex()
                    .id(ElementId::Name(format!("gg-file-{i}").into()))
                    .px(sz(12.))
                    .py(sz(3.))
                    .gap(sz(8.))
                    .items_center()
                    .cursor_pointer()
                    .text_size(sz(tokens::text::SM))
                    .when(on, |d| d.bg(pal.brand_soft))
                    .when(!on, |d| d.hover(move |d| d.bg(pal.surface_hover)))
                    .on_click(cx.listener(move |this, _, _, cx| this.open_file(change.clone(), cx)))
                    .child(div().w(sz(12.)).flex_none().text_size(sz(tokens::text::XS)).font_weight(FontWeight::SEMIBOLD).text_color(tint).child(tag))
                    .child(div().flex_1().min_w_0().truncate().child(f.path.clone()))
                    .child(super::diff::stat_label(mothr_core::DiffStats { added: f.added, removed: f.removed }, &pal)),
            );
        }
        if p.files.is_empty() && !p.loading && p.error.is_none() {
            files = files.child(div().p(sz(12.)).text_size(sz(tokens::text::SM)).text_color(pal.text_faint).child("No file changes"));
        }
        let diff = match &p.open {
            None => div().flex_1().flex().items_center().justify_center().text_size(sz(tokens::text::SM)).text_color(pal.text_faint).child("Pick a file to see its changes").into_any_element(),
            Some(o) => match (&o.state, &o.error) {
                (Some(state), _) => div().flex_1().min_w_0().h_full().child(super::diff::styled(Diff::new(state)).border_0()).into_any_element(),
                (None, Some(e)) => div().flex_1().p(sz(16.)).text_size(sz(tokens::text::SM)).text_color(pal.text_muted).child(e.clone()).into_any_element(),
                (None, None) => div().flex_1().flex().items_center().justify_center().child(Spinner::new()).into_any_element(),
            },
        };
        let _ = me;
        v_flex()
            .flex_none()
            .h(sz(320.))
            .border_t_1()
            .border_color(pal.border_strong)
            .bg(pal.surface)
            .child(header)
            .child(h_flex().flex_1().min_h_0().child(files).child(diff))
            .into_any_element()
    }
}

/// The branch, tag and HEAD labels on a commit.
fn ref_chip(r: &mothr_git::RefLabel, pal: &tokens::Palette) -> impl IntoElement + use<> {
    let (tint, icon_name) = match r.kind {
        RefKind::Head => (pal.brand, "git-branch"),
        RefKind::Branch => (pal.success, "git-branch"),
        RefKind::Remote => (pal.info, "cloud"),
        RefKind::Tag => (pal.warning, "tag"),
    };
    h_flex()
        .flex_none()
        .gap(sz(3.))
        .items_center()
        .px(sz(5.))
        .h(sz(18.))
        .rounded(sz(tokens::radius::XS))
        .bg(tint.opacity(if r.kind == RefKind::Head { 0.22 } else { 0.13 }))
        .text_size(sz(tokens::text::XS))
        .text_color(tint)
        .when(r.kind == RefKind::Head, |d| d.font_weight(FontWeight::SEMIBOLD))
        .child(icon(icon_name).size(sz(10.)))
        .child(r.name.clone())
}

/// The right-click menu of a commit: its own actions, then those of each branch and tag on it.
fn commit_menu(
    mut menu: gpui_kit::component::menu::PopupMenu,
    c: &Commit,
    current: Option<String>,
    me: WeakEntity<GitGraph>,
    window: &mut Window,
    cx: &mut Context<gpui_kit::component::menu::PopupMenu>,
) -> gpui_kit::component::menu::PopupMenu {
    let item = |menu: gpui_kit::component::menu::PopupMenu, label: String, icon_name: &'static str, action: Action, me: &WeakEntity<GitGraph>| {
        let me = me.clone();
        menu.item(PopupMenuItem::new(label).icon(icon(icon_name)).on_click(move |_, _, cx| {
            let a = action.clone();
            me.update(cx, |t, cx| t.act(a, cx)).ok();
        }))
    };
    let hash = c.hash.clone();
    let (m1, m2) = (me.clone(), me.clone());
    menu = item(menu, "Check out this commit".into(), "log-in", Action::Checkout(hash.clone()), &me);
    let h2 = hash.clone();
    menu = menu.item(PopupMenuItem::new("Create branch here…").icon(icon("git-branch-plus")).on_click(move |_, window, cx| {
        let at = h2.clone();
        m1.update(cx, |t, cx| t.ask_name(true, at, window, cx)).ok();
    }));
    let h3 = hash.clone();
    menu = menu.item(PopupMenuItem::new("Create tag here…").icon(icon("tag")).on_click(move |_, window, cx| {
        let at = h3.clone();
        m2.update(cx, |t, cx| t.ask_name(false, at, window, cx)).ok();
    }));
    menu = menu.separator();
    menu = item(menu, "Cherry-pick".into(), "git-commit-horizontal", Action::CherryPick(hash.clone()), &me);
    menu = item(menu, "Revert".into(), "undo-2", Action::Revert(hash.clone()), &me);
    let hs = hash.clone();
    let me2 = me.clone();
    menu = menu.submenu_with_icon(Some(icon("rotate-ccw")), "Reset the branch to here", window, cx, move |mut sub, _, _| {
        for (label, mode) in [("Soft (keep changes staged)", ResetMode::Soft), ("Mixed (keep changes)", ResetMode::Mixed), ("Hard (discard changes)", ResetMode::Hard)] {
            let (me, to) = (me2.clone(), hs.clone());
            sub = sub.item(PopupMenuItem::new(label).on_click(move |_, _, cx| {
                let a = Action::Reset { to: to.clone(), mode };
                me.update(cx, |t, cx| t.act(a, cx)).ok();
            }));
        }
        sub
    });
    for r in &c.refs {
        menu = menu.separator();
        match r.kind {
            RefKind::Head | RefKind::Branch => {
                if r.kind == RefKind::Branch {
                    menu = item(menu, format!("Check out {}", r.name), "log-in", Action::Checkout(r.name.clone()), &me);
                    menu = item(menu, format!("Merge {} into the current branch", r.name), "git-merge", Action::Merge(r.name.clone()), &me);
                    menu = item(menu, format!("Rebase the current branch onto {}", r.name), "git-pull-request-arrow", Action::Rebase(r.name.clone()), &me);
                    menu = item(menu, format!("Delete {}", r.name), "trash-2", Action::DeleteBranch { name: r.name.clone(), force: false }, &me);
                }
                if current.as_deref() == Some(r.name.as_str()) || r.kind == RefKind::Head {
                    menu = item(menu, format!("Push {} to origin", r.name), "cloud-upload", Action::PushBranch(r.name.clone()), &me);
                    menu = item(menu, "Pull (fast-forward)".into(), "cloud-download", Action::Pull, &me);
                }
            }
            RefKind::Remote => {
                let local = r.name.split_once('/').map(|(_, b)| b.to_string()).unwrap_or_else(|| r.name.clone());
                menu = item(menu, format!("Check out {local} (tracking {})", r.name), "log-in", Action::Checkout(local), &me);
                menu = item(menu, format!("Merge {} into the current branch", r.name), "git-merge", Action::Merge(r.name.clone()), &me);
            }
            RefKind::Tag => {
                menu = item(menu, format!("Check out tag {}", r.name), "log-in", Action::Checkout(r.name.clone()), &me);
                menu = item(menu, format!("Delete tag {}", r.name), "trash-2", Action::DeleteTag(r.name.clone()), &me);
            }
        }
    }
    menu = menu.separator();
    let (hh, subj) = (c.hash.clone(), c.subject.clone());
    menu = menu.item(PopupMenuItem::new("Copy the commit hash").icon(icon("copy")).on_click(move |_, _, cx| cx.write_to_clipboard(ClipboardItem::new_string(hh.clone()))));
    menu.item(PopupMenuItem::new("Copy the message").icon(icon("copy")).on_click(move |_, _, cx| cx.write_to_clipboard(ClipboardItem::new_string(subj.clone()))))
}
