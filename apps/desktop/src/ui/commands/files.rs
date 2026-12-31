//! What the Files panel and public links do, for the command palette.

use crate::ui::palette::Commands;
use gpui_kit::*;
use mothr_core::{AppCommand, ChatFile, can_share};
use mothr_ui::files::{FilesEvent, FilesPanel};
use mothr_ui::host::HostRef;

pub fn commands(this: &Entity<FilesPanel>, out: &mut Commands, cx: &App) {
    if this.read(cx).can_save(cx) {
        out.on(this, "Files", "Download All Files…", |p, window, cx| p.save_all(window, cx)).id("files.save-all").alias("Export Files").about("zip save");
    }
    out.on(this, "Files", "Close Files", |_, _, cx| cx.emit(FilesEvent::Close));
}

/// Public links to a chat's `files`.
pub fn share_commands(host: &HostRef, files: Vec<ChatFile>, out: &mut Commands, cx: &App) {
    let shares = host.shares(cx).clone();
    let shared: Vec<_> = files.iter().filter_map(|f| Some((f.clone(), shares.of(f.session, &f.entry)?.clone()))).collect();
    let (h, all) = (host.clone(), files.into_iter().filter(can_share).collect::<Vec<_>>());
    if !all.is_empty() {
        out.pick("Files", "Share a File With a Link…", "Which file", move |out, _, _| {
            for f in &all {
                let (h, file) = (h.clone(), f.clone());
                out.add("", f.title.clone(), move |window, cx| mothr_ui::share::open(h.clone(), file.clone(), window, cx)).detail(f.name());
            }
        })
        .id("files.share")
        .about("public url publish");
    }
    let links: Vec<_> = shared.iter().filter_map(|(f, s)| Some((f.title.clone(), shares.url(s)?))).collect();
    if !links.is_empty() {
        out.pick("Files", "Copy a Public Link…", "Which file's link", move |out, _, _| {
            for (title, url) in &links {
                out.copy("", title.clone(), url.clone());
            }
        });
    }
    if !shared.is_empty() {
        let host = host.clone();
        out.pick("Files", "Stop Sharing a File…", "Its link stops working at once", move |out, _, _| {
            for (f, s) in &shared {
                let (host, share) = (host.clone(), s.id.clone());
                out.add("", f.title.clone(), move |window, cx| host.dispatch(AppCommand::StopShare { share: share.clone() }, window, cx)).detail(s.opened());
            }
        });
    }
}
