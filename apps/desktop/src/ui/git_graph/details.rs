//! A commit's details, open right below its row: who, when, the message, the changed files. And
//! the changes of one file, in a sheet at the bottom.

use super::super::kit::*;
use super::super::menus::copy_text;
use super::super::tokens::{self, sz};
use super::rows::{Widths, full_time, styled};
use super::text::{self, Link};
use super::words::{count, short};
use super::{Column, Drag, GitGraph, Sel};
use gpui_kit::component::{
    Selectable as _, Sizable as _,
    button::{Button, ButtonVariants as _},
    diff::{Diff, DiffFile, DiffState},
    h_flex,
    spinner::Spinner,
    v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use mothr_core::NoticeLevel;
use mothr_git::{Details, FileChange, FileStatus, PatchOf, WORKING_TREE};
use std::collections::{HashMap, HashSet};
use std::sync::LazyLock;

/// What is open below a row.
#[derive(Default)]
pub struct Panel {
    pub details: Option<Details>,
    pub files: Vec<FileChange>,
    pub loading: bool,
    pub error: Option<String>,
    /// Folders of the tree that are folded.
    folded: HashSet<String>,
    /// Scroll places, of the summary and the files.
    scroll: [ScrollHandle; 2],
}

/// One file's changes.
pub struct Sheet {
    pub change: FileChange,
    state: Option<Entity<DiffState>>,
    error: Option<String>,
}

/// Reviews going on, by what is reviewed: the files looked at so far. They last as long as the
/// app runs.
static REVIEWS: LazyLock<parking_lot::Mutex<HashMap<String, HashSet<String>>>> = LazyLock::new(Default::default);

/// A line of the file tree.
#[derive(Debug, PartialEq)]
enum Entry {
    /// Its name (`src/app` when there is nothing else in `src`), its path and its depth.
    Folder(String, String, usize),
    File(usize, usize),
}

/// The tree of `files`, folders first, leaving out what is inside `folded` ones.
fn tree(files: &[FileChange], folded: &HashSet<String>) -> Vec<Entry> {
    fn walk(files: &[FileChange], of: Vec<usize>, prefix: &str, depth: usize, folded: &HashSet<String>, out: &mut Vec<Entry>) {
        let rest = |i: usize| &files[i].path[prefix.len()..];
        let mut folders: std::collections::BTreeMap<&str, Vec<usize>> = Default::default();
        let mut here = vec![];
        for i in of {
            match rest(i).split_once('/') {
                Some((dir, _)) => folders.entry(dir).or_default().push(i),
                None => here.push(i),
            }
        }
        for (dir, inside) in folders {
            // Folders with nothing but one folder in them share a line.
            let mut path = format!("{prefix}{dir}");
            while let Some(next) = files[inside[0]].path[path.len() + 1..].split_once('/').map(|(d, _)| format!("{path}/{d}"))
                && inside.iter().all(|i| files[*i].path.strip_prefix(next.as_str()).is_some_and(|r| r.starts_with('/')))
            {
                path = next;
            }
            out.push(Entry::Folder(path[prefix.len()..].to_string(), path.clone(), depth));
            if !folded.contains(&path) {
                walk(files, inside, &format!("{path}/"), depth + 1, folded, out);
            }
        }
        here.sort_by(|a, b| rest(*a).cmp(rest(*b)));
        out.extend(here.into_iter().map(|i| Entry::File(i, depth)));
    }
    let mut out = vec![];
    walk(files, (0..files.len()).collect(), "", 0, folded, &mut out);
    out
}

impl GitGraph {
    pub fn close_details(&mut self, cx: &mut Context<Self>) {
        (self.open, self.against, self.panel_data, self.sheet) = (None, None, None, None);
        cx.notify();
    }

    /// Open what is at `sel` below its row.
    pub fn open_details(&mut self, sel: Sel, cx: &mut Context<Self>) {
        let same = self.open.as_ref() == Some(&sel) && self.against.is_none();
        self.against = None;
        self.open = Some(sel.clone());
        if !same {
            self.sheet = None;
        }
        self.load_details(!same, cx);
        self.reveal(&sel, cx);
    }

    /// Compare what is open with `other`.
    pub fn compare_with(&mut self, other: Sel, _: &mut Window, cx: &mut Context<Self>) {
        self.sheet = None;
        if self.open.as_ref() == Some(&other) || self.against.as_ref() == Some(&other) {
            // The same one again: back to one commit.
            self.against = None;
        } else {
            self.against = Some(other);
        }
        self.load_details(true, cx);
    }

    /// The older and the newer side of a comparison, as git takes them.
    fn sides(&self) -> Option<(String, String)> {
        let (a, b) = (self.open.as_ref()?, self.against.as_ref()?);
        let (older, newer) = if self.row_of(a)? > self.row_of(b)? { (a, b) } else { (b, a) };
        let id = |s: &Sel| match s {
            Sel::Uncommitted => WORKING_TREE.to_string(),
            Sel::Commit(h) => h.clone(),
        };
        Some((id(older), id(newer)))
    }

    /// Read what is open (again, with `fresh` unset: keep showing the old until the new is in).
    pub fn load_details(&mut self, fresh: bool, cx: &mut Context<Self>) {
        let Some(open) = self.open.clone() else { return };
        if fresh || self.panel_data.is_none() {
            self.panel_data = Some(Panel { loading: true, ..Default::default() });
        }
        let (repo, git, sides) = (self.repo.clone(), self.git.clone(), self.sides());
        let of = (self.open.clone(), self.against.clone());
        let task = cx.spawn(async move |this, cx| {
            let read = cx
                .background_executor()
                .spawn(async move {
                    match (sides, open) {
                        (Some((a, b)), _) => git.compare(&repo, &a, &b).map(|f| (None, f)),
                        (None, Sel::Uncommitted) => git.uncommitted_files(&repo).map(|f| (None, f)),
                        (None, Sel::Commit(h)) => git.details(&repo, &h).map(|d| (Some(d.clone()), d.files)),
                    }
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                // Something else was opened in the meantime.
                if (this.open.clone(), this.against.clone()) != of {
                    return;
                }
                let Some(p) = &mut this.panel_data else { return };
                p.loading = false;
                match read {
                    Ok((details, files)) => (p.details, p.files, p.error) = (details, files, None),
                    Err(e) => p.error = Some(e.to_string()),
                }
                this.dev_details_ready(cx);
                cx.notify();
            });
        });
        self.tasks.push(task);
        cx.notify();
    }

    // ------------------------------------------------------------------ files

    pub fn show_file(&mut self, change: FileChange, cx: &mut Context<Self>) {
        // The sheet takes room from the rows: bring the details back into what is left.
        self.settle |= self.sheet.is_none();
        self.sheet = Some(Sheet { change: change.clone(), state: None, error: None });
        if let Some(seen) = REVIEWS.lock().get_mut(&self.review_key()) {
            seen.insert(change.path.clone());
        }
        let (repo, git, sides, open) = (self.repo.clone(), self.git.clone(), self.sides(), self.open.clone());
        let task = cx.spawn(async move |this, cx| {
            let c = change.clone();
            let patch = cx
                .background_executor()
                .spawn(async move {
                    let of = match (&sides, &open) {
                        (Some((a, b)), _) => PatchOf::Between(a, b),
                        (None, Some(Sel::Commit(h))) => PatchOf::Commit(h),
                        _ => PatchOf::WorkingTree,
                    };
                    // Parsing a big patch takes a while too; keep it off the UI thread.
                    git.file_patch(&repo, of, &c).map(|p| if p.trim().is_empty() { None } else { Some(DiffFile::parse(&p)) })
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                let Some(sheet) = this.sheet.as_mut().filter(|s| s.change == change) else { return };
                match patch {
                    Ok(None) => sheet.error = Some(if change.binary { "Binary file".into() } else { "No textual changes".into() }),
                    Ok(Some(Ok(files))) => sheet.state = Some(cx.new(|cx| DiffState::new(files, cx))),
                    Ok(Some(Err(e))) => sheet.error = Some(format!("Can't show this diff: {e}")),
                    Err(e) => sheet.error = Some(e.to_string()),
                }
                cx.notify();
            });
        });
        self.tasks.push(task);
        cx.notify();
    }

    /// The file `by` places after the one in the sheet, in the order they are listed.
    pub fn step_file(&mut self, by: isize, cx: &mut Context<Self>) {
        let Some((p, s)) = self.panel_data.as_ref().zip(self.sheet.as_ref()) else { return };
        let order: Vec<usize> = if self.prefs.file_list {
            (0..p.files.len()).collect()
        } else {
            tree(&p.files, &HashSet::new()).into_iter().filter_map(|e| if let Entry::File(i, _) = e { Some(i) } else { None }).collect()
        };
        let at = order.iter().position(|i| p.files[*i].path == s.change.path).unwrap_or(0) as isize;
        let next = (at + by).rem_euclid(order.len().max(1) as isize) as usize;
        if let Some(f) = order.get(next).map(|i| p.files[*i].clone()) {
            self.show_file(f, cx);
        }
    }

    /// Open the file as it was in the commit, in the system's app for it.
    pub fn open_at_revision(&mut self, path: String, cx: &mut Context<Self>) {
        let hash = match (self.sides(), &self.open) {
            (Some((_, b)), _) if b != WORKING_TREE => b,
            (None, Some(Sel::Commit(h))) => h.clone(),
            _ => return self.open_file(&path, cx),
        };
        let (repo, git) = (self.repo.clone(), self.git.clone());
        let task = cx.spawn(async move |this, cx| {
            let file = cx
                .background_executor()
                .spawn(async move {
                    let text = git.file_at(&repo, &hash, &path)?;
                    let name = path.rsplit('/').next().unwrap_or("file");
                    let dir = std::env::temp_dir().join("mothr-revisions").join(short(&hash));
                    std::fs::create_dir_all(&dir)?;
                    let file = dir.join(name);
                    std::fs::write(&file, text)?;
                    anyhow::Ok(file)
                })
                .await;
            let _ = this.update(cx, |this, cx| match file {
                Ok(f) => cx.open_with_system(&f),
                Err(e) => this.toast(NoticeLevel::Warning, e.to_string(), cx),
            });
        });
        self.tasks.push(task);
    }

    pub fn open_file(&mut self, path: &str, cx: &mut Context<Self>) {
        let file = self.repo.join(path);
        if file.exists() { cx.open_with_system(&file) } else { self.say(format!("{path} isn't in the working tree now"), cx) }
    }

    fn review_key(&self) -> String {
        match (self.sides(), &self.open) {
            (Some((a, b)), _) => format!("{}:{a}..{b}", self.repo.display()),
            (None, Some(Sel::Commit(h))) => format!("{}:{h}", self.repo.display()),
            _ => String::new(),
        }
    }

    pub fn reviewing(&self) -> bool {
        REVIEWS.lock().contains_key(&self.review_key())
    }

    /// Start a review of what is open, or end it.
    pub fn toggle_review(&mut self, cx: &mut Context<Self>) {
        let key = self.review_key();
        if key.is_empty() {
            return;
        }
        let mut all = REVIEWS.lock();
        if all.remove(&key).is_none() {
            all.insert(key, HashSet::new());
        }
        cx.notify();
    }

    // ------------------------------------------------------------------ rendering

    /// Too narrow for the summary and the files side by side.
    fn stacked(&self, w: Widths) -> bool {
        self.width() - w.graph < sz(520.)
    }

    pub fn details_height(&self) -> Pixels {
        sz(self.details_h + if self.stacked(self.widths()) { 110. } else { 0. })
    }

    pub fn render_details(&self, top: Pixels, w: Widths, cx: &mut Context<Self>) -> Option<AnyElement> {
        let p = self.panel_data.as_ref()?;
        let pal = tokens::p(cx);
        let narrow = self.stacked(w);
        let grip = div()
            .id("gg-details-grip")
            .absolute()
            .bottom(sz(-3.))
            .left_0()
            .w_full()
            .h(sz(7.))
            .cursor_row_resize()
            .hover(move |d| d.bg(pal.brand.opacity(0.35)))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, ev: &MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    this.drag = Some(Drag { what: Column::Details, from: ev.position, was: sz(this.details_h) });
                    cx.notify();
                }),
            );
        let summary = div().id("gg-summary").min_w_0().min_h_0().overflow_y_scroll().track_scroll(&p.scroll[0]).p(sz(12.)).child(self.render_summary(p, cx));
        let files = v_flex().min_w_0().min_h_0().child(self.render_files(p, cx));
        let body = if narrow {
            v_flex().size_full().child(summary.w_full().h(relative(0.55))).child(files.w_full().flex_1().border_t_1().border_color(pal.border))
        } else {
            h_flex().size_full().items_start().child(summary.h_full().flex_1()).child(files.h_full().w(relative(0.46)).flex_none().border_l_1().border_color(pal.border))
        };
        Some(
            div()
                .id("gg-details")
                .absolute()
                .top(top)
                .left(w.graph)
                .right_0()
                .h(self.details_height())
                .bg(pal.surface)
                .border_t_1()
                .border_b_1()
                .border_l_1()
                .border_color(pal.border)
                // Not a click on whatever the panel happens to cover.
                .occlude()
                .child(body)
                .child(grip)
                .into_any_element(),
        )
    }

    fn render_summary(&self, p: &Panel, cx: &mut Context<Self>) -> AnyElement {
        let pal = tokens::p(cx);
        if let Some(e) = &p.error {
            return div().text_size(sz(tokens::text::SM)).text_color(pal.danger).child(e.clone()).into_any_element();
        }
        let small = |t: String| div().text_size(sz(tokens::text::SM)).text_color(pal.text_muted).child(t);
        if let Some((a, b)) = self.sides() {
            let name = |s: &str| if s == WORKING_TREE { "Uncommitted changes".to_string() } else { format!("{}  {}", short(s), self.commit(s).map(|c| c.subject.clone()).unwrap_or_default()) };
            return v_flex()
                .gap(sz(4.))
                .child(small("What changed from".into()))
                .child(div().text_size(sz(tokens::text::SM)).child(name(&a)))
                .child(small("to".into()))
                .child(div().text_size(sz(tokens::text::SM)).child(name(&b)))
                .into_any_element();
        }
        if self.open == Some(Sel::Uncommitted) {
            return v_flex()
                .gap(sz(10.))
                .child(small("What the working tree and the index have that HEAD doesn't.".into()))
                .child(
                    h_flex()
                        .gap(sz(6.))
                        .flex_wrap()
                        .child(Button::new("gg-stash").small().outline().icon(icon("archive")).label("Stash…").on_click(cx.listener(|this, _, window, cx| this.ask_stash(window, cx))))
                        .child(Button::new("gg-discard").small().ghost().label("Reset…").on_click(cx.listener(|this, _, window, cx| this.ask_reset_changes(window, cx)))),
                )
                .child(small("Ctrl-click a commit to compare with it.".into()))
                .into_any_element();
        }
        let Some(d) = &p.details else { return if p.loading { Spinner::new().small().into_any_element() } else { div().into_any_element() } };
        let row = |label: &'static str, value: AnyElement| {
            h_flex().items_start().gap(sz(8.)).child(div().w(sz(66.)).flex_none().text_color(pal.text_faint).child(label)).child(div().flex_1().min_w_0().child(value))
        };
        let hash = d.hash.clone();
        let web = self.web();
        let page = web.as_ref().map(|w| (w.host.label(), w.commit(&d.hash)));
        let parents = h_flex().gap(sz(8.)).flex_wrap().children(d.parents.iter().filter(|_| self.snap.stash_of(&d.hash).is_none()).enumerate().map(|(i, h)| self.commit_link(("gg-parent", i), h, cx)));
        let person = |name: &str, email: &str| div().truncate().child(if email.is_empty() { name.to_string() } else { format!("{name} <{email}>") }).into_any_element();
        let other = d.committer != d.author || d.committer_email != d.email;
        v_flex()
            .gap(sz(3.))
            .text_size(sz(tokens::text::SM))
            .child(row(
                "Commit",
                h_flex()
                    .gap(sz(4.))
                    .items_center()
                    .child(div().min_w_0().truncate().font_family(tokens::FONT_MONO).text_size(sz(tokens::text::XS)).child(hash.clone()))
                    .child(Button::new("gg-copy-hash").ghost().xsmall().icon(icon("copy")).tooltip("Copy the hash").on_click(move |_, window, cx| copy_text(hash.clone(), window, cx)))
                    .when_some(page, |x, (host, url)| x.child(Button::new("gg-web").ghost().xsmall().icon(icon("external-link")).tooltip(format!("Open on {host}")).on_click(move |_, _, cx| cx.open_url(&url))))
                    .into_any_element(),
            ))
            .when(!d.parents.is_empty(), |x| x.child(row(if d.parents.len() == 1 { "Parent" } else { "Parents" }, parents.into_any_element())))
            .child(row("Author", person(&d.author, &d.email)))
            .when(other, |x| x.child(row("Committer", person(&d.committer, &d.committer_email))))
            .child(row("Date", div().child(full_time(d.time)).into_any_element()))
            .when(other && d.commit_time != d.time, |x| x.child(row("Committed", div().child(full_time(d.commit_time)).into_any_element())))
            .child(div().pt(sz(10.)).child(self.render_message(&d.message, cx)))
            .into_any_element()
    }

    /// A hash that opens that commit's details.
    fn commit_link(&self, id: impl Into<ElementId>, hash: &str, cx: &mut Context<Self>) -> AnyElement {
        let pal = tokens::p(cx);
        let known = self.commit(hash).is_some();
        let h = hash.to_string();
        div()
            .id(id)
            .font_family(tokens::FONT_MONO)
            .text_size(sz(tokens::text::XS))
            .when(known, |d| d.text_color(pal.info).cursor_pointer().hover(|d| d.underline()).on_click(cx.listener(move |this, _, _, cx| this.open_details(Sel::Commit(h.clone()), cx))))
            .child(short(hash))
            .into_any_element()
    }

    fn render_message(&self, message: &str, cx: &mut Context<Self>) -> AnyElement {
        let pal = tokens::p(cx);
        let web = self.web();
        let find = |h: &str| self.snap.commits.iter().find(|c| c.hash.starts_with(h)).map(|c| c.hash.clone());
        let rich = text::rich(message, web.as_ref(), &find);
        let (ranges, links): (Vec<_>, Vec<_>) = rich.links.iter().cloned().unzip();
        let me = cx.entity().downgrade();
        InteractiveText::new("gg-message", styled(rich, &[], &pal))
            .on_click(ranges, move |i, _, cx| match &links[i] {
                Link::Url(u) => cx.open_url(u),
                Link::Commit(h) => {
                    me.update(cx, |t, cx| t.open_details(Sel::Commit(h.clone()), cx)).ok();
                }
            })
            .into_any_element()
    }

    fn render_files(&self, p: &Panel, cx: &mut Context<Self>) -> AnyElement {
        let pal = tokens::p(cx);
        let list = self.prefs.file_list;
        let (added, removed) = p.files.iter().fold((0, 0), |(a, r), f| (a + f.added, r + f.removed));
        let key = self.review_key();
        let seen = REVIEWS.lock().get(&key).cloned();
        let reviewing = seen.is_some();
        let left = seen.as_ref().map(|s| p.files.iter().filter(|f| !s.contains(&f.path)).count());
        let title = match left {
            Some(0) => "All files reviewed".to_string(),
            Some(n) => format!("{n} of {} to review", count(p.files.len(), "file")),
            None => count(p.files.len(), "file"),
        };
        let header = h_flex()
            .flex_none()
            .h(sz(30.))
            .pl(sz(12.))
            .pr(sz(4.))
            .gap(sz(6.))
            .items_center()
            .border_b_1()
            .border_color(pal.border)
            .text_size(sz(tokens::text::XS))
            .text_color(pal.text_muted)
            .child(div().flex_none().child(title))
            .child(super::super::diff::stat_label(mothr_core::DiffStats { added, removed }, &pal))
            .child(div().flex_1())
            .when(!key.is_empty() && !p.files.is_empty(), |d| {
                d.child(Button::new("gg-review").ghost().xsmall().selected(reviewing).icon(icon("list-checks")).tooltip(if reviewing { "End the review" } else { "Start a review: files you haven't looked at are bold" }).on_click(cx.listener(
                    |this, _, _, cx| this.toggle_review(cx),
                )))
            })
            .child(
                Button::new("gg-tree")
                    .ghost()
                    .xsmall()
                    .icon(icon(if list { "folder-tree" } else { "list" }))
                    .tooltip(if list { "Show as a tree" } else { "Show as a list" })
                    .on_click(cx.listener(|this, _, _, cx| this.set_prefs(cx, |p| p.file_list = !p.file_list))),
            )
            .child(Button::new("gg-details-close").ghost().xsmall().icon(icon("x")).tooltip("Close (Esc)").on_click(cx.listener(|this, _, _, cx| this.close_details(cx))));
        let mut body = v_flex().id("gg-files").flex_1().min_h_0().w_full().overflow_y_scroll().track_scroll(&p.scroll[1]).py(sz(4.));
        if p.loading {
            body = body.child(div().p(sz(12.)).child(Spinner::new().small()));
        } else if p.files.is_empty() && p.error.is_none() {
            body = body.child(div().p(sz(12.)).text_size(sz(tokens::text::SM)).text_color(pal.text_faint).child("No file changes"));
        }
        let entries = if list { (0..p.files.len()).map(|i| Entry::File(i, 0)).collect() } else { tree(&p.files, &p.folded) };
        for e in entries {
            body = body.child(match e {
                Entry::Folder(name, path, depth) => {
                    let folded = p.folded.contains(&path);
                    h_flex()
                        .id(ElementId::Name(format!("gg-folder-{path}").into()))
                        .flex_none()
                        .h(sz(22.))
                        .pl(sz(10. + 14. * depth as f32))
                        .gap(sz(5.))
                        .items_center()
                        .cursor_pointer()
                        .text_size(sz(tokens::text::SM))
                        .text_color(pal.text_muted)
                        .hover(move |d| d.bg(pal.surface_hover))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if let Some(p) = &mut this.panel_data
                                && !p.folded.remove(&path)
                            {
                                p.folded.insert(path.clone());
                            }
                            cx.notify();
                        }))
                        .child(icon(if folded { "chevron-right" } else { "chevron-down" }).size(sz(11.)))
                        .child(icon(if folded { "folder" } else { "folder-open" }).size(sz(12.)))
                        .child(div().truncate().child(name))
                        .into_any_element()
                }
                Entry::File(i, depth) => self.render_file(i, &p.files[i], depth, seen.as_ref(), cx),
            });
        }
        v_flex().size_full().child(header).child(body).into_any_element()
    }

    fn render_file(&self, i: usize, f: &FileChange, depth: usize, seen: Option<&HashSet<String>>, cx: &mut Context<Self>) -> AnyElement {
        let pal = tokens::p(cx);
        let (letter, tint, what) = match f.status {
            FileStatus::Added => ("A", pal.success, "Added"),
            FileStatus::Deleted => ("D", pal.danger, "Deleted"),
            FileStatus::Renamed => ("R", pal.info, "Renamed"),
            FileStatus::Modified => ("M", pal.warning, "Modified"),
            FileStatus::Other => ("?", pal.text_faint, "Changed"),
        };
        let on = self.sheet.as_ref().is_some_and(|s| s.change.path == f.path);
        let name = if self.prefs.file_list { f.path.clone() } else { f.path.rsplit('/').next().unwrap_or(&f.path).to_string() };
        let tip = match &f.old_path {
            Some(old) => format!("{what}: {old} → {}", f.path),
            None => format!("{what}: {}", f.path),
        };
        let unseen = seen.is_some_and(|s| !s.contains(&f.path));
        let change = f.clone();
        let (copy, at, open) = (self.repo.join(&f.path).display().to_string(), f.path.clone(), f.path.clone());
        let here = !self.git.is_remote();
        let past = !matches!((&self.open, &self.against), (Some(Sel::Uncommitted), _) | (_, Some(Sel::Uncommitted)));
        h_flex()
            .id(("gg-file", i))
            .group("gg-file")
            .flex_none()
            .h(sz(22.))
            .pl(sz(12. + 14. * depth as f32))
            .pr(sz(6.))
            .gap(sz(6.))
            .items_center()
            .cursor_pointer()
            .text_size(sz(tokens::text::SM))
            .map(|d| if on { d.bg(pal.brand_soft) } else { d.hover(move |d| d.bg(pal.surface_hover)) })
            .on_click(cx.listener(move |this, _, _, cx| this.show_file(change.clone(), cx)))
            .child(div().w(sz(10.)).flex_none().text_size(sz(tokens::text::XS)).font_weight(FontWeight::SEMIBOLD).text_color(tint).child(letter))
            .child(
                div()
                    .id(("gg-file-name", i))
                    .min_w_0()
                    .truncate()
                    .when(unseen, |d| d.font_weight(FontWeight::BOLD))
                    .when(f.status == FileStatus::Deleted, |d| d.line_through().text_color(pal.text_muted))
                    .tooltip(move |window, cx| gpui_kit::component::tooltip::Tooltip::new(tip.clone()).build(window, cx))
                    .child(name),
            )
            .child(super::super::diff::stat_label(mothr_core::DiffStats { added: f.added, removed: f.removed }, &pal))
            .child(div().flex_1())
            .child(
                h_flex()
                    .flex_none()
                    .invisible()
                    .group_hover("gg-file", |d| d.visible())
                    .child(Button::new(("gg-file-copy", i)).ghost().xsmall().icon(icon("copy")).tooltip("Copy the path").on_click(move |_, window, cx| {
                        cx.stop_propagation();
                        copy_text(copy.clone(), window, cx)
                    }))
                    .when(here && past && f.status != FileStatus::Deleted && !f.binary, |d| {
                        d.child(Button::new(("gg-file-at", i)).ghost().xsmall().icon(icon("file-clock")).tooltip("Open the file as it was here").on_click(cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.open_at_revision(at.clone(), cx)
                        })))
                    })
                    .when(here, |d| {
                        d.child(Button::new(("gg-file-open", i)).ghost().xsmall().icon(icon("external-link")).tooltip("Open the file").on_click(cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.open_file(&open, cx)
                        })))
                    }),
            )
            .into_any_element()
    }

    pub fn render_sheet(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let s = self.sheet.as_ref()?;
        let pal = tokens::p(cx);
        let many = self.panel_data.as_ref().is_some_and(|p| p.files.len() > 1);
        let body = match (&s.state, &s.error) {
            (Some(state), _) => div().size_full().child(super::super::diff::styled(Diff::new(state)).header_visible(false).border_0()).into_any_element(),
            (None, Some(e)) => div().p(sz(16.)).text_size(sz(tokens::text::SM)).text_color(pal.text_muted).child(e.clone()).into_any_element(),
            (None, None) => div().size_full().flex().items_center().justify_center().child(Spinner::new()).into_any_element(),
        };
        let stat = mothr_core::DiffStats { added: s.change.added, removed: s.change.removed };
        Some(
            v_flex()
                .flex_none()
                .h(relative(0.46))
                .border_t_1()
                .border_color(pal.border_strong)
                .bg(pal.surface)
                .child(
                    h_flex()
                        .flex_none()
                        .h(sz(32.))
                        .pl(sz(12.))
                        .pr(sz(6.))
                        .gap(sz(8.))
                        .items_center()
                        .border_b_1()
                        .border_color(pal.border)
                        .text_size(sz(tokens::text::SM))
                        .child(icon("file-diff").size(sz(13.)).text_color(pal.text_muted))
                        .child(div().min_w_0().truncate().child(match &s.change.old_path {
                            Some(old) => format!("{old} → {}", s.change.path),
                            None => s.change.path.clone(),
                        }))
                        .child(super::super::diff::stat_label(stat, &pal))
                        .child(div().flex_1())
                        .when(many, |d| {
                            d.child(Button::new("gg-file-prev").ghost().xsmall().icon(icon("chevron-up")).tooltip("Previous file").on_click(cx.listener(|this, _, _, cx| this.step_file(-1, cx))))
                                .child(Button::new("gg-file-next").ghost().xsmall().icon(icon("chevron-down")).tooltip("Next file").on_click(cx.listener(|this, _, _, cx| this.step_file(1, cx))))
                        })
                        .child(Button::new("gg-sheet-close").ghost().xsmall().icon(icon("x")).tooltip("Close (Esc)").on_click(cx.listener(|this, _, _, cx| {
                            this.sheet = None;
                            cx.notify();
                        }))),
                )
                .child(div().flex_1().min_h_0().child(body))
                .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::{Entry, FileChange, FileStatus, tree};
    use std::collections::HashSet;

    fn files(paths: &[&str]) -> Vec<FileChange> {
        paths.iter().map(|p| FileChange { path: p.to_string(), old_path: None, status: FileStatus::Modified, added: 0, removed: 0, binary: false }).collect()
    }

    #[test]
    fn single_folders_share_a_line_and_folders_come_first() {
        let f = files(&["README.md", "src/app/main.rs", "src/app/util/a.rs", "src/app/util/b.rs", "docs/x.md", "src/apple.rs"]);
        let shown: Vec<String> = tree(&f, &HashSet::new())
            .iter()
            .map(|e| match e {
                Entry::Folder(n, _, d) => format!("{}{n}/", " ".repeat(*d)),
                Entry::File(i, d) => format!("{}{}", " ".repeat(*d), f[*i].path.rsplit('/').next().unwrap()),
            })
            .collect();
        assert_eq!(shown, ["docs/", " x.md", "src/", " app/", "  util/", "   a.rs", "   b.rs", "  main.rs", " apple.rs", "README.md"]);
        let deep = files(&["a/b/c/one.rs", "a/b/c/two.rs"]);
        assert_eq!(tree(&deep, &HashSet::new())[0], Entry::Folder("a/b/c".into(), "a/b/c".into(), 0));
        assert_eq!(tree(&deep, &HashSet::from(["a/b/c".to_string()])).len(), 1);
    }
}
