//! What the artifact panel does, for the command palette.

use super::*;
use crate::ui::palette::Commands;

/// Exporting the artifact `t` names, one item per format.
pub fn export_commands(out: &mut Commands, kind: ArtifactKind, t: &Target) {
    for format in mothr_artifacts::formats(kind).into_iter().filter(|f| mothr_artifacts::unavailable(kind, *f).is_none()) {
        let t = t.clone();
        out.add("", format.label(kind), move |window, cx| save_as(&t, format, window, cx)).icon(if format == Format::Source { "file-down" } else { "download" });
    }
}

impl ArtifactPanel {
    pub fn commands(this: &Entity<Self>, out: &mut Commands, cx: &App) {
        let p = this.read(cx);
        let Some(shown) = p.shown.clone() else { return };
        if let Some(web) = &p.web {
            WebPane::commands(web, out, cx);
        }
        out.on(this, "Artifact", "Close Artifact", |_, _, cx| cx.emit(ArtifactEvent::Close));
        out.on(this, "Artifact", "Back to All Files", |_, _, cx| cx.emit(ArtifactEvent::Files));
        if shown.kind == ArtifactKind::Link {
            return;
        }
        let (target, kind) = (p.target(), shown.kind);
        if matches!(kind, ArtifactKind::Document | ArtifactKind::Slides) {
            let target = target.clone();
            out.add("Artifact", "Copy Markdown", move |window, cx| copy_source(&target, window, cx));
        }
        out.pick("Artifact", "Export…", format!("Save “{}” as", shown.title), move |out, _, _| export_commands(out, kind, &target)).alias("Download Artifact").about("pdf word powerpoint docx pptx html markdown");
        let shares = &p.store.read(cx).shares;
        let share = shares.of(p.session, &p.entry);
        out.on(this, "Artifact", if share.is_some() { "Change the Public Link…" } else { "Share With a Link…" }, |p, window, cx| p.share(window, cx)).id("artifact.share").about("public url publish");
        if let Some(url) = share.and_then(|s| shares.url(s)) {
            out.copy("Artifact", "Copy the Public Link", url);
        }
        out.on(this, "Artifact", "Open the File", |p, _, cx| p.open_file(cx)).detail(file_label(&shown.path));
        if p.hub.is_local() {
            out.on(this, "Artifact", "Show in Folder", |p, _, cx| {
                if let Some(f) = p.file() {
                    cx.reveal_path(&f);
                }
            });
        }
        if shown.versions.len() > 1 {
            let (panel, now) = (this.clone(), p.version);
            out.pick("Artifact", "Show Another Version…", "Which version", move |out, _, _| {
                out.item(&panel, "Latest", |p, _, cx| p.pick_version(None, cx)).on(now.is_none());
                for (i, v) in shown.versions.iter().enumerate().rev() {
                    out.item(&panel, format!("Version {}", i + 1), move |p, _, cx| p.pick_version(Some(i + 1), cx)).detail(relative_time(v.at)).on(now == Some(i + 1));
                }
            });
        }
        if let Body::Slides(deck) = &p.body {
            let n = deck.slides.len();
            out.on(this, "Artifact", "Next Slide", |p, _, cx| p.go(p.slide + 1, cx));
            out.on(this, "Artifact", "Previous Slide", |p, _, cx| p.go(p.slide.saturating_sub(1), cx));
            let (panel, at) = (this.clone(), p.slide);
            out.pick("Artifact", "Go to a Slide…", "Which slide", move |out, _, _| {
                for i in 0..n {
                    out.item(&panel, format!("Slide {}", i + 1), move |p, _, cx| p.go(i, cx)).on(i == at);
                }
            });
        }
    }
}
