//! The git graph: a repo's history as lanes and commits, with the details of a commit between the
//! rows and the usual git actions on a right-click. It behaves like the Git Graph extension of VS
//! Code, which many know by heart. It refreshes itself when the repo changes, and fetches when it
//! opens (at most every [`FETCH_COOLDOWN`] per repo).
//!
//! `rows` is the table, `draw` the lines, `details` what opens below a row, `menus` the right-click
//! menus, `dialogs` the questions before an action, `words` what is said about one.

mod commands;
mod details;
mod dialogs;
mod draw;
mod find;
mod menus;
mod picker;
mod rows;
mod text;
mod toolbar;
mod words;

use super::kit::*;
use super::menus::MenuHost;
use super::tokens::{self, sz};
use crate::repo::{Repo, Watch};
use crate::store::{Store, StoreEvent};
use details::{Panel, Sheet};
use dialogs::Dialog;
use find::Finder;
use gpui_kit::component::{scroll::ScrollableElement as _, spinner::Spinner, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use menus::Target;
use mothr_core::{GitGraphSettings, NoticeLevel};
use mothr_git::lanes::{Lanes, lanes};
use mothr_git::{Action, Commit, Filter, Snapshot};
use parking_lot::Mutex;
use picker::BranchPicker;
use std::cell::Cell;
use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::LazyLock;
use std::time::{Duration, Instant};

actions!(git_graph, [Dismiss]);

pub fn init(cx: &mut App) {
    // An action, for the page around it has one on this key too: the graph's comes first.
    cx.bind_keys([KeyBinding::new("escape", Dismiss, Some("GitGraph"))]);
}

/// How often a repo may be fetched, however it is asked for: the button, opening the graph or
/// reopening it.
pub const FETCH_COOLDOWN: Duration = Duration::from_secs(30);
/// Commits loaded first, and more as the end comes near.
const PAGE: usize = 300;
const MORE: usize = 200;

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
    /// Show the uncommitted changes.
    OpenChanges,
    /// Type this into the chat's terminal and run it.
    RunInTerminal(String),
}

impl EventEmitter<GitGraphEvent> for GitGraph {}

/// A row, by what is on it.
#[derive(Clone, PartialEq, Debug)]
pub enum Sel {
    Uncommitted,
    Commit(String),
}

/// What an edge being dragged resizes.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Column {
    Graph,
    Date,
    Author,
    Hash,
    Details,
}

struct Drag {
    what: Column,
    from: Point<Pixels>,
    was: Pixels,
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
    focus: FocusHandle,

    prefs: GitGraphSettings,
    /// The branches to show; empty is all of them.
    branches: Vec<String>,
    limit: usize,
    snap: Rc<Snapshot>,
    lanes: Rc<Lanes>,
    /// Where each commit is in `snap`.
    index: HashMap<String, usize>,
    loaded: bool,
    loading: bool,
    /// A change came in while loading: load again after.
    stale: bool,
    error: Option<String>,

    /// The row with details below it, and the one it is compared with.
    open: Option<Sel>,
    against: Option<Sel>,
    panel_data: Option<Panel>,
    details_h: f32,
    sheet: Option<Sheet>,
    /// Bring the open details into view once the next frame is laid out.
    settle: bool,

    dialog: Option<Dialog>,
    menu: MenuHost,
    menu_on: Option<Target>,
    picker: Option<(Entity<BranchPicker>, Subscription)>,
    /// Where the picker's button is.
    picker_at: Rc<Cell<Bounds<Pixels>>>,
    find: Option<Finder>,
    busy: Option<String>,
    /// The label that was double-clicked for what is running.
    busy_on: Option<Target>,
    fetching: bool,

    hover: Option<usize>,
    drag: Option<Drag>,
    scroll: ScrollHandle,
    /// Where all of it is in the window, as last drawn.
    area: Rc<Cell<Bounds<Pixels>>>,
    /// A developer hook ran already.
    dev_done: bool,
    watches: Vec<Watch>,
    tasks: Vec<Task<()>>,
}

