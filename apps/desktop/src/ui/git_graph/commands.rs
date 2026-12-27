//! What the git graph on screen can do, for the command palette: its toolbar, and everything its
//! right-click menus offer, asking for which branch, commit, tag or stash.

use super::menus::Entry;
use super::*;
use crate::ui::menus::copy_text;
use crate::ui::palette::Commands;
use text::Web;

/// A kind of thing in the graph that has a right-click menu.
#[derive(Clone, Copy, PartialEq)]
enum Group {
    Branch,
    Remote,
    Commit,
    Tag,
    Stash,
}

impl Group {
    const ALL: [Group; 5] = [Group::Branch, Group::Remote, Group::Commit, Group::Tag, Group::Stash];

    fn category(self) -> &'static str {
        match self {
            Group::Branch => "Git Branch",
            Group::Remote => "Git Remote Branch",
            Group::Commit => "Git Commit",
            Group::Tag => "Git Tag",
            Group::Stash => "Git Stash",
        }
    }

    fn which(self) -> &'static str {
        match self {
            Group::Branch => "which branch",
            Group::Remote => "which remote branch",
            Group::Commit => "which commit",
            Group::Tag => "which tag",
            Group::Stash => "which stash",
        }
    }

    fn icon(self) -> &'static str {
        match self {
            Group::Branch => "git-branch",
            Group::Remote => "cloud",
            Group::Commit => "git-commit-horizontal",
            Group::Tag => "tag",
            Group::Stash => "archive",
        }
    }
}

/// A menu's label as the palette asks with it: "Checkout Branch" → "Checkout Branch…".
fn asking(label: &str) -> String {
    format!("{}…", label.trim_end_matches('…'))
}

impl GitGraph {
    pub fn commands(this: &Entity<Self>, out: &mut Commands, _: &mut Window, cx: &App) {
        let g = this.read(cx);
        // A question over the graph comes first.
        if g.dialog.is_some() {
            out.on(this, "Git Graph", "Close the Question", |g, window, cx| g.close_dialog(window, cx)).alias("Cancel");
        }
        if let Some(kind) = g.snap.operation.filter(|_| g.busy.is_none()) {
            let (what, kind, conflicts) = (words::operation(kind.kind), kind.kind, kind.conflicts);
            if conflicts == 0 {
                out.on(this, "Git", format!("Continue the {what}"), move |g, window, cx| g.run(vec![Action::Continue(kind)], window, cx));
            }
            out.on(this, "Git", format!("Abort the {what}…"), move |g, window, cx| g.ask_abort(kind, window, cx));
        }
        Self::toolbar(g, this, out);
        for entry in g.menu_of(&Target::Uncommitted) {
            if let Entry::Item { label, run, .. } = entry {
                out.on(this, "Git", label.to_string(), move |g, window, cx| run(g, window, cx));
            }
        }
        for group in Group::ALL {
            Self::group(g, this, group, out);
        }
        Self::open_row(g, this, out);
    }

