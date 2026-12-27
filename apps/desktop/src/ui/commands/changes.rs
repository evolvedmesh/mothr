//! What the Changes panel does, for the command palette.

use crate::ui::palette::Commands;
use gpui_kit::component::diff::DiffMode;
use gpui_kit::*;
use mothr_ui::changes::{ChangesEvent, ChangesPanel};

/// `local` says the repo is on this computer, where its folders can be shown.
pub fn commands(this: &Entity<ChangesPanel>, local: bool, out: &mut Commands, cx: &App) {
    let p = this.read(cx);
    if p.mode(cx) == DiffMode::Split {
        out.on(this, "Changes", "Show Diffs in One Column", |p, _, cx| p.set_mode(DiffMode::Unified, cx)).id("changes.mode").alias("Unified Diff").alias("Toggle Split Diff");
    } else {
        out.on(this, "Changes", "Show Diffs Side by Side", |p, _, cx| p.set_mode(DiffMode::Split, cx)).id("changes.mode").alias("Split Diff").alias("Toggle Split Diff");
    }
    if let Some(all) = p.shows_all(cx) {
        out.on(this, "Changes", if all { "Show Only the Agent's Edits" } else { "Show All Changes in the Repo" }, move |p, _, cx| p.set_all(!all, cx)).id("changes.source");
    }
    let files = p.files(cx);
    if !files.is_empty() {
        let (panel, list) = (this.clone(), files.clone());
        out.pick("Changes", "Go to a Changed File…", "Which file's diff to show", move |out, _, _| {
            for f in &list {
                let file = f.clone();
                out.item(&panel, f.name.clone(), move |p, _, cx| p.scroll_to_file(&file, cx)).detail(f.folder.clone());
            }
        });
        let list = files.clone();
        out.pick("Changes", "Copy the Path of a Changed File…", "Which file", move |out, _, _| {
            for f in &list {
                out.copy("", f.name.clone(), f.path.display().to_string()).detail(f.folder.clone());
            }
        });
        if local {
            out.pick("Changes", "Show a Changed File in Its Folder…", "Which file", move |out, _, _| {
                for f in &files {
                    let path = f.path.clone();
                    out.add("", f.name.clone(), move |_, cx| cx.reveal_path(&path)).detail(f.folder.clone());
                }
            });
        }
    }
    out.on(this, "Changes", "Close Changes", |_, _, cx| cx.emit(ChangesEvent::Close));
}