impl GitGraph {
    pub fn new(store: Entity<Store>, repo: PathBuf, panel: bool, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let (hub, desktop) = {
            let s = store.read(cx);
            (s.hub.clone(), s.desktop.clone())
        };
        let prefs = desktop.settings().git_graph;
        let name = repo.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let mut this = Self {
            store,
            git: Repo::new(hub),
            repo,
            name,
            panel,
            full: false,
            focus: cx.focus_handle(),
            details_h: prefs.details_height,
            prefs,
            branches: vec![],
            limit: PAGE,
            snap: Default::default(),
            lanes: Default::default(),
            index: Default::default(),
            loaded: false,
            loading: false,
            stale: false,
            error: None,
            open: None,
            against: None,
            panel_data: None,
            sheet: None,
            settle: false,
            dialog: None,
            menu: MenuHost::default(),
            menu_on: None,
            picker: None,
            picker_at: Default::default(),
            find: None,
            busy: None,
            busy_on: None,
            fetching: false,
            hover: None,
            drag: None,
            scroll: ScrollHandle::new(),
            area: Default::default(),
            dev_done: false,
            watches: vec![],
            tasks: vec![],
        };
        // Beside a chat, the message being written keeps the keyboard until the graph is clicked.
        if !panel {
            this.focus.focus(window, cx);
        }
        this.reload_in(Some(window.window_handle()), cx);
        this.watch_repo(cx);
        // What to show can also be set from the command palette, or another graph.
        cx.observe(&this.store, |this, store, cx| {
            let set = store.read(cx).desktop.settings().git_graph;
            let shown = |p: &GitGraphSettings| {
                [p.remotes, p.tags, p.stashes, p.reflogs, p.first_parent, p.show_date, p.show_author, p.show_hash, p.file_list, p.detach_without_asking]
            };
            if shown(&set) != shown(&this.prefs) {
                this.set_prefs(cx, |p| {
                    (p.remotes, p.tags, p.stashes, p.reflogs, p.first_parent) = (set.remotes, set.tags, set.stashes, set.reflogs, set.first_parent);
                    (p.show_date, p.show_author, p.show_hash) = (set.show_date, set.show_author, set.show_hash);
                    (p.file_list, p.detach_without_asking) = (set.file_list, set.detach_without_asking);
                });
            }
        })
        .detach();
        // Fetch when it opens, if the cooldown allows.
        this.fetch(false, cx);
        this
    }

    pub fn take_focus(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.focus.focus(window, cx);
    }

    pub fn set_full(&mut self, full: bool, cx: &mut Context<Self>) {
        self.full = full;
        cx.notify();
    }

    // ------------------------------------------------------------------ loading

    pub fn reload(&mut self, cx: &mut Context<Self>) {
        self.reload_in(None, cx);
    }

