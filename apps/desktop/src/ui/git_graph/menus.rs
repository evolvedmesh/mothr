//! The right-click menus: the same actions, in the same order, as in VS Code's Git Graph.

use super::super::menus::copy_text;
use super::dialogs::What;
use super::{GitGraph, GitGraphEvent};
use gpui_kit::component::menu::PopupMenuItem;
use gpui_kit::*;
use mothr_git::Action;
use std::rc::Rc;

/// What was right-clicked.
#[derive(Clone, PartialEq, Debug)]
pub enum Target {
    Uncommitted,
    /// A commit's row, by hash.
    Commit(String),
    Stash(String),
    Branch(String),
    /// `origin/topic`.
    Remote(String),
    Tag(String),
    /// The column headers.
    Columns,
}

type Do = Rc<dyn Fn(&mut GitGraph, &mut Window, &mut Context<GitGraph>)>;

/// A line of a menu; the command palette offers the same ones (`commands.rs`).
pub enum Entry {
    Item { label: SharedString, on: Option<bool>, run: Do },
    Line,
}

#[derive(Default)]
pub struct Builder(Vec<Entry>);

impl Builder {
    fn push(mut self, label: impl Into<SharedString>, on: Option<bool>, f: impl Fn(&mut GitGraph, &mut Window, &mut Context<GitGraph>) + 'static) -> Self {
        self.0.push(Entry::Item { label: label.into(), on, run: Rc::new(f) });
        self
    }

    fn item(self, label: impl Into<SharedString>, f: impl Fn(&mut GitGraph, &mut Window, &mut Context<GitGraph>) + 'static) -> Self {
        self.push(label, None, f)
    }

    fn item_if(self, on: bool, label: impl Into<SharedString>, f: impl Fn(&mut GitGraph, &mut Window, &mut Context<GitGraph>) + 'static) -> Self {
        if on { self.item(label, f) } else { self }
    }

    fn checked(self, label: impl Into<SharedString>, on: bool, f: impl Fn(&mut GitGraph, &mut Window, &mut Context<GitGraph>) + 'static) -> Self {
        self.push(label, Some(on), f)
    }

    fn copy(self, label: &'static str, text: impl Into<String>) -> Self {
        let text = text.into();
        self.item(label, move |_, window, cx| copy_text(text.clone(), window, cx))
    }

    fn line(mut self) -> Self {
        self.0.push(Entry::Line);
        self
    }
}

impl GitGraph {
    pub fn open_menu(&mut self, target: Target, at: Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let me = cx.entity().downgrade();
        let host = self.menu.clone();
        self.menu_on = Some(target.clone());
        let entries = self.menu_of(&target);
        host.open(at, window, cx, |menu, _, _| {
            entries.into_iter().fold(menu, |menu, entry| match entry {
                Entry::Line => menu.separator(),
                Entry::Item { label, on, run } => {
                    let me = me.clone();
                    let item = PopupMenuItem::new(label).on_click(move |_, window, cx| {
                        me.update(cx, |t, cx| run(t, window, cx)).ok();
                    });
                    menu.item(match on {
                        Some(on) => item.checked(on),
                        None => item,
                    })
                }
            })
        });
    }

