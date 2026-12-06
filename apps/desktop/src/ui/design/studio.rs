//! The design studio: what the viewer's Live view shows. A design made in Claude Design shows its
//! claude.ai pages; a design made as Mothr design files shows a Storybook generated from them
//! (and a plain live preview when Node isn't there), in Mothr's web window.

use super::export::export_assets;
use super::viewer::DesignViewer;
use super::*;
use crate::ui::kit::relative_time;
use crate::ui::web_pane::{Note, Target, WebPane};
use gpui_kit::*;
use mothr_design::export::{export_html, export_storybook};
use mothr_design::studio::{LiveView as _, Preview, Storybook, StudioState, has_project_storybook, project_dir};
use std::path::PathBuf;
use std::time::Duration;

/// What runs for a design while its Live view is open; dropping it stops it all.
pub(super) struct LiveStudio {
    /// The design's Storybook, once its project is generated.
    storybook: Option<Storybook>,
    preview: Option<Preview>,
    /// The repo's own Storybook, when the user started it.
    repo: Option<Storybook>,
    /// The project is being (re)generated.
    generating: bool,
    /// The design changed meanwhile: generate again.
    stale: bool,
    _poll: Task<()>,
}

/// Where Storybook is installed, and the generated projects live under.
fn runtime_dir() -> PathBuf {
    mothr_core::data_dir().join("design-studio")
}

impl DesignViewer {
    /// Whether this design is made in Claude Design (its newest chat says so).
    pub(super) fn is_claude(&self, cx: &App) -> bool {
        latest_session(self.store.read(cx), &self.project).is_some_and(|s| s.meta.design_engine == Some(DesignEngine::ClaudeDesign))
    }

    pub(super) fn window_key(&self) -> String {
        format!("design:{}", self.project.display())
    }

    pub(super) fn ensure_pane(&mut self, cx: &mut Context<Self>) -> Entity<WebPane> {
        if let Some(p) = &self.pane {
            return p.clone();
        }
        let (key, title) = (self.window_key(), format!("{} · Mothr", self.name(cx)));
        let pane = cx.new(|cx| WebPane::new(key, title, true, cx));
        self.pane = Some(pane.clone());
        pane
    }

    /// The claude.ai pages the design's chats shared, oldest first.
    fn claude_targets(&self, cx: &App) -> Vec<Target> {
        let store = self.store.read(cx);
        let mut pages: Vec<(chrono::DateTime<chrono::Utc>, Target)> = store
            .sessions
            .iter()
            .filter(|s| s.meta.kind == SessionKind::Design && s.meta.parent.is_none() && s.meta.project == self.project)
            .flat_map(|s| s.entries.iter())
            .filter_map(|e| match e {
                Entry::Artifact { kind: ArtifactKind::Link, title, url: Some(url), at, .. } => {
                    let design = url.contains("/design/p/");
                    let page = url.split(['#', '?']).next().unwrap_or(url).trim_start_matches("https://");
                    Some((*at, Target { label: title.clone(), detail: format!("{} · {page}", relative_time(*at)), url: url.clone(), icon: if design { "palette" } else { "layout-template" } }))
                }
                _ => None,
            })
            .collect();
        pages.sort_by_key(|(at, _)| *at);
        pages.into_iter().map(|(_, t)| t).collect()
    }

    /// Give the pane what it should show now: called on every render, it only acts on changes.
    pub(super) fn sync_pane(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let claude = self.is_claude(cx);
        if !claude && !self.live {
            return;
        }
        let pane = self.ensure_pane(cx);
        let (targets, note) = if claude { self.claude_view(cx) } else { self.live_view(cx) };
        pane.update(cx, |p, cx| {
            p.set_targets(targets, window, cx);
            p.set_note(note, cx);
        });
    }

    fn claude_view(&self, cx: &App) -> (Vec<Target>, Option<Note>) {
        let targets = self.claude_targets(cx);
        let session = latest_session(self.store.read(cx), &self.project);
        let busy = session.is_some_and(|s| matches!(s.meta.status, SessionStatus::Working | SessionStatus::Starting));
        let note = if !targets.is_empty() {
            None
        } else if busy {
            Some(Note::Busy("Claude is making the design. It shows here when Claude shares its link.".into()))
        } else if session.is_some_and(|s| s.entries.iter().any(|e| matches!(e, Entry::TurnEnd { .. }))) {
            Some(Note::Problem("Claude hasn't shared a design link yet. Ask it to share the link.\nIf /design isn't available to you, choose Mothr design files for Claude in Settings.".into()))
        } else {
            None
        };
        (targets, note)
    }

