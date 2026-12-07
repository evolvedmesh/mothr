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
use crate::repo::{Repo, Watch};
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

/// One answer to a question: what it does.
struct Choice {
    label: String,
    action: Action,
}

/// What a typed name is for.
enum NameKind {
    Branch { at: String },
    Tag { at: String },
    Rename { from: String },
}

/// A question asked under the toolbar before something happens (the "…" items of the menus).
enum Prompt {
    Choose { text: String, choices: Vec<Choice> },
    Name { kind: NameKind, input: Entity<InputState> },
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
    /// Where its repo is read: here, or on the computer of the hub.
    git: Repo,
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
    /// A developer hook ran already.
    dev_done: bool,
    search: Entity<InputState>,
    query: String,
    matches: Vec<usize>,
    match_at: usize,
    scroll: UniformListScrollHandle,
    _watch: Option<Watch>,
    _tasks: Vec<Task<()>>,
    _subs: Vec<Subscription>,
}

impl GitGraph {
    pub fn new(store: Entity<Store>, repo: PathBuf, panel: bool, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let store_hub = store.read(cx).hub.clone();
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
            git: Repo::new(store_hub),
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
            dev_done: false,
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
        let (repo, git, filter) = (self.repo.clone(), self.git.clone(), self.filter.clone());
        let task = cx.spawn(async move |this, cx| {
            let result = cx.background_executor().spawn(async move { git.snapshot(&repo, &filter) }).await;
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
                // MOTHR_DEV_GRAPH=switch:<branch>: switch to it as a double-click does, for screenshots.
                if let Some(b) = std::env::var("MOTHR_DEV_GRAPH").ok().and_then(|v| v.strip_prefix("switch:").map(str::to_string))
                    && !this.dev_done
                {
                    this.dev_done = true;
                    this.switch_to(b, cx);
                }
                // MOTHR_DEV_GRAPH=cleanup: what the clean-up would offer, for screenshots.
                if std::env::var("MOTHR_DEV_GRAPH").is_ok_and(|v| v == "cleanup") && this.prompt.is_none() && this.busy.is_none() && !this.dev_done {
                    this.dev_done = true;
                    this.start_cleanup(cx);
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
        match self.git.watch(&self.repo) {
            Ok(watch) => {
                let rx = watch.rx.clone();
                self._watch = Some(watch);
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
        let (repo, git) = (self.repo.clone(), self.git.clone());
        let task = cx.spawn(async move |this, cx| {
            let result = cx.background_executor().spawn(async move { git.fetch(&repo) }).await;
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
        let (repo, git) = (self.repo.clone(), self.git.clone());
        if compare && let (Some(Selected::Commit(a)), Selected::Commit(b)) = (self.selected.clone(), what.clone()) {
            // Two commits: what changed from the first to the second.
            self.compare = Some(b.clone());
            let (older, newer) = self.order(&a, &b);
            self.detail = Some(Panel { title: format!("{} … {}", short(&older), short(&newer)), details: None, files: vec![], loading: true, error: None, open: None });
            let task = cx.spawn(async move |this, cx| {
                let files = cx.background_executor().spawn(async move { git.compare(&repo, &older, &newer) }).await;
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
                    let files = cx.background_executor().spawn(async move { git.uncommitted_files(&repo) }).await;
                    let _ = this.update(cx, |this, cx| this.fill_panel(files, None, cx));
                });
                self._tasks.push(task);
            }
            Selected::Commit(hash) => {
                self.detail = Some(Panel { title: short(&hash), details: None, files: vec![], loading: true, error: None, open: None });
                let task = cx.spawn(async move |this, cx| {
                    let d = cx.background_executor().spawn(async move { git.details(&repo, &hash) }).await;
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
        let (repo, git) = (self.repo.clone(), self.git.clone());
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
                    let patch = match &what {
                        (None, _) => git.file_patch(&repo, PatchOf::WorkingTree, &c),
                        (Some(h), None) => git.file_patch(&repo, PatchOf::Commit(h), &c),
                        (Some(a), Some(b)) => git.file_patch(&repo, PatchOf::Between(a, b), &c),
                    };
                    // Parsing a big patch takes a while too; keep it off the UI thread.
                    patch.map(|p| if p.trim().is_empty() { None } else { Some(DiffFile::parse(&p)) })
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                let Some(open) = this.detail.as_mut().and_then(|p| p.open.as_mut()).filter(|o| o.change == change) else { return };
                match patch {
                    Ok(None) => open.error = Some(if change.binary { "Binary file".into() } else { "No textual changes".into() }),
                    Ok(Some(Ok(files))) => open.state = Some(cx.new(|cx| DiffState::new(files, cx))),
                    Ok(Some(Err(e))) => open.error = Some(format!("Can't show this diff: {e}")),
                    Err(e) => open.error = Some(e.to_string()),
                }
                cx.notify();
            });
        });
        self._tasks.push(task);
        cx.notify();
    }

    // ------------------------------------------------------------------ actions

    /// Ask before doing one of `choices`.
    fn ask(&mut self, text: String, choices: Vec<Choice>, cx: &mut Context<Self>) {
        self.prompt = Some(Prompt::Choose { text, choices });
        cx.notify();
    }

    fn perform(&mut self, action: Action, cx: &mut Context<Self>) {
        if matches!(action, Action::Fetch) {
            self.prompt = None;
            return self.fetch(true, cx);
        }
        self.prompt = None;
        self.busy = Some(describe(&action, &self.snap));
        let (repo, git) = (self.repo.clone(), self.git.clone());
        let task = cx.spawn(async move |this, cx| {
            let result = cx.background_executor().spawn(async move { git.perform(&repo, &action) }).await;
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

    /// The remote pushes go to: origin when there is one.
    fn remote(&self) -> Option<String> {
        self.snap.remotes.iter().find(|r| *r == "origin").or(self.snap.remotes.first()).cloned()
    }

    fn here(&self) -> String {
        self.snap.branch.clone().unwrap_or_else(|| "the checked-out commit".into())
    }

    fn ask_name(&mut self, kind: NameKind, prefill: &str, window: &mut Window, cx: &mut Context<Self>) {
        let placeholder = match kind {
            NameKind::Branch { .. } | NameKind::Rename { .. } => "Branch name",
            NameKind::Tag { .. } => "Tag name",
        };
        let prefill = prefill.to_string();
        let input = cx.new(|cx| InputState::new(window, cx).placeholder(placeholder).default_value(prefill));
        self._subs.push(cx.subscribe(&input, |this, _, ev: &InputEvent, cx| {
            if let InputEvent::PressEnter { .. } = ev {
                this.confirm_name(0, cx);
            }
        }));
        input.update(cx, |i, cx| i.focus(window, cx));
        self.prompt = Some(Prompt::Name { kind, input });
        cx.notify();
    }

    /// The typed name with the `n`th button of its prompt.
    fn confirm_name(&mut self, n: usize, cx: &mut Context<Self>) {
        let Some(Prompt::Name { kind, input }) = self.prompt.take() else { return };
        let name = input.read(cx).value().trim().to_string();
        if name.is_empty() {
            self.prompt = Some(Prompt::Name { kind, input });
            return;
        }
        let action = match kind {
            NameKind::Branch { at } => Action::CreateBranch { name, at, checkout: n == 1 },
            NameKind::Tag { at } => Action::CreateTag { name, at, push: n == 1 },
            NameKind::Rename { from } => Action::RenameBranch { from, to: name },
        };
        self.perform(action, cx);
    }

    /// Delete a local branch: plain when it's merged; otherwise say what would be lost.
    fn ask_delete_branch(&mut self, name: String, cx: &mut Context<Self>) {
        let (repo, git) = (self.repo.clone(), self.git.clone());
        let remote = self.remote().filter(|r| self.snap.branches.contains(&format!("{r}/{name}")));
        let here = self.here();
        let task = cx.spawn(async move |this, cx| {
            let n = name.clone();
            let unmerged = cx.background_executor().spawn(async move { git.unmerged_count(&repo, &n) }).await.unwrap_or(0);
            let _ = this.update(cx, |this, cx| {
                let force = unmerged > 0;
                let text = if force {
                    format!("{name} has {unmerged} commit{} that {here} doesn't have. Delete it anyway? They can be lost.", if unmerged == 1 { "" } else { "s" })
                } else {
                    format!("Delete branch {name}?")
                };
                let mut choices = vec![Choice { label: if force { "Delete anyway".into() } else { "Delete".into() }, action: Action::DeleteBranch { name: name.clone(), force, remote: None } }];
                if let Some(r) = remote {
                    choices.push(Choice { label: format!("Delete here and on {r}"), action: Action::DeleteBranch { name: name.clone(), force, remote: Some(r) } });
                }
                this.ask(text, choices, cx);
            });
        });
        self._tasks.push(task);
    }

    /// Offer to delete the merged branches and those whose remote branch is gone; unmerged ones
    /// only with a second, explicit choice.
    fn start_cleanup(&mut self, cx: &mut Context<Self>) {
        if self.busy.is_some() {
            return;
        }
        self.busy = Some("Looking for merged and stale branches…".into());
        let (repo, git) = (self.repo.clone(), self.git.clone());
        let here = self.here();
        let task = cx.spawn(async move |this, cx| {
            let found = cx.background_executor().spawn(async move { git.cleanup_candidates(&repo) }).await;
            let _ = this.update(cx, |this, cx| {
                this.busy = None;
                let found = match found {
                    Ok(f) => f,
                    Err(e) => return this.toast(NoticeLevel::Error, e.to_string(), cx),
                };
                if found.is_empty() {
                    return this.toast(NoticeLevel::Info, "No merged or stale branches to clean up".into(), cx);
                }
                let safe: Vec<String> = found.iter().filter(|s| s.unmerged == 0).map(|s| s.name.clone()).collect();
                let risky: Vec<&mothr_git::Stale> = found.iter().filter(|s| s.unmerged > 0).collect();
                let list = |v: &[String]| v.join(", ");
                let mut text = String::new();
                if !safe.is_empty() {
                    text.push_str(&format!("Merged or stale: {}.", list(&safe)));
                }
                if !risky.is_empty() {
                    let names: Vec<String> = risky.iter().map(|s| format!("{} ({} commit{})", s.name, s.unmerged, if s.unmerged == 1 { "" } else { "s" })).collect();
                    text.push_str(&format!(
                        "{}Their remote branch is gone, but these have commits {here} doesn't have: {}. Deleting them can lose that work.",
                        if text.is_empty() { "" } else { " " },
                        names.join(", ")
                    ));
                }
                let mut choices = vec![];
                if !safe.is_empty() {
                    choices.push(Choice { label: format!("Delete {} merged", safe.len()), action: Action::DeleteBranches(safe.clone()) });
                }
                if !risky.is_empty() {
                    let all: Vec<String> = found.iter().map(|s| s.name.clone()).collect();
                    choices.push(Choice { label: format!("Delete all {}, unmerged too", all.len()), action: Action::DeleteBranches(all) });
                }
                this.ask(text, choices, cx);
            });
        });
        self._tasks.push(task);
        cx.notify();
    }

    /// Save a zip of the tree at `what`.
    fn archive(&mut self, what: String, cx: &mut Context<Self>) {
        let dir = mothr_core::home_dir().join("Downloads");
        let dir = if dir.is_dir() { dir } else { mothr_core::home_dir() };
        let name = format!("{}-{}.zip", self.name, what.replace('/', "-"));
        let rx = cx.prompt_for_new_path(&dir, Some(&name));
        let task = cx.spawn(async move |this, cx| {
            if let Ok(Ok(Some(path))) = rx.await {
                let _ = this.update(cx, |this, cx| this.perform(Action::Archive { what, path }, cx));
            }
        });
        self._tasks.push(task);
    }

    /// Double-click on a branch label: switch to it.
    fn checkout_label(&mut self, r: &mothr_git::RefLabel, cx: &mut Context<Self>) {
        match r.kind {
            RefKind::Branch => self.switch_to(r.name.clone(), cx),
            // A local branch that tracks it.
            RefKind::Remote => {
                let local = r.name.split_once('/').map(|(_, b)| b.to_string()).unwrap_or_else(|| r.name.clone());
                self.switch_to(local, cx)
            }
            RefKind::Head | RefKind::Tag => {}
        }
    }

    /// Check out a branch; if its remote branch has commits it doesn't (as of the last fetch),
    /// ask whether to pull them.
    fn switch_to(&mut self, branch: String, cx: &mut Context<Self>) {
        self.prompt = None;
        self.busy = Some(format!("Checking out {branch}…"));
        let (repo, git) = (self.repo.clone(), self.git.clone());
        let task = cx.spawn(async move |this, cx| {
            let b = branch.clone();
            let result = cx
                .background_executor()
                .spawn(async move {
                    let out = git.perform(&repo, &Action::Checkout(b.clone()))?;
                    anyhow::Ok((out, git.tracking(&repo, &b)))
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.busy = None;
                match result {
                    Err(e) => this.toast(NoticeLevel::Error, e.to_string(), cx),
                    Ok((_, Some(t))) if t.behind > 0 => {
                        let commits = |n: usize| format!("{n} commit{}", if n == 1 { "" } else { "s" });
                        let (remote, rbranch) = t.upstream.split_once('/').map(|(r, b)| (r.to_string(), b.to_string())).unwrap_or_else(|| (t.upstream.clone(), branch.clone()));
                        let (text, choice) = if t.ahead == 0 {
                            (format!("On {branch}. {} is {} ahead. Pull them?", t.upstream, commits(t.behind)), Choice { label: "Pull".into(), action: Action::Pull })
                        } else {
                            (
                                format!("On {branch}. It and {} have gone apart: {} there, {} here. Pull and merge them?", t.upstream, commits(t.behind), commits(t.ahead)),
                                Choice { label: "Pull and merge".into(), action: Action::PullInto { remote, branch: rbranch } },
                            )
                        };
                        this.ask(text, vec![choice], cx);
                    }
                    Ok(_) => this.toast(NoticeLevel::Info, format!("Switched to {branch}"), cx),
                }
                this.reload(cx);
                cx.notify();
            });
        });
        self._tasks.push(task);
        cx.notify();
    }
}

fn short(hash: &str) -> String {
    hash.chars().take(7).collect()
}

/// What is running, for the busy line.
fn describe(action: &Action, snap: &Snapshot) -> String {
    let here = snap.branch.clone().unwrap_or_else(|| "the checked-out commit".into());
    let label = |t: &str| if t.len() >= 40 && t.chars().all(|c| c.is_ascii_hexdigit()) { short(t) } else { t.to_string() };
    match action {
        Action::Checkout(t) => format!("Checking out {}…", label(t)),
        Action::CreateBranch { name, .. } => format!("Creating branch {name}…"),
        Action::RenameBranch { from, to } => format!("Renaming {from} to {to}…"),
        Action::DeleteBranch { name, .. } => format!("Deleting {name}…"),
        Action::DeleteRemoteBranch { remote, name } => format!("Deleting {remote}/{name}…"),
        Action::Merge { target, .. } => format!("Merging {} into {here}…", label(target)),
        Action::Rebase(t) => format!("Rebasing {here} onto {}…", label(t)),
        Action::CherryPick { hash, .. } => format!("Cherry-picking {}…", short(hash)),
        Action::Revert { hash, .. } => format!("Reverting {}…", short(hash)),
        Action::Reset { to, .. } => format!("Resetting {here} to {}…", label(to)),
        Action::CreateTag { name, .. } => format!("Tagging {name}…"),
        Action::DeleteTag(t) => format!("Deleting tag {t}…"),
        Action::PushTag { name, remote } => format!("Pushing {name} to {remote}…"),
        Action::Fetch => "Fetching…".into(),
        Action::Pull => "Pulling…".into(),
        Action::PullInto { remote, branch } => format!("Pulling {remote}/{branch} into {here}…"),
        Action::PushBranch { branch, remote, .. } => format!("Pushing {branch} to {remote}…"),
        Action::Archive { what, .. } => format!("Archiving {}…", label(what)),
        Action::DeleteBranches(n) => format!("Deleting {} branches…", n.len()),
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

fn format_date(t: i64) -> String {
    chrono::DateTime::from_timestamp(t, 0).map(|d| d.with_timezone(&chrono::Local).format("%b %d, %Y").to_string()).unwrap_or_default()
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
            "Fetch from the remotes and prune deleted branches (git fetch --all --prune)".to_string()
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
                    .label("Fetch")
                    .tooltip(fetch_tip)
                    .on_click(move |_, _, cx| {
                        m4.update(cx, |t, cx| t.fetch(true, cx)).ok();
                    }),
            )
            .child(
                Button::new("gg-cleanup")
                    .ghost()
                    .small()
                    .disabled(self.busy.is_some())
                    .icon(icon("brush-cleaning"))
                    .label("Clean up")
                    .tooltip("Delete merged branches and those whose remote branch is gone")
                    .on_click(cx.listener(|this, _, _, cx| this.start_cleanup(cx))),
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

    /// A question or a name to type, or what is running.
    fn render_prompt(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let pal = tokens::p(cx);
        let bar = |child: AnyElement| h_flex().flex_none().px(sz(12.)).py(sz(8.)).gap(sz(10.)).items_center().flex_wrap().bg(pal.surface).border_b_1().border_color(pal.border).child(child);
        let cancel = Button::new("gg-cancel").small().ghost().label("Cancel").on_click(cx.listener(|this, _, _, cx| {
            this.prompt = None;
            cx.notify();
        }));
        match (&self.prompt, &self.busy) {
            (Some(Prompt::Choose { text, choices }), _) => {
                let mut row = bar(div().flex_1().min_w(sz(240.)).text_size(sz(tokens::text::SM)).child(text.clone()).into_any_element());
                for (i, c) in choices.iter().enumerate() {
                    let action = c.action.clone();
                    let b = Button::new(ElementId::Name(format!("gg-choice-{i}").into())).small().label(c.label.clone());
                    let b = if action.destructive() { b.danger() } else if i == 0 { b.primary() } else { b.outline() };
                    row = row.child(b.on_click(cx.listener(move |this, _, _, cx| this.perform(action.clone(), cx))));
                }
                Some(row.child(cancel).into_any_element())
            }
            (Some(Prompt::Name { kind, input }), _) => {
                let (label, buttons): (String, Vec<&str>) = match kind {
                    NameKind::Branch { at } => (format!("New branch at {}", short(at)), vec!["Create", "Create and check out"]),
                    NameKind::Tag { at } => (format!("New tag at {}", short(at)), vec!["Add tag", "Add and push"]),
                    NameKind::Rename { from } => (format!("Rename {from} to"), vec!["Rename"]),
                };
                let mut row = bar(div().text_size(sz(tokens::text::SM)).child(label).into_any_element()).child(div().flex_1().min_w(sz(180.)).child(Input::new(input).small()));
                for (i, l) in buttons.into_iter().enumerate() {
                    let b = Button::new(ElementId::Name(format!("gg-name-{i}").into())).small().label(l);
                    let b = if i == 0 { b.primary() } else { b.outline() };
                    row = row.child(b.on_click(cx.listener(move |this, _, _, cx| this.confirm_name(i, cx))));
                }
                Some(row.child(cancel).into_any_element())
            }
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
            // Drag it into a message to reference it.
            .on_drag(
                super::commit_ref::CommitRef { repo: self.repo.clone(), hash: c.hash.clone(), subject: c.subject.clone(), author: c.author.clone(), date: format_date(c.time) },
                |r, _, _, cx| cx.new(|_| r.clone()),
            )
            .child(canvas(|_, _, _| (), move |bounds, _, window, _| paint_row(bounds, &row, parents, is_head, &palette, window)).w(graph_w).h_full().flex_none())
            .child(
                h_flex()
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .gap(sz(6.))
                    .items_center()
                    .children(c.refs.iter().map(|r| self.ref_chip(r, &c.hash, cx)))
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

impl GitGraph {
    /// A branch, tag or HEAD label on a commit. Double-click a branch to switch to it; right-click
    /// for its menu.
    fn ref_chip(&self, r: &mothr_git::RefLabel, hash: &str, cx: &mut Context<Self>) -> AnyElement {
        let pal = tokens::p(cx);
        let (tint, icon_name) = match r.kind {
            RefKind::Head => (pal.brand, "git-branch"),
            RefKind::Branch => (pal.success, "git-branch"),
            RefKind::Remote => (pal.info, "cloud"),
            RefKind::Tag => (pal.warning, "tag"),
        };
        let label = r.clone();
        let menu_label = r.clone();
        let me = cx.entity().downgrade();
        let ctx = RefMenu {
            current: self.snap.branch.clone(),
            selected: self.filter.branch.clone(),
            remote: self.remote(),
        };
        h_flex()
            .id(ElementId::Name(format!("gg-ref-{hash}-{}", r.name).into()))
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
            .when(matches!(r.kind, RefKind::Branch | RefKind::Remote), |d| {
                d.tooltip(|window, cx| gpui_kit::component::tooltip::Tooltip::new("Double-click to check out").build(window, cx))
            })
            .on_click(cx.listener(move |this, ev: &ClickEvent, _, cx| {
                if ev.click_count() == 2 {
                    cx.stop_propagation();
                    this.checkout_label(&label, cx);
                }
            }))
            .context_menu(move |menu, _, _| ref_menu(menu, &menu_label, &ctx, me.clone()))
            .child(icon(icon_name).size(sz(10.)))
            .child(r.name.clone())
            .into_any_element()
    }
}

/// What a label's menu needs to know.
#[derive(Clone)]
struct RefMenu {
    current: Option<String>,
    /// The branch the dropdown shows only, if any.
    selected: Option<String>,
    remote: Option<String>,
}

type Menu = gpui_kit::component::menu::PopupMenu;

/// A menu item that calls `f` on the graph.
fn entry(menu: Menu, label: impl Into<SharedString>, me: &WeakEntity<GitGraph>, f: impl Fn(&mut GitGraph, &mut Window, &mut Context<GitGraph>) + 'static) -> Menu {
    let me = me.clone();
    menu.item(PopupMenuItem::new(label).on_click(move |_, window, cx| {
        me.update(cx, |t, cx| f(t, window, cx)).ok();
    }))
}

fn copy_entry(menu: Menu, label: &'static str, text: String) -> Menu {
    menu.item(PopupMenuItem::new(label).on_click(move |_, _, cx| cx.write_to_clipboard(ClipboardItem::new_string(text.clone()))))
}

/// The right-click menu of a branch, remote branch or tag label (VS Code Git Graph's).
fn ref_menu(mut menu: Menu, r: &mothr_git::RefLabel, m: &RefMenu, me: WeakEntity<GitGraph>) -> Menu {
    let name = r.name.clone();
    let here = m.current.clone().unwrap_or_else(|| "the checked-out commit".into());
    let dropdown = |menu: Menu| {
        let shown = m.selected.as_deref() == Some(name.as_str());
        let n = name.clone();
        entry(menu, if shown { "Unselect in Branches Dropdown" } else { "Select in Branches Dropdown" }, &me, move |t, _, cx| t.set_branch(if shown { None } else { Some(n.clone()) }, cx))
    };
    match r.kind {
        RefKind::Head | RefKind::Branch => {
            let current = r.kind == RefKind::Head || m.current.as_deref() == Some(name.as_str());
            if !current {
                let n = name.clone();
                menu = entry(menu, "Checkout Branch", &me, move |t, _, cx| t.switch_to(n.clone(), cx));
            }
            let n = name.clone();
            menu = entry(menu, "Rename Branch…", &me, move |t, window, cx| t.ask_name(NameKind::Rename { from: n.clone() }, &n, window, cx));
            if !current {
                let n = name.clone();
                menu = entry(menu, "Delete Branch…", &me, move |t, _, cx| t.ask_delete_branch(n.clone(), cx));
                let (n, h) = (name.clone(), here.clone());
                menu = entry(menu, "Merge into current branch…", &me, move |t, _, cx| {
                    let choices = vec![
                        Choice { label: "Merge".into(), action: Action::Merge { target: n.clone(), no_ff: false } },
                        Choice { label: "Always a merge commit".into(), action: Action::Merge { target: n.clone(), no_ff: true } },
                    ];
                    t.ask(format!("Merge {n} into {h}?"), choices, cx)
                });
                let (n, h) = (name.clone(), here.clone());
                menu = entry(menu, "Rebase current branch on Branch…", &me, move |t, _, cx| {
                    t.ask(format!("Rebase {h} onto {n}? It rewrites {h}'s commits."), vec![Choice { label: "Rebase".into(), action: Action::Rebase(n.clone()) }], cx)
                });
            }
            if let Some(remote) = m.remote.clone() {
                let n = name.clone();
                menu = entry(menu, "Push Branch…", &me, move |t, _, cx| {
                    let choices = vec![
                        Choice { label: format!("Push to {remote}"), action: Action::PushBranch { branch: n.clone(), remote: remote.clone(), force: false } },
                        Choice { label: "Force push (with lease)".into(), action: Action::PushBranch { branch: n.clone(), remote: remote.clone(), force: true } },
                    ];
                    t.ask(format!("Push {n} to {remote} (and track it there)?"), choices, cx)
                });
            }
            menu = menu.separator();
            let n = name.clone();
            menu = entry(menu, "Create Archive", &me, move |t, _, cx| t.archive(n.clone(), cx));
            menu = dropdown(menu);
            menu = menu.separator();
            copy_entry(menu, "Copy Branch Name to Clipboard", name)
        }
        RefKind::Remote => {
            let branch = name.split_once('/').map(|(_, b)| b.to_string()).unwrap_or_else(|| name.clone());
            let b = branch.clone();
            // A local branch that tracks it (asking to pull if the local one is behind).
            menu = entry(menu, "Checkout Branch…", &me, move |t, _, cx| t.switch_to(b.clone(), cx));
            let (r2, b2, full) = (name.split_once('/').map(|(r, _)| r.to_string()).unwrap_or_default(), branch.clone(), name.clone());
            menu = entry(menu, "Delete Remote Branch…", &me, move |t, _, cx| {
                t.ask(format!("Delete {full} on the remote? Anyone using it loses it."), vec![Choice { label: "Delete on the remote".into(), action: Action::DeleteRemoteBranch { remote: r2.clone(), name: b2.clone() } }], cx)
            });
            let (n, h) = (name.clone(), here.clone());
            menu = entry(menu, "Merge into current branch…", &me, move |t, _, cx| {
                let choices = vec![
                    Choice { label: "Merge".into(), action: Action::Merge { target: n.clone(), no_ff: false } },
                    Choice { label: "Always a merge commit".into(), action: Action::Merge { target: n.clone(), no_ff: true } },
                ];
                t.ask(format!("Merge {n} into {h}?"), choices, cx)
            });
            let (r3, b3, h) = (name.split_once('/').map(|(r, _)| r.to_string()).unwrap_or_default(), branch, here);
            menu = entry(menu, "Pull into current branch…", &me, move |t, _, cx| {
                t.ask(format!("Pull {r3}/{b3} into {h}?"), vec![Choice { label: "Pull".into(), action: Action::PullInto { remote: r3.clone(), branch: b3.clone() } }], cx)
            });
            menu = menu.separator();
            let n = name.clone();
            menu = entry(menu, "Create Archive", &me, move |t, _, cx| t.archive(n.clone(), cx));
            menu = dropdown(menu);
            menu = menu.separator();
            copy_entry(menu, "Copy Branch Name to Clipboard", name)
        }
        RefKind::Tag => {
            let n = name.clone();
            menu = entry(menu, "Delete Tag…", &me, move |t, _, cx| t.ask(format!("Delete tag {n}?"), vec![Choice { label: "Delete".into(), action: Action::DeleteTag(n.clone()) }], cx));
            if let Some(remote) = m.remote.clone() {
                let n = name.clone();
                menu = entry(menu, "Push Tag…", &me, move |t, _, cx| {
                    t.ask(format!("Push tag {n} to {remote}?"), vec![Choice { label: "Push".into(), action: Action::PushTag { name: n.clone(), remote: remote.clone() } }], cx)
                });
            }
            menu = menu.separator();
            let n = name.clone();
            menu = entry(menu, "Create Archive", &me, move |t, _, cx| t.archive(n.clone(), cx));
            menu = menu.separator();
            copy_entry(menu, "Copy Tag Name to Clipboard", name)
        }
    }
}

/// The right-click menu of a commit (VS Code Git Graph's).
fn commit_menu(mut menu: Menu, c: &Commit, current: Option<String>, me: WeakEntity<GitGraph>, _window: &mut Window, _cx: &mut Context<Menu>) -> Menu {
    let hash = c.hash.clone();
    let short_hash = short(&hash);
    let here = current.unwrap_or_else(|| "the checked-out commit".into());
    let mainline = (c.parents.len() > 1).then_some(1u8);
    let h = hash.clone();
    menu = entry(menu, "Add Tag…", &me, move |t, window, cx| t.ask_name(NameKind::Tag { at: h.clone() }, "", window, cx));
    let h = hash.clone();
    menu = entry(menu, "Create Branch…", &me, move |t, window, cx| t.ask_name(NameKind::Branch { at: h.clone() }, "", window, cx));
    menu = menu.separator();
    let (h, s) = (hash.clone(), short_hash.clone());
    menu = entry(menu, "Checkout…", &me, move |t, _, cx| {
        t.ask(format!("Check out commit {s}? You'll be in a detached HEAD (not on a branch)."), vec![Choice { label: "Check out".into(), action: Action::Checkout(h.clone()) }], cx)
    });
    let (h, s) = (hash.clone(), short_hash.clone());
    menu = entry(menu, "Cherry Pick…", &me, move |t, _, cx| {
        let text = if mainline.is_some() { format!("Cherry-pick merge commit {s} (its changes against its first parent)?") } else { format!("Cherry-pick {s} onto the current branch?") };
        let choices = vec![
            Choice { label: "Cherry pick".into(), action: Action::CherryPick { hash: h.clone(), record_origin: false, mainline } },
            Choice { label: "Cherry pick, noting the origin (-x)".into(), action: Action::CherryPick { hash: h.clone(), record_origin: true, mainline } },
        ];
        t.ask(text, choices, cx)
    });
    let (h, s) = (hash.clone(), short_hash.clone());
    menu = entry(menu, "Revert…", &me, move |t, _, cx| {
        t.ask(format!("Revert {s} with a new commit?"), vec![Choice { label: "Revert".into(), action: Action::Revert { hash: h.clone(), mainline } }], cx)
    });
    menu = menu.separator();
    let (h, s, hr) = (hash.clone(), short_hash.clone(), here.clone());
    menu = entry(menu, "Merge into current branch…", &me, move |t, _, cx| {
        let choices = vec![
            Choice { label: "Merge".into(), action: Action::Merge { target: h.clone(), no_ff: false } },
            Choice { label: "Always a merge commit".into(), action: Action::Merge { target: h.clone(), no_ff: true } },
        ];
        t.ask(format!("Merge {s} into {hr}?"), choices, cx)
    });
    let (h, s, hr) = (hash.clone(), short_hash.clone(), here.clone());
    menu = entry(menu, "Rebase current branch on this Commit…", &me, move |t, _, cx| {
        t.ask(format!("Rebase {hr} onto {s}? It rewrites {hr}'s commits."), vec![Choice { label: "Rebase".into(), action: Action::Rebase(h.clone()) }], cx)
    });
    let (h, s, hr) = (hash.clone(), short_hash, here);
    menu = entry(menu, "Reset current branch to this Commit…", &me, move |t, _, cx| {
        let choices = vec![
            Choice { label: "Soft (keep changes staged)".into(), action: Action::Reset { to: h.clone(), mode: ResetMode::Soft } },
            Choice { label: "Mixed (keep changes)".into(), action: Action::Reset { to: h.clone(), mode: ResetMode::Mixed } },
            Choice { label: "Hard (discard changes)".into(), action: Action::Reset { to: h.clone(), mode: ResetMode::Hard } },
        ];
        t.ask(format!("Reset {hr} to {s}? Commits after it leave the branch."), choices, cx)
    });
    menu = menu.separator();
    menu = copy_entry(menu, "Copy Commit Hash to Clipboard", c.hash.clone());
    copy_entry(menu, "Copy Commit Subject to Clipboard", c.subject.clone())
}