    /// What can be done with `target`.
    pub fn menu_of(&self, target: &Target) -> Vec<Entry> {
        let b = Builder::default();
        let b = match target {
            Target::Uncommitted => b
                .item("Stash uncommitted changes…", |t, w, cx| t.ask_stash(w, cx))
                .line()
                .item("Reset uncommitted changes…", |t, w, cx| t.ask_reset_changes(w, cx))
                .item("Clean untracked files…", |t, w, cx| t.ask_clean(w, cx))
                .menu_if(self.panel, |b| b.line().item("Open Changes Panel", |_, _, cx| cx.emit(GitGraphEvent::OpenChanges))),
            Target::Commit(hash) => self.commit_menu(b, hash.clone()),
            Target::Stash(hash) => {
                let Some(s) = self.snap.stash_of(hash).cloned() else { return vec![] };
                let (a, c, d, e) = (s.clone(), s.clone(), s.clone(), s.clone());
                b.item("Apply Stash…", move |t, w, cx| t.ask_stash_apply(&a, false, w, cx))
                    .item("Create Branch from Stash…", move |t, w, cx| t.ask_stash_branch(&c, w, cx))
                    .item("Pop Stash…", move |t, w, cx| t.ask_stash_apply(&d, true, w, cx))
                    .item("Drop Stash…", move |t, w, cx| t.ask_stash_drop(&e, w, cx))
                    .line()
                    .copy("Copy Stash Name to Clipboard", s.name)
                    .copy("Copy Stash Hash to Clipboard", s.hash)
            }
            Target::Branch(name) => self.branch_menu(b, name.clone()),
            Target::Remote(full) => self.remote_menu(b, full.clone()),
            Target::Tag(name) => {
                let n = || name.clone();
                let (details, delete, push, zip) = (n(), n(), n(), n());
                b.item_if(self.snap.annotated.contains(name), "View Details", move |t, w, cx| t.show_tag(&details, w, cx))
                    .item("Delete Tag…", move |t, w, cx| t.ask_delete_tag(&delete, w, cx))
                    .item_if(!self.snap.remotes.is_empty(), "Push Tag…", move |t, w, cx| t.ask_push_tag(&push, w, cx))
                    .line()
                    .item_if(!self.git.is_remote(), "Create Archive", move |t, w, cx| t.archive(zip.clone(), w, cx))
                    .copy("Copy Tag Name to Clipboard", n())
            }
            Target::Columns => {
                let p = &self.prefs;
                b.checked("Date", p.show_date, |t, _, cx| t.set_prefs(cx, |p| p.show_date = !p.show_date))
                    .checked("Author", p.show_author, |t, _, cx| t.set_prefs(cx, |p| p.show_author = !p.show_author))
                    .checked("Commit", p.show_hash, |t, _, cx| t.set_prefs(cx, |p| p.show_hash = !p.show_hash))
                    .line()
                    .item("Reset Column Widths", |t, _, cx| {
                        t.set_prefs(cx, |p| (p.graph_width, p.date_width, p.author_width, p.hash_width) = (None, None, None, None));
                    })
            }
        };
        b.0
    }

    fn commit_menu(&self, b: Builder, hash: String) -> Builder {
        let h = || hash.clone();
        let (tag, branch, out, pick, revert, drop, merge, rebase, reset) = (h(), h(), h(), h(), h(), h(), h(), h(), h());
        let subject = self.commit(&hash).map(|c| c.subject.clone()).unwrap_or_default();
        b.item("Add Tag…", move |t, w, cx| t.ask_add_tag(&tag, "", w, cx))
            .item("Create Branch…", move |t, w, cx| t.ask_create_branch(&branch, w, cx))
            .line()
            .item("Checkout…", move |t, w, cx| t.ask_check_out_commit(&out, w, cx))
            .item("Cherry Pick…", move |t, w, cx| t.ask_cherry_pick(&pick, w, cx))
            .item("Revert…", move |t, w, cx| t.ask_revert(&revert, w, cx))
            .item_if(self.can_drop(&hash), "Drop…", move |t, w, cx| t.ask_drop(&drop, w, cx))
            .line()
            .item("Merge into current branch…", move |t, w, cx| t.ask_merge(&merge, What::Commit, w, cx))
            .item("Rebase current branch on this Commit…", move |t, w, cx| t.ask_rebase(&rebase, What::Commit, w, cx))
            .item("Reset current branch to this Commit…", move |t, w, cx| t.ask_reset(&reset, w, cx))
            .line()
            .copy("Copy Commit Hash to Clipboard", h())
            .copy("Copy Commit Subject to Clipboard", subject)
    }