    // ------------------------------------------------------------------ Mothr files

    /// Turn the live view on: generate the Storybook project, start Storybook and the preview.
    pub(super) fn start_live(&mut self, cx: &mut Context<Self>) {
        self.live = true;
        if self.studio.is_some() || self.doc.is_empty() {
            return;
        }
        let poll = cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_millis(700)).await;
                if this.update(cx, |_, cx| cx.notify()).is_err() {
                    break;
                }
            }
        });
        self.studio = Some(LiveStudio { storybook: None, preview: None, repo: None, generating: false, stale: false, _poll: poll });
        self.generate(cx);
    }

    /// Write the Storybook project and the preview page from the design as it is now, then
    /// (the first time) start Storybook on it. Storybook picks up changed files by itself.
    fn generate(&mut self, cx: &mut Context<Self>) {
        let Some(studio) = self.studio.as_mut() else { return };
        if std::mem::replace(&mut studio.generating, true) {
            studio.stale = true;
            return;
        }
        let (doc, name) = (self.doc.clone(), self.name(cx));
        let dir = project_dir(&runtime_dir(), &self.project);
        let target = dir.clone();
        cx.spawn(async move |this, cx| {
            let made = cx
                .background_spawn(async move {
                    let assets = export_assets();
                    export_storybook(&doc, &name, &assets, &target)?;
                    anyhow::Ok(export_html(&doc, &name, &assets))
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                let Some(studio) = this.studio.as_mut() else { return };
                studio.generating = false;
                match made {
                    Ok(html) => {
                        match &studio.preview {
                            Some(p) => p.set(html),
                            None => studio.preview = Preview::start(html).ok(),
                        }
                        if studio.storybook.is_none() {
                            studio.storybook = Some(Storybook::for_design(runtime_dir(), dir, || {}));
                        }
                    }
                    Err(e) => tracing::warn!("generating the Storybook project: {e:#}"),
                }
                if std::mem::take(&mut studio.stale) {
                    this.generate(cx);
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// The design's files changed.
    pub(super) fn refresh_live(&mut self, cx: &mut Context<Self>) {
        if self.studio.is_some() && !self.doc.is_empty() {
            self.generate(cx);
        }
    }

    /// Start the repo's own Storybook.
    pub(super) fn start_repo_storybook(&mut self, cx: &mut Context<Self>) {
        if let Some(studio) = self.studio.as_mut().filter(|s| s.repo.is_none()) {
            studio.repo = Some(Storybook::for_repo(self.project.clone(), || {}));
            cx.notify();
        }
    }

    pub(super) fn has_repo_storybook(&self) -> bool {
        has_project_storybook(&self.project)
    }

    pub(super) fn repo_storybook_started(&self) -> bool {
        self.studio.as_ref().is_some_and(|s| s.repo.is_some())
    }

    /// Back to the canvas, or out of the design: stop Storybook and close the window.
    pub(super) fn stop_live(&mut self, cx: &mut Context<Self>) {
        self.live = false;
        self.studio = None;
        if let Some(p) = &self.pane {
            p.update(cx, |p, cx| p.close(cx));
        }
    }

    fn live_view(&self, cx: &App) -> (Vec<Target>, Option<Note>) {
        let _ = cx;
        let Some(studio) = &self.studio else { return (vec![], Some(Note::Busy("Waiting for the agent's first design files".into()))) };
        let mut targets = vec![];
        let mut note = None;
        if let Some(p) = &studio.preview
            && let StudioState::Running(url) = p.state()
        {
            targets.push(Target { label: "Preview".into(), detail: "The whole design on one page. Reloads as the agent saves.".into(), url, icon: "monitor" });
        }
        for (sb, label, detail) in [(&studio.storybook, "Storybook", "Tokens, every component variant and every screen."), (&studio.repo, "Project Storybook", "This repo's own Storybook.")] {
            let Some(sb) = sb else { continue };
            match sb.state() {
                StudioState::Running(url) => targets.push(Target { label: label.into(), detail: detail.into(), url, icon: "book-open" }),
                StudioState::Starting(m) => note = Some(Note::Busy(format!("{label}: {m}"))),
                StudioState::Unavailable(m) => note = Some(Note::Problem(format!("{label} isn't available.\n{m}"))),
            }
        }
        if studio.generating && studio.preview.is_none() {
            note = Some(Note::Busy("Generating the design's Storybook".into()));
        }
        (targets, note)
    }
}