    fn toolbar(g: &Self, this: &Entity<Self>, out: &mut Commands) {
        const C: &str = "Git Graph";
        out.on(this, C, "Find a Commit…", |g, window, cx| g.open_find(window, cx)).keys("secondary-f").alias("Search Commits");
        if g.find.is_some() {
            out.on(this, C, "Next Match", |g, _, cx| g.step_match(1, cx));
            out.on(this, C, "Previous Match", |g, _, cx| g.step_match(-1, cx));
            out.on(this, C, "Close Find", |g, window, cx| g.close_find(window, cx));
        }
        if g.snap.head.is_some() {
            out.on(this, C, "Go to What Is Checked Out", |g, _, cx| g.go_to_head(cx)).keys("secondary-h").alias("Scroll to HEAD");
        }
        if !g.snap.remotes.is_empty() {
            out.on(this, "Git", "Fetch From All Remotes", |g, _, cx| g.fetch(true, cx)).detail("git fetch --all --prune").alias("Git Fetch");
        }
        out.on(this, C, "Reload", |g, _, cx| g.reload(cx)).keys("secondary-r").alias("Refresh");
        out.on(this, "Git", "Clean Up Branches…", |g, window, cx| g.start_cleanup(window, cx)).detail("Merged ones, and those gone from the remote").alias("Delete Merged Branches");
        out.on(this, "Git", "Add a Remote…", |g, window, cx| g.ask_add_remote(window, cx));
        for r in &g.snap.remotes {
            let (fetch, edit, remove) = (r.clone(), r.clone(), r.clone());
            out.on(this, "Git", format!("Fetch From {r}"), move |g, window, cx| g.run(vec![Action::FetchRemote { remote: fetch.clone(), prune: true }], window, cx));
            out.on(this, "Git", format!("Edit the Remote {r}…"), move |g, window, cx| g.ask_edit_remote(&edit, window, cx));
            out.on(this, "Git", format!("Remove the Remote {r}…"), move |g, window, cx| g.ask_delete_remote(&remove, window, cx));
        }
        let (me, branches, shown) = (this.clone(), g.snap.branches.clone(), g.branches.clone());
        out.pick(C, "Show Only a Branch…", "Which branch to show", move |out, _, _| {
            out.item(&me, "All Branches", |g, _, cx| g.set_branches(vec![], cx)).on(shown.is_empty());
            for b in &branches {
                let name = b.clone();
                out.item(&me, b.clone(), move |g, _, cx| g.set_branches(vec![name.clone()], cx)).icon("git-branch").on(shown.as_slice() == std::slice::from_ref(b));
            }
        })
        .alias("Filter Branches");
        if g.snap.more {
            out.on(this, C, "Load Older Commits", |g, _, cx| g.load_more(cx));
        }
        if !g.snap.stashes.is_empty() {
            out.on(this, C, "Go to the Next Stash", |g, _, cx| g.go_to_stash(false, cx)).keys("secondary-s");
            out.on(this, C, "Go to the Previous Stash", |g, _, cx| g.go_to_stash(true, cx)).keys("secondary-shift-s");
        }
        let (me, first) = (this.clone(), g.open.clone());
        out.pick(C, "Show a Commit…", "Which commit to show", move |out, _, cx| {
            let g = me.read(cx);
            for (target, title, detail) in g.targets(Group::Commit) {
                let Target::Commit(hash) = target else { continue };
                let sel = Sel::Commit(hash);
                let on = first.as_ref() == Some(&sel);
                out.item(&me, title, move |g, _, cx| g.open_details(sel.clone(), cx)).detail(detail).icon(Group::Commit.icon()).on(on);
            }
        })
        .alias("Go to Commit");
        out.on(this, C, "Show Uncommitted Changes", |g, _, cx| g.open_details(Sel::Uncommitted, cx));
        out.on(this, C, "Reset Column Widths", |g, _, cx| {
            g.set_prefs(cx, |p| (p.graph_width, p.date_width, p.author_width, p.hash_width) = (None, None, None, None));
        });
        if g.panel {
            out.on(this, C, if g.full { "Back to the Side" } else { "Show Full Screen" }, |_, _, cx| cx.emit(GitGraphEvent::ToggleFull)).id("git-graph.full").alias("Maximize Git Graph");
        }
    }