    /// Read the history again. The first time comes with the window, for the developer hooks.
    fn reload_in(&mut self, window: Option<AnyWindowHandle>, cx: &mut Context<Self>) {
        if self.loading {
            self.stale = true;
            return;
        }
        self.loading = true;
        let p = &self.prefs;
        let filter = Filter { branch: None, branches: self.branches.clone(), remotes: p.remotes, tags: p.tags, stashes: p.stashes, reflogs: p.reflogs, first_parent: p.first_parent, limit: self.limit };
        let (repo, git) = (self.repo.clone(), self.git.clone());
        let task = cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    git.snapshot(&repo, &filter).map(|mut snap| {
                        // The uncommitted changes hang off HEAD: without it, there is no place for them.
                        if !snap.commits.iter().any(|c| Some(&c.hash) == snap.head.as_ref()) {
                            snap.uncommitted.files = 0;
                        }
                        let laid = lay_out(&snap);
                        (snap, laid)
                    })
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.loading = false;
                this.loaded = true;
                match result {
                    Ok((snap, laid)) => this.take(snap, laid, cx),
                    Err(e) => this.error = Some(e.to_string()),
                }
                cx.notify();
                if std::mem::take(&mut this.stale) {
                    this.reload(cx);
                }
            });
            if let Some(window) = window {
                let _ = cx.update_window(window, |_, window, cx| this.update(cx, |this, cx| this.dev_hooks(window, cx)));
            }
        });
        self.tasks.retain(|t| !t.is_ready());
        self.tasks.push(task);
    }

    /// A new state of the repo: what is on screen stays where it is.
    fn take(&mut self, snap: Snapshot, laid: Lanes, cx: &mut Context<Self>) {
        let top = self.scrolled();
        let row = self.first_row();
        let anchor = self.sel_at(row).filter(|_| top > px(0.)).map(|s| (s, self.geometry().top(row) - top));
        self.error = None;
        self.index = snap.commits.iter().enumerate().map(|(i, c)| (c.hash.clone(), i)).collect();
        (self.snap, self.lanes) = (Rc::new(snap), Rc::new(laid));
        self.hover = None;
        // The branches shown may be gone.
        let left: Vec<String> = self.branches.iter().filter(|b| self.snap.branches.contains(b)).cloned().collect();
        if left.len() != self.branches.len() {
            self.set_branches(left, cx);
        }
        // What was open may be gone too (a reset, a commit of the changes).
        let there = |s: &Option<Sel>| s.as_ref().is_none_or(|s| self.row_of(s).is_some());
        if !there(&self.open) {
            self.close_details(cx);
        } else if !there(&self.against) {
            self.against = None;
            self.load_details(true, cx);
        } else if [&self.open, &self.against].into_iter().any(|s| *s == Some(Sel::Uncommitted)) {
            self.load_details(false, cx);
        }
        if let Some((sel, at)) = anchor
            && let Some(row) = self.row_of(&sel)
        {
            self.scroll_to(self.geometry().top(row) - at);
        }
        self.search(false, cx);
    }

    /// Reload whenever the repo changes underneath: commits, checkouts, fetches, and edits to its
    /// files.
    fn watch_repo(&mut self, cx: &mut Context<Self>) {
        let git = self.git.watch(&self.repo).inspect_err(|e| tracing::warn!("can't watch {}: {e}", self.repo.display())).ok();
        for watch in git.into_iter().chain([self.git.watch_tree(&self.repo)]) {
            let rx = watch.rx.clone();
            self.watches.push(watch);
            let task = cx.spawn(async move |this, cx| {
                while rx.recv().await.is_ok() {
                    if this.update(cx, |this, cx| this.reload(cx)).is_err() {
                        break;
                    }
                }
            });
            self.tasks.push(task);
        }
    }

    fn toast(&self, level: NoticeLevel, text: String, cx: &mut Context<Self>) {
        self.store.update(cx, |_, cx| cx.emit(StoreEvent::Toast(level, text)));
    }

    fn say(&self, text: String, cx: &mut Context<Self>) {
        self.toast(NoticeLevel::Info, text, cx);
    }

    /// `git fetch`, unless one ran lately for this repo (`user`: someone asked, so say why not).
    fn fetch(&mut self, user: bool, cx: &mut Context<Self>) {
        if self.fetching {
            return;
        }
        if let Some(wait) = fetch_wait(&self.repo) {
            if user {
                self.say(format!("Fetched a moment ago. Again in {}s.", wait.as_secs() + 1), cx);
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
                match result {
                    // No remote, offline, or it needs a login: the history on disk still shows.
                    Err(e) if user => this.toast(NoticeLevel::Warning, format!("Fetch failed: {e}"), cx),
                    _ => {}
                }
                this.reload(cx);
                cx.notify();
            });
            // The button comes back when the cooldown ends.
            cx.background_executor().timer(FETCH_COOLDOWN + Duration::from_millis(200)).await;
            let _ = this.update(cx, |_, cx| cx.notify());
        });
        self.tasks.push(task);
        cx.notify();
    }

    fn load_more(&mut self, cx: &mut Context<Self>) {
        if self.snap.more && !self.loading {
            self.limit += MORE;
            self.reload(cx);
        }
    }

    // ------------------------------------------------------------------ what is shown

    fn set_branches(&mut self, branches: Vec<String>, cx: &mut Context<Self>) {
        if self.branches != branches {
            self.branches = branches;
            self.limit = PAGE;
            self.scroll_to(px(0.));
            self.reload(cx);
            cx.notify();
        }
    }

    fn toggle_branch(&mut self, name: &str, cx: &mut Context<Self>) {
        let mut b = self.branches.clone();
        if b.is_empty() {
            // All but this one.
            b = self.snap.branches.iter().filter(|b| *b != name).cloned().collect();
        } else if let Some(i) = b.iter().position(|b| b == name) {
            b.remove(i);
        } else {
            b.push(name.to_string());
        }
        self.set_branches(b, cx);
    }

    /// Change how the graph shows, now and from now on.
    fn set_prefs(&mut self, cx: &mut Context<Self>, change: impl FnOnce(&mut GitGraphSettings)) {
        let of = |p: &GitGraphSettings| (p.remotes, p.tags, p.stashes, p.reflogs, p.first_parent);
        let before = of(&self.prefs);
        change(&mut self.prefs);
        let desktop = self.store.read(cx).desktop.clone();
        let mut s = desktop.settings();
        s.git_graph = self.prefs.clone();
        desktop.update_settings(s);
        if of(&self.prefs) != before {
            self.reload(cx);
        }
        cx.notify();
    }

    // ------------------------------------------------------------------ the history

    fn commit(&self, hash: &str) -> Option<&Commit> {
        self.snap.commits.get(*self.index.get(hash)?)
    }

    /// `origin/feat/x` as its remote and its branch.
    fn split_remote(&self, full: &str) -> (String, String) {
        // A remote's own name may have slashes in it.
        let known = self.snap.remotes.iter().filter_map(|r| Some((r, full.strip_prefix(r.as_str())?.strip_prefix('/')?))).max_by_key(|(r, _)| r.len());
        match known {
            Some((r, b)) => (r.clone(), b.to_string()),
            None => full.split_once('/').map(|(r, b)| (r.to_string(), b.to_string())).unwrap_or_else(|| ("origin".into(), full.to_string())),
        }
    }

    /// The repo's page, of the remote it is pushed to.
    fn web(&self) -> Option<text::Web> {
        let urls = &self.snap.remote_urls;
        text::Web::of(&urls.iter().find(|(n, _)| n == "origin").or(urls.first())?.1)
    }

    /// Whether the commit can be taken out of the current branch: nothing but plain commits from
    /// HEAD down to it, and nothing else built on them.
    fn can_drop(&self, hash: &str) -> bool {
        let mut children: HashMap<&str, usize> = HashMap::new();
        for c in self.snap.commits.iter().filter(|c| self.snap.stash_of(&c.hash).is_none()) {
            c.parents.iter().for_each(|p| *children.entry(p).or_default() += 1);
        }
        let mut at = self.snap.head.as_deref();
        while let Some(c) = at.and_then(|h| self.commit(h)) {
            let [parent] = &c.parents[..] else { return false };
            if c.hash == hash {
                return true;
            }
            if children.get(parent.as_str()) != Some(&1) {
                return false;
            }
            at = Some(parent);
        }
        false
    }

    /// The rows above and including `row` that have its commit in their history.
    fn descendants(&self, row: usize) -> Vec<bool> {
        let offset = self.offset();
        let mut with = vec![false; self.row_count()];
        with[row] = true;
        for i in (offset..row).rev() {
            with[i] = self.snap.commits[i - offset].parents.iter().any(|p| self.index.get(p).is_some_and(|p| with[p + offset]));
        }
        with
    }

    // ------------------------------------------------------------------ actions

    /// What a double-click on a label does.
    fn double_click(&mut self, target: &Target, window: &mut Window, cx: &mut Context<Self>) {
        self.busy_on = Some(target.clone());
        match target {
            Target::Branch(name) => self.check_out(name, window, cx),
            Target::Remote(full) => self.check_out_remote(full, window, cx),
            Target::Tag(name) if self.snap.annotated.contains(name) => self.show_tag(name, window, cx),
            _ => {}
        }
        if self.busy.is_none() {
            self.busy_on = None;
        }
    }

    /// Do `actions` one after the other, up to the first that fails, and say how it went.
    fn run(&mut self, actions: Vec<Action>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(first) = actions.first() else { return };
        if let Some(b) = &self.busy {
            return self.say(format!("One thing at a time: {b}"), cx);
        }
        self.busy = Some(words::doing(first, &self.snap));
        if let Some(d) = &mut self.dialog {
            d.running = true;
        }
        let task = cx.spawn_in(window, async move |this, cx| {
            let Ok((git, repo, before)) = this.read_with(cx, |t, _| (t.git.clone(), t.repo.clone(), t.snap.branch.clone())) else { return };
            let (mut failed, mut unchanged) = (None, false);
            for (i, a) in actions.iter().enumerate() {
                let _ = this.update(cx, |this, cx| {
                    this.busy = Some(words::doing(a, &this.snap));
                    cx.notify();
                });
                let (git, repo, action) = (git.clone(), repo.clone(), a.clone());
                match cx.background_executor().spawn(async move { git.perform(&repo, &action) }).await {
                    Ok(out) => {
                        let _ = this.update(cx, |this, _| words::moved(a, Rc::make_mut(&mut this.snap)));
                        unchanged = ["Already up to date", "Everything up-to-date", "is up to date."].iter().any(|s| out.contains(s));
                    }
                    Err(e) => {
                        failed = Some((i, e.to_string()));
                        break;
                    }
                }
            }
            let _ = this.update_in(cx, |this, window, cx| {
                (this.busy, this.busy_on) = (None, None);
                match failed {
                    Some((i, said)) => this.show_failure(actions[i..].to_vec(), said, window, cx),
                    None => {
                        if this.dialog.take().is_some() {
                            this.focus.focus(window, cx);
                        }
                        this.toast(NoticeLevel::Info, words::done(&actions, before.as_deref(), unchanged), cx);
                    }
                }
                this.reload(cx);
                cx.notify();
            });
        });
        self.tasks.push(task);
        cx.notify();
    }

    /// Offer to delete the merged branches and those whose remote branch is gone.
    fn start_cleanup(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy.is_some() {
            return;
        }
        self.busy = Some("Looking for merged and stale branches…".into());
        let (repo, git) = (self.repo.clone(), self.git.clone());
        let task = cx.spawn_in(window, async move |this, cx| {
            let found = cx.background_executor().spawn(async move { git.cleanup_candidates(&repo) }).await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.busy = None;
                match found {
                    Ok(f) if f.is_empty() => this.say("No merged or stale branches to clean up".into(), cx),
                    Ok(f) => this.ask_cleanup(f, window, cx),
                    Err(e) => this.toast(NoticeLevel::Error, e.to_string(), cx),
                }
                cx.notify();
            });
        });
        self.tasks.push(task);
        cx.notify();
    }

    // ------------------------------------------------------------------ scrolling, keys

    fn width(&self) -> Pixels {
        self.area.get().size.width
    }

    fn scrolled(&self) -> Pixels {
        -self.scroll.offset().y
    }

    fn scroll_to(&self, y: Pixels) {
        self.scroll.set_offset(point(px(0.), -y.max(px(0.))));
    }

    /// The first row that shows whole.
    fn first_row(&self) -> usize {
        let (top, rows) = (self.scrolled(), self.geometry());
        let r = rows.between(top, top, self.row_count());
        r.clone().find(|i| rows.top(*i) >= top).unwrap_or(r.start)
    }

    /// Scroll as little as it takes to show the row, with its details if they are open.
    fn reveal(&mut self, sel: &Sel, cx: &mut Context<Self>) {
        let Some(row) = self.row_of(sel) else { return };
        let (rows, view, now) = (self.geometry(), self.scroll.bounds().size.height, self.scrolled());
        let (top, open) = (rows.top(row), self.open.as_ref() == Some(sel));
        let bottom = top + rows.row_h + if open { self.details_height() } else { px(0.) };
        // A little of what is around it.
        let air = rows.row_h;
        if top - air < now || bottom - top > view {
            self.scroll_to(top - air);
        } else if bottom + air > now + view {
            self.scroll_to(bottom + air - view);
        }
        cx.notify();
    }

    fn go_to_head(&mut self, cx: &mut Context<Self>) {
        let Some(head) = self.snap.head.clone() else { return };
        let sel = Sel::Commit(head);
        match self.row_of(&sel) {
            Some(row) => {
                let view = self.scroll.bounds().size.height;
                self.scroll_to(self.geometry().mid(row) - view / 2.);
                self.hover = Some(row);
                cx.notify();
            }
            None => self.say("What is checked out isn't among the commits shown".into(), cx),
        }
    }

    /// Close the topmost thing that is open.
    fn dismiss(&mut self, _: &Dismiss, window: &mut Window, cx: &mut Context<Self>) {
        if self.dialog.is_some() {
            self.close_dialog(window, cx);
        } else if self.picker.take().is_some() {
            self.focus.focus(window, cx);
        } else if self.find.is_some() {
            self.close_find(window, cx);
        } else if self.sheet.is_some() {
            self.sheet = None;
        } else if self.open.is_some() {
            self.close_details(cx);
        } else {
            return cx.propagate();
        }
        cx.notify();
    }

    fn on_key(&mut self, ev: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let k = &ev.keystroke;
        let (ctrl, shift) = (k.modifiers.secondary(cx), k.modifiers.shift);
        // Only what is typed at the graph itself, not into a field in it.
        let here = self.focus.is_focused(window);
        match k.key.as_str() {
            _ if self.dialog.is_some() => {
                if k.key != "enter" || !here {
                    return;
                }
                self.answer(0, window, cx);
            }
            "f" if ctrl => self.open_find(window, cx),
            "r" if ctrl => self.reload(cx),
            "h" if ctrl && here => self.go_to_head(cx),
            "s" if ctrl && here => self.go_to_stash(shift, cx),
            "enter" if here => match self.open {
                Some(_) => self.close_details(cx),
                None => {
                    if let Some(sel) = self.hover.and_then(|r| self.sel_at(r)) {
                        self.open_details(sel, cx);
                    }
                }
            },
            key @ ("up" | "down") if here => {
                let Some(row) = self.open.as_ref().and_then(|s| self.row_of(s)) else {
                    let by = self.geometry().row_h * if key == "up" { -3. } else { 3. };
                    self.scroll_to(self.scrolled() + by);
                    cx.notify();
                    return cx.stop_propagation();
                };
                let next = match (key, ctrl) {
                    ("up", false) => row.checked_sub(1),
                    (_, false) => Some(row + 1),
                    ("up", true) => self.child_of(row, shift),
                    (_, true) => self.parent_of(row, shift),
                };
                if let Some(sel) = next.and_then(|r| self.sel_at(r)) {
                    self.open_details(sel, cx);
                }
            }
            _ => return,
        }
        cx.stop_propagation();
    }

    /// The row of a commit's parent: its first, or (`other`) the one a merge brought in.
    fn parent_of(&self, row: usize, other: bool) -> Option<usize> {
        let Some(i) = row.checked_sub(self.offset()) else { return self.row_of(&Sel::Commit(self.snap.head.clone()?)) };
        let parents = &self.snap.commits.get(i)?.parents;
        let p = if other { parents.get(1).or(parents.first()) } else { parents.first() }?;
        self.row_of(&Sel::Commit(p.clone()))
    }

    /// The row of a commit built on this one: on the same line if there is one, or (`other`) one
    /// on another line.
    fn child_of(&self, row: usize, other: bool) -> Option<usize> {
        let hash = &self.snap.commits.get(row.checked_sub(self.offset())?)?.hash;
        let line = self.lanes.nodes.get(row)?.line;
        let children: Vec<usize> = (self.offset()..row).rev().filter(|r| self.snap.commits[r - self.offset()].parents.contains(hash)).collect();
        let same = |r: &&usize| self.lanes.nodes.get(**r).is_some_and(|n| n.line == line);
        children.iter().find(|r| same(r) != other).or(children.first()).copied()
    }

    fn go_to_stash(&mut self, back: bool, cx: &mut Context<Self>) {
        let mut rows: Vec<usize> = self.snap.stashes.iter().filter_map(|s| self.row_of(&Sel::Commit(s.hash.clone()))).collect();
        rows.sort_unstable();
        let at = self.hover.or_else(|| self.open.as_ref().and_then(|s| self.row_of(s)));
        let next = match (at, back) {
            (None, _) => rows.first(),
            (Some(a), false) => rows.iter().find(|r| **r > a).or(rows.first()),
            (Some(a), true) => rows.iter().rev().find(|r| **r < a).or(rows.last()),
        };
        let Some(row) = next.copied() else { return self.say("No stashes here".into(), cx) };
        if let Some(sel) = self.sel_at(row) {
            self.reveal(&sel, cx);
            self.hover = Some(row);
        }
    }

    // ------------------------------------------------------------------ dragging edges

    fn drag_to(&mut self, at: Point<Pixels>, cx: &mut Context<Self>) {
        let Some(d) = &self.drag else { return };
        let by = if d.what == Column::Details { at.y - d.from.y } else { at.x - d.from.x };
        // Everything but the graph is dragged by its left edge.
        let to = if matches!(d.what, Column::Graph | Column::Details) { d.was + by } else { d.was - by };
        let to = to / sz(1.);
        match d.what {
            Column::Graph => self.prefs.graph_width = Some(to.clamp(32., 1200.)),
            Column::Date => self.prefs.date_width = Some(to.clamp(48., 400.)),
            Column::Author => self.prefs.author_width = Some(to.clamp(48., 400.)),
            Column::Hash => self.prefs.hash_width = Some(to.clamp(48., 400.)),
            Column::Details => {
                self.details_h = to.clamp(120., 700.);
                self.prefs.details_height = self.details_h;
            }
        }
        cx.notify();
    }

    fn end_drag(&mut self, cx: &mut Context<Self>) {
        if self.drag.take().is_some() {
            self.set_prefs(cx, |_| {});
        }
    }

    // ------------------------------------------------------------------ developer hooks

    /// `MOTHR_DEV_GRAPH`: states to take screenshots of. `select` opens a commit and its first
    /// file, `cleanup` what the clean-up offers, `switch:<branch>` is a double-click on a branch.
    fn dev_hooks(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Ok(hook) = std::env::var("MOTHR_DEV_GRAPH") else { return };
        if hook == "select" {
            if let Some(c) = self.snap.commits.get(3) {
                self.open_details(Sel::Commit(c.hash.clone()), cx);
            }
        } else if hook == "cleanup" {
            self.start_cleanup(window, cx);
        } else if let Some(b) = hook.strip_prefix("switch:") {
            self.check_out(b, window, cx);
        }
    }

    fn dev_details_ready(&mut self, cx: &mut Context<Self>) {
        if !self.dev_done && std::env::var("MOTHR_DEV_GRAPH").is_ok_and(|v| v == "select") {
            self.dev_done = true;
            if let Some(f) = self.panel_data.as_ref().and_then(|p| p.files.first()).cloned() {
                self.show_file(f, cx);
            }
        }
    }

    // ------------------------------------------------------------------ rendering

    fn render_table(&self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let pal = tokens::p(cx);
        let (rows, n, w) = (self.geometry(), self.row_count(), self.widths());
        let view = self.scroll.bounds().size.height;
        // Before it is drawn once, as much as could fit.
        let view = if view > px(0.) { view } else { window.viewport_size().height };
        let top = self.scrolled();
        let visible = rows.between(top, top + view, n);
        if self.snap.more && visible.end + 40 >= n && !self.loading {
            cx.defer_in(window, |this, _, cx| this.load_more(cx));
        }
        let scene = draw::Scene {
            lanes: self.lanes.clone(),
            rows,
            visible: visible.clone(),
            dots: visible.clone().map(|r| self.dot(r)).collect(),
            pending: if self.offset() > 0 { self.snap.head.as_ref().and_then(|h| self.row_of(&Sel::Commit(h.clone()))).unwrap_or(0) } else { 0 },
            hover: self.hover,
        };
        let end = rows.top(n.saturating_sub(1)) + rows.row_h + rows.open.filter(|o| o.0 + 1 == n).map(|o| o.1).unwrap_or_default();
        let foot = if self.snap.more { sz(40.) } else { sz(12.) };
        let mut table = div().relative().w_full().h(end + foot);
        for r in visible {
            table = table.child(self.render_row(r, rows.top(r), w, cx));
        }
        if let Some((r, _)) = rows.open {
            table = table.children(self.render_details(rows.top(r) + rows.row_h, w, cx));
        }
        table = table
            .child(
                div()
                    .absolute()
                    .top_0()
                    .left_0()
                    .w(w.graph)
                    .h_full()
                    .overflow_hidden()
                    .child(canvas(|_, _, _| (), move |bounds, _, window, _| draw::paint(&scene, bounds, &pal, window)).size_full()),
            )
            .when(self.snap.more, |d| {
                d.child(div().absolute().top(end).w_full().h(foot).flex().items_center().justify_center().child(Spinner::new()))
            });
        v_flex()
            .relative()
            .flex_1()
            .min_h_0()
            .child(self.render_header(w, cx))
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .child(div().id("gg-rows").size_full().overflow_y_scroll().track_scroll(&self.scroll).child(table))
                    .vertical_scrollbar(&self.scroll),
            )
            .children(self.render_find(cx))
            .children(self.render_busy(cx))
            .into_any_element()
    }
}

