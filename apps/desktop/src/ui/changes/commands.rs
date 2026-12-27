//! What the Changes panel does, for the command palette.

use super::*;
use crate::ui::palette::Commands;

impl ChangesPanel {
    pub fn commands(this: &Entity<Self>, out: &mut Commands, cx: &App) {
        let p = this.read(cx);
        let store = p.store.read(cx);
        if p.diff.read(cx).mode() == DiffMode::Split {
            out.on(this, "Changes", "Show Diffs in One Column", |p, _, cx| p.set_mode(DiffMode::Unified, cx)).id("changes.mode").alias("Unified Diff").alias("Toggle Split Diff");
        } else {
            out.on(this, "Changes", "Show Diffs Side by Side", |p, _, cx| p.set_mode(DiffMode::Split, cx)).id("changes.mode").alias("Split Diff").alias("Toggle Split Diff");
        }
        if store.session(p.id).is_some_and(|s| switchable(&s.meta, p.in_repo)) {
            let all = p.all;
            out.on(this, "Changes", if all { "Show Only the Agent's Edits" } else { "Show All Changes in the Repo" }, move |p, _, cx| p.set_all(!all, cx)).id("changes.source");
        }
        if !p.sections.is_empty() {
            let (panel, sections, local) = (this.clone(), p.sections.clone(), store.hub.is_local());
            let project = store.session(p.id).map(|s| s.meta.cwd().to_path_buf()).unwrap_or_default();
            let (sections2, project2) = (sections.clone(), project.clone());
            out.pick("Changes", "Go to a Changed File…", "Which file's diff to show", move |out, _, _| {
                for s in sections.iter() {
                    let label = s.label.clone();
                    out.item(&panel, s.name(), move |p, _, cx| p.diff.update(cx, |d, cx| d.scroll_to_file(&label, cx))).detail(s.folder(&project));
                }
            });
            out.pick("Changes", "Copy the Path of a Changed File…", "Which file", move |out, _, _| {
                for s in sections2.iter() {
                    out.copy("", s.name(), s.path.display().to_string()).detail(s.folder(&project2));
                }
            });
            if local {
                let (sections, project) = (p.sections.clone(), store.session(p.id).map(|s| s.meta.cwd().to_path_buf()).unwrap_or_default());
                out.pick("Changes", "Show a Changed File in Its Folder…", "Which file", move |out, _, _| {
                    for s in sections.iter() {
                        let path = s.path.clone();
                        out.add("", s.name(), move |_, cx| cx.reveal_path(&path)).detail(s.folder(&project));
                    }
                });
            }
        }
        out.on(this, "Changes", "Close Changes", |_, _, cx| cx.emit(ChangesEvent::Close));
    }
}