    fn branch_menu(&self, b: Builder, name: String) -> Builder {
        let n = || name.clone();
        let current = self.snap.branch.as_deref() == Some(name.as_str());
        let (out, rename, delete, merge, rebase, push, zip) = (n(), n(), n(), n(), n(), n(), n());
        let b = b
            .item_if(!current, "Checkout Branch", move |t, w, cx| t.check_out(&out, w, cx))
            .item("Rename Branch…", move |t, w, cx| t.ask_rename(&rename, w, cx))
            .item_if(!current, "Delete Branch…", move |t, w, cx| t.ask_delete_branch(&delete, w, cx))
            .item_if(!current, "Merge into current branch…", move |t, w, cx| t.ask_merge(&merge, What::Branch, w, cx))
            .item_if(!current, "Rebase current branch on Branch…", move |t, w, cx| t.ask_rebase(&rebase, What::Branch, w, cx))
            .item_if(!self.snap.remotes.is_empty(), "Push Branch…", move |t, w, cx| t.ask_push(&push, w, cx));
        // The form is for a branch the host has.
        let pushed = self.snap.branches.iter().any(|b| *b == format!("origin/{name}"));
        let url = self.web().filter(|_| pushed).map(|w| w.new_pull_request(&name)).unwrap_or_default();
        let b = b.menu_if(!url.is_empty(), |b| b.line().item("Create Pull Request…", move |_, _, cx| cx.open_url(&url)));
        self.dropdown(b.line().item_if(!self.git.is_remote(), "Create Archive", move |t, w, cx| t.archive(zip.clone(), w, cx)), &name).line().copy("Copy Branch Name to Clipboard", n())
    }

    fn remote_menu(&self, b: Builder, full: String) -> Builder {
        let n = || full.clone();
        let (_, branch) = self.split_remote(&full);
        let (out, delete, into, merge, pull, zip) = (n(), n(), n(), n(), n(), n());
        let can_fetch = self.snap.local(&branch).is_some() && self.snap.branch.as_ref() != Some(&branch);
        let b = b
            .item("Checkout Branch…", move |t, w, cx| t.check_out_remote(&out, w, cx))
            .item("Delete Remote Branch…", move |t, w, cx| t.ask_delete_remote_branch(&delete, w, cx))
            .item_if(can_fetch, "Fetch into local branch…", move |t, w, cx| t.ask_fetch_into(&into, w, cx))
            .item("Merge into current branch…", move |t, w, cx| t.ask_merge(&merge, What::Remote, w, cx))
            .item("Pull into current branch…", move |t, w, cx| t.ask_pull(&pull, w, cx));
        self.dropdown(b.line().item_if(!self.git.is_remote(), "Create Archive", move |t, w, cx| t.archive(zip.clone(), w, cx)), &full).line().copy("Copy Branch Name to Clipboard", n())
    }

    /// Showing or hiding a branch, as the Branches dropdown does.
    fn dropdown(&self, b: Builder, name: &str) -> Builder {
        let shown = self.branches.is_empty() || self.branches.iter().any(|b| b == name);
        let n = name.to_string();
        b.item(if shown { "Unselect in Branches Dropdown" } else { "Select in Branches Dropdown" }, move |t, _, cx| t.toggle_branch(&n, cx))
    }

    /// The files of `what` as a zip, where the user says.
    fn archive(&mut self, what: String, window: &mut Window, cx: &mut Context<Self>) {
        let dir = mothr_core::home_dir().join("Downloads");
        let dir = if dir.is_dir() { dir } else { mothr_core::home_dir() };
        let name = format!("{}-{}.zip", self.name, what.replace('/', "-"));
        let rx = cx.prompt_for_new_path(&dir, Some(&name));
        let task = cx.spawn_in(window, async move |this, cx| {
            if let Ok(Ok(Some(path))) = rx.await {
                let _ = this.update_in(cx, |this, window, cx| this.run(vec![Action::Archive { what, path }], window, cx));
            }
        });
        self.tasks.push(task);
    }
}

impl Builder {
    fn menu_if(self, on: bool, f: impl FnOnce(Self) -> Self) -> Self {
        if on { f(self) } else { self }
    }
}
