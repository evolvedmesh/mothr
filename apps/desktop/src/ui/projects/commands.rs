//! The Repos page, for the command palette. An open repo adds its own (`browser/commands.rs`).

use super::*;
use crate::ui::menus::copy_text;
use crate::ui::palette::Commands;

impl ProjectsPage {
    pub fn commands(this: &Entity<Self>, out: &mut Commands, window: &mut Window, cx: &mut App) {
        let p = this.read(cx);
        let store = p.store.clone();
        out.send(&store, "Repos", "Look for Repos Again", AppCommand::RescanProjects).alias("Rescan Repos");
        out.on(this, "Repos", "Add a Repo…", |p, window, cx| p.add_folder(window, cx)).alias("Add Folder");
        if let Some(browser) = p.open.clone() {
            return ProjectBrowser::commands(&browser, out, window, cx);
        }
        // What the page's own menu offers for a repo in the list.
        let hits: Vec<ProjectRef> = p.hits.iter().take(200).map(|h| h.project.clone()).collect();
        if hits.is_empty() {
            return;
        }
        let local = store.read(cx).hub.is_local();
        type Does = fn(&Entity<Store>, &Entity<ProjectsPage>, &ProjectRef, &mut Window, &mut App);
        let mut all: Vec<(&str, Does)> = vec![
            ("Pin or Unpin a Repo…", |store, _, p, window, cx| {
                let command = AppCommand::PinProject { path: p.path.clone(), pinned: !p.pinned };
                store.update(cx, |s, cx| {
                    s.dispatch(command, window, cx);
                })
            }),
            ("Copy a Repo's Path…", |_, _, p, window, cx| copy_text(p.path.display().to_string(), window, cx)),
        ];
        if local {
            all.push(("Show a Repo in Its Folder…", |_, _, p, _, cx| cx.reveal_path(&p.path)));
        }
        for (title, does) in all {
            let (store, me, hits) = (store.clone(), this.clone(), hits.clone());
            out.pick("Repos", title, "Which repo", move |out, _, _| {
                for p in &hits {
                    let (store, me, repo) = (store.clone(), me.clone(), p.clone());
                    out.add("", p.name.clone(), move |window, cx| does(&store, &me, &repo, window, cx))
                        .detail(tildify(&p.path))
                        .icon(if p.pinned { "pin" } else { "folder-git-2" });
                }
            });
        }
    }

    /// The repo whose files are on screen.
    pub fn open_path(&self, cx: &App) -> Option<PathBuf> {
        self.open.as_ref().map(|b| b.read(cx).project_path())
    }
}
