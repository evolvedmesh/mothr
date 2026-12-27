//! What can be done in an open repo, for the command palette.

use super::*;
use crate::ui::git_graph::GitGraph;
use crate::ui::menus::copy_text;
use crate::ui::palette::Commands;

impl ProjectBrowser {
    pub fn commands(this: &Entity<Self>, out: &mut Commands, window: &mut Window, cx: &mut App) {
        const C: &str = "Repo";
        if let Some(g) = this.read(cx).graph.clone().filter(|_| this.read(cx).graph_open) {
            GitGraph::commands(&g, out, window, cx);
        }
        let b = this.read(cx);
        let (repo, store) = (b.project.clone(), b.store.clone());
        let local = store.read(cx).hub.is_local();
        let new = repo.clone();
        out.on(this, C, "New Chat Here", move |_, _, cx| cx.emit(BrowserEvent::NewChat(new.clone()))).detail(repo.name.clone());
        out.on(this, C, if b.graph_open { "Show the Files" } else { "Show the Git Graph" }, |b, window, cx| b.toggle_graph(window, cx)).id("repo.graph").alias("Toggle Git Graph").about("commits history log");
        let pinned = repo.pinned || store.read(cx).pinned.iter().any(|x| x.path == repo.path);
        let path = repo.path.clone();
        out.on(this, C, if pinned { "Unpin This Repo" } else { "Pin This Repo" }, move |b, window, cx| {
            b.project.pinned = !pinned;
            let command = AppCommand::PinProject { path: path.clone(), pinned: !pinned };
            b.store.update(cx, |s, cx| {
                s.dispatch(command, window, cx);
            });
        })
        .id("repo.pin");
        out.on(this, C, "All Repos", |_, _, cx| cx.emit(BrowserEvent::Back)).alias("Back to the Repo List");
        out.on(this, C, if b.fullscreen { "Leave Full Screen" } else { "Full Screen with File Tree" }, |b, _, cx| {
            let on = !b.fullscreen;
            b.set_fullscreen(on, cx);
        })
        .id("repo.full")
        .keys("f11");
        out.copy(C, "Copy the Repo's Path", repo.path.display().to_string());
        if local {
            let path = repo.path.clone();
            out.add(C, "Show the Repo in Its Folder", move |_, cx| cx.reveal_path(&path)).alias("Open in File Manager");
        }

        // Files.
        out.on(this, C, "Go to File…", |b, window, cx| {
            if b.graph_open {
                b.toggle_graph(window, cx);
            }
            b.focus_finder(window, cx);
        })
        .action(GoToFile)
        .alias("Find File")
        .alias("Open File");
        out.on(this, C, "Reload Files", |b, window, cx| b.refresh(window, cx)).alias("Refresh");
        if let Some(Loaded::Ready(l)) = b.dirs.get(&b.dir) {
            let (me, entries) = (this.clone(), l.entries.clone());
            out.pick(C, "Open From This Folder…", "Which file or folder", move |out, _, _| {
                for e in &entries {
                    let (path, dir) = (e.path.clone(), e.dir);
                    out.item(&me, e.name.clone(), move |b, window, cx| if dir { b.browse(path.clone(), window, cx) } else { b.open_file(path.clone(), window, cx) }).icon(if dir { "folder" } else { "file" });
                }
            })
            .detail(if b.dir.is_empty() { repo.name.clone() } else { b.dir.clone() });
        }
        if b.file.is_some() || !b.dir.is_empty() {
            out.on(this, C, "Up One Folder", |b, window, cx| {
                let up = if b.file.is_some() { b.dir.clone() } else { parent_path(&b.dir).to_string() };
                b.browse(up, window, cx);
            })
            .alias("Close the File");
        }
        if b.fullscreen {
            out.on(this, C, if b.tree_open { "Hide the File Tree" } else { "Show the File Tree" }, |b, _, cx| {
                b.tree_open = !b.tree_open;
                cx.notify();
            })
            .id("repo.tree");
            out.on(this, C, "Collapse Folders", |b, _, cx| {
                b.expanded.clear();
                cx.notify();
            });
        }
        if let Some(doc) = &b.file {
            let full = b.root().join(&doc.path);
            out.add(C, "Copy the File's Path", {
                let full = full.display().to_string();
                move |window, cx| copy_text(full.clone(), window, cx)
            });
            if local {
                out.add(C, "Show the File in Its Folder", move |_, cx| cx.reveal_path(&full));
            }
            if doc.markdown.is_some() {
                let source = doc.source;
                out.on(this, C, if source { "Show the Preview" } else { "Show the Source" }, move |b, window, cx| b.set_source(!source, window, cx)).id("repo.source").alias("Toggle Markdown Preview");
            }
        }
        if let Some(doc) = b.file.as_ref().or(b.readme.as_ref()).filter(|d| d.outline.len() > 1) {
            let (me, outline) = (this.clone(), doc.outline.clone());
            out.pick(C, "Go to Heading…", "Which heading", move |out, _, _| {
                for h in &outline {
                    let to = h.clone();
                    out.item(&me, format!("{}{}", "  ".repeat(h.level.saturating_sub(1) as usize), h.text), move |b, _, cx| b.reveal_heading(&to, cx));
                }
            })
            .alias("Go to Section");
        }
    }
}