    /// The things of a kind, each with what it is called and a word about it. What is in use
    /// (the branch checked out, the commit whose details are open) comes first.
    fn targets(&self, group: Group) -> Vec<(Target, String, String)> {
        let s = &self.snap;
        let mut all: Vec<(Target, String, String)> = match group {
            Group::Branch => s
                .locals
                .iter()
                .map(|b| {
                    let at = match (b.ahead, b.behind) {
                        _ if s.branch.as_ref() == Some(&b.name) => "checked out".to_string(),
                        (0, 0) => String::new(),
                        (a, 0) => format!("{a} ahead"),
                        (0, n) => format!("{n} behind"),
                        (a, n) => format!("{a} ahead, {n} behind"),
                    };
                    (Target::Branch(b.name.clone()), b.name.clone(), at)
                })
                .collect(),
            Group::Remote => s.branches.iter().filter(|b| s.local(b).is_none()).map(|b| (Target::Remote(b.clone()), b.clone(), String::new())).collect(),
            Group::Commit => s
                .commits
                .iter()
                .filter(|c| s.stash_of(&c.hash).is_none())
                .map(|c| (Target::Commit(c.hash.clone()), c.subject.clone(), format!("{} · {}", c.short(), c.author)))
                .collect(),
            Group::Tag => s.tags.iter().map(|t| (Target::Tag(t.clone()), t.clone(), String::new())).collect(),
            Group::Stash => s
                .stashes
                .iter()
                .map(|st| {
                    let subject = self.commit(&st.hash).map(|c| c.subject.clone()).unwrap_or_default();
                    (Target::Stash(st.hash.clone()), st.name.clone(), subject)
                })
                .collect(),
        };
        if let Some(i) = self.in_use(group).and_then(|t| all.iter().position(|(a, ..)| *a == t)) {
            let first = all.remove(i);
            all.insert(0, first);
        }
        all
    }

    fn in_use(&self, group: Group) -> Option<Target> {
        match (group, &self.open) {
            (Group::Branch, _) => self.snap.branch.clone().map(Target::Branch),
            (Group::Commit, Some(Sel::Commit(h))) => Some(Target::Commit(h.clone())),
            (Group::Stash, Some(Sel::Commit(h))) => Some(Target::Stash(h.clone())),
            _ => None,
        }
    }

    /// One command for each thing the menus of a kind offer; which one it is for is asked next.
    fn group(g: &Self, this: &Entity<Self>, group: Group, out: &mut Commands) {
        let labels: Vec<SharedString> = {
            // Every commit offers the same, but for what only the checked-out line can do.
            let some: Vec<Target> = match group {
                Group::Commit => g.snap.head.clone().map(Target::Commit).into_iter().collect(),
                _ => g.targets(group).into_iter().map(|t| t.0).collect(),
            };
            let mut labels: Vec<SharedString> = vec![];
            for t in &some {
                for e in g.menu_of(t) {
                    if let Entry::Item { label, .. } = e
                        && !labels.contains(&label)
                    {
                        labels.push(label);
                    }
                }
            }
            labels
        };
        for label in labels {
            let (me, what) = (this.clone(), label.clone());
            let prompt = format!("{}: {}", label.trim_end_matches('…'), group.which());
            out.pick(group.category(), asking(&label), prompt, move |out, _, cx| {
                let g = me.read(cx);
                let now = g.in_use(group);
                for (target, title, detail) in g.targets(group) {
                    // Commits are many, and the menu of one takes a walk through the history.
                    if group != Group::Commit && !g.menu_of(&target).iter().any(|e| matches!(e, Entry::Item { label, .. } if *label == what)) {
                        continue;
                    }
                    let (what, on) = (what.clone(), now.as_ref() == Some(&target));
                    out.item(&me, title, move |g, window, cx| g.choose(&target, &what, window, cx)).detail(detail).icon(group.icon()).on(on);
                }
            });
        }
    }

    /// As if `label` were clicked in the menu of `target`.
    fn choose(&mut self, target: &Target, label: &str, window: &mut Window, cx: &mut Context<Self>) {
        let run = self.menu_of(target).into_iter().find_map(|e| match e {
            Entry::Item { label: l, run, .. } if l == label => Some(run),
            _ => None,
        });
        match run {
            Some(run) => run(self, window, cx),
            None => self.say(format!("{}: not possible for this one", label.trim_end_matches('…')), cx),
        }
    }