/// The lanes of the rows: the uncommitted changes on top of HEAD, then the commits.
fn lay_out(snap: &Snapshot) -> Lanes {
    let own = (snap.uncommitted.files > 0).then(|| ("*", snap.head.as_deref().into_iter().collect::<Vec<_>>()));
    let rows: Vec<(&str, Vec<&str>)> = own.into_iter().chain(snap.commits.iter().map(|c| (c.hash.as_str(), c.parents.iter().map(String::as_str).collect()))).collect();
    lanes(&rows)
}

impl Render for GitGraph {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let pal = tokens::p(cx);
        let area = self.area.clone();
        if std::mem::take(&mut self.settle) {
            cx.on_next_frame(window, |this, _, cx| {
                if let Some(sel) = this.open.clone() {
                    this.reveal(&sel, cx);
                }
            });
        }
        let me = cx.entity().downgrade();
        // Column widths follow from the width: draw again when it turns out different.
        let measure = canvas(
            move |b, window, _| {
                if area.replace(b).size.width != b.size.width {
                    window.on_next_frame(move |_, cx| {
                        me.update(cx, |_, cx| cx.notify()).ok();
                    });
                }
            },
            |_, _, _, _| {},
        );
        let body = if self.width() <= px(0.) {
            div().flex_1().into_any_element()
        } else if !self.loaded {
            div().flex_1().flex().items_center().justify_center().child(Spinner::new()).into_any_element()
        } else if let Some(e) = &self.error {
            empty_state("git-graph", "Can't read this repo", e.clone(), cx).flex_1().into_any_element()
        } else if self.row_count() == 0 {
            empty_state("git-graph", "No commits yet", "Commit something and it shows up here.", cx).flex_1().into_any_element()
        } else {
            self.render_table(window, cx)
        };
        let cursor = self.drag.as_ref().map(|d| d.what);
        v_flex()
            .relative()
            .size_full()
            .bg(pal.bg)
            .key_context("GitGraph")
            .track_focus(&self.focus)
            .on_action(cx.listener(Self::dismiss))
            .on_key_down(cx.listener(Self::on_key))
            .child(measure.absolute().size_full())
            .child(self.render_toolbar(cx))
            .children(self.render_operation(cx))
            .child(body)
            .children(self.render_sheet(cx))
            .children(self.render_picker(self.area.get().origin, cx))
            .children(self.render_dialog(cx))
            .children(self.menu.element(window))
            // While an edge is dragged, the pointer means nothing else.
            .when_some(cursor, |d, what| {
                d.child(
                    div()
                        .id("gg-drag")
                        .occlude()
                        .absolute()
                        .inset_0()
                        .map(|d| if what == Column::Details { d.cursor_row_resize() } else { d.cursor_col_resize() })
                        .on_mouse_move(cx.listener(|this, ev: &MouseMoveEvent, _, cx| if ev.dragging() { this.drag_to(ev.position, cx) } else { this.end_drag(cx) }))
                        .on_mouse_up(MouseButton::Left, cx.listener(|this, _, _, cx| this.end_drag(cx)))
                        .on_mouse_up_out(MouseButton::Left, cx.listener(|this, _, _, cx| this.end_drag(cx))),
                )
            })
    }
}