    /// The details open below a row, and the file open from them.
    fn open_row(g: &Self, this: &Entity<Self>, out: &mut Commands) {
        const C: &str = "Git Graph";
        let Some(open) = g.open.clone() else { return };
        out.on(this, C, "Close the Details", |g, _, cx| g.close_details(cx)).keys("escape");
        if let (Sel::Commit(hash), None) = (&open, &g.against) {
            if let Some(web) = g.web() {
                out.link(C, format!("Open This Commit on {}", web.host.label()), Web::commit(&web, hash));
            }
            let row = g.row_of(&open);
            if let Some(parent) = row.and_then(|r| g.parent_of(r, false)).and_then(|r| g.sel_at(r)) {
                out.on(this, C, "Go to the Parent Commit", move |g, _, cx| g.open_details(parent.clone(), cx)).keys("secondary-down");
            }
            if let Some(child) = row.and_then(|r| g.child_of(r, false)).and_then(|r| g.sel_at(r)) {
                out.on(this, C, "Go to the Child Commit", move |g, _, cx| g.open_details(child.clone(), cx)).keys("secondary-up");
            }
        }
        if g.against.is_some() {
            let first = open.clone();
            out.on(this, C, "Stop Comparing", move |g, window, cx| g.compare_with(first.clone(), window, cx));
        }
        let me = this.clone();
        out.pick(C, "Compare With Another Commit…", "Which commit to compare with", move |out, _, cx| {
            let g = me.read(cx);
            if open != Sel::Uncommitted {
                out.item(&me, "Uncommitted Changes", |g, window, cx| g.compare_with(Sel::Uncommitted, window, cx));
            }
            for (target, title, detail) in g.targets(Group::Commit) {
                let Target::Commit(hash) = target else { continue };
                let other = Sel::Commit(hash);
                if other != open {
                    out.item(&me, title, move |g, window, cx| g.compare_with(other.clone(), window, cx)).detail(detail).icon(Group::Commit.icon());
                }
            }
        });
        let Some(panel) = &g.panel_data else { return };
        if panel.files.is_empty() {
            return;
        }
        let reviewing = g.reviewing();
        out.on(this, C, if reviewing { "End the Review" } else { "Start a Review" }, |g, _, cx| g.toggle_review(cx)).id("git-graph.review").detail("Files you haven't looked at are bold");
        let (me, files, sheet) = (this.clone(), panel.files.clone(), g.sheet.as_ref().map(|s| s.change.path.clone()));
        out.pick(C, "Show a File's Changes…", "Which file", move |out, _, _| {
            for f in &files {
                let change = f.clone();
                out.item(&me, f.path.clone(), move |g, _, cx| g.show_file(change.clone(), cx)).detail(format!("+{} −{}", f.added, f.removed)).icon("file").on(sheet.as_ref() == Some(&f.path));
            }
        });
        let files = panel.files.clone();
        out.pick(C, "Copy a File's Path…", "Which file", move |out, _, _| {
            for f in &files {
                let path = f.path.clone();
                out.add("", f.path.clone(), move |window, cx| copy_text(path.clone(), window, cx)).icon("file");
            }
        });
        if !g.git.is_remote() {
            for (title, then) in [("Open a File…", false), ("Open a File as It Was Here…", true)] {
                let (me, files) = (this.clone(), panel.files.clone());
                out.pick(C, title, "Which file", move |out, _, _| {
                    for f in files.iter().filter(|f| !then || (f.status != mothr_git::FileStatus::Deleted && !f.binary)) {
                        let path = f.path.clone();
                        out.item(&me, f.path.clone(), move |g, _, cx| if then { g.open_at_revision(path.clone(), cx) } else { g.open_file(&path, cx) }).icon("file");
                    }
                });
            }
        }
        if g.sheet.is_some() {
            if panel.files.len() > 1 {
                out.on(this, C, "Next File", |g, _, cx| g.step_file(1, cx));
                out.on(this, C, "Previous File", |g, _, cx| g.step_file(-1, cx));
            }
            out.on(this, C, "Close the File's Changes", |g, _, cx| {
                g.sheet = None;
                cx.notify();
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::asking;

    #[test]
    fn a_label_asks_once() {
        assert_eq!(asking("Checkout Branch"), "Checkout Branch…");
        assert_eq!(asking("Rename Branch…"), "Rename Branch…");
    }
}
