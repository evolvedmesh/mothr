//! What an open design can do, for the command palette.

use super::super::commands::C;
use super::super::pages::{MAX_ZOOM, MIN_ZOOM};
use super::*;
use crate::ui::menus::copy_text;
use crate::ui::palette::Commands;

impl DesignViewer {
    pub fn commands(this: &Entity<Self>, out: &mut Commands, window: &mut Window, cx: &mut App) {
        let (chat, composer, pane) = {
            let v = this.read(cx);
            let open = v.chat_open;
            (v.chat.as_ref().filter(|_| open).map(|c| c.1.clone()), v.composer.clone().filter(|_| open && v.chat.is_none()), v.pane.clone().filter(|_| v.live || v.is_claude(cx)))
        };
        if let Some(chat) = chat {
            ChatView::commands(&chat, out, window, cx);
        }
        if let Some(composer) = composer {
            DesignComposer::commands(&composer, out, cx);
        }
        if let Some(pane) = pane {
            WebPane::commands(&pane, out, cx);
        }
        let v = this.read(cx);
        let claude = v.is_claude(cx);
        let local = v.store.read(cx).hub.is_local();
        out.on(this, C, "All Designs", |v, _, cx| {
            v.leave(cx);
            cx.emit(ViewerEvent::Back);
        })
        .alias("Back to the Gallery");
        out.on(this, C, if v.chat_open { "Hide the Design's Chat" } else { "Show the Design's Chat" }, |v, window, cx| v.toggle_chat(window, cx)).id("design.chat").alias("Toggle Chat");

        // Pages.
        let pages = v.pages();
        if !pages.is_empty() {
            let (me, now) = (this.clone(), v.page);
            out.pick(C, "Go to Page…", "Which page of the design", move |out, _, _| {
                for (page, name, kind) in &pages {
                    let page = *page;
                    out.item(&me, name.clone(), move |v, _, cx| v.go(page, cx)).detail(*kind).on(page == now);
                }
            })
            .alias("Go to Component")
            .alias("Go to Screen");
        }
        if let Page::Component(i) = v.page {
            const STAGES: [(Stage, &str); 3] = [(Stage::Design, "Design"), (Stage::Light, "Light"), (Stage::Dark, "Dark")];
            let (me, now) = (this.clone(), v.stage);
            out.pick(C, "Preview On…", "What to show the component on", move |out, _, _| {
                for (stage, name) in STAGES {
                    out.item(&me, name, move |v, _, cx| {
                        v.stage = stage;
                        cx.notify();
                    })
                    .on(stage == now);
                }
            })
            .alias("Component Background");
            let variants = v.doc.system.as_ref().and_then(|s| s.components.get(i)).map_or(0, |c| c.variants().len());
            let shown = (0..variants).any(|n| v.sources.contains(&(i, n)));
            out.on(this, C, if shown { "Hide the Variants' Source" } else { "Show the Variants' Source" }, move |v, _, cx| {
                v.sources.retain(|(c, _)| *c != i);
                if !shown {
                    v.sources.extend((0..variants).map(|n| (i, n)));
                }
                cx.notify();
            })
            .id("design.source");
        }
        if let Page::Screen(i) = v.page {
            let total = v.doc.screens.len();
            if i + 1 < total {
                out.on(this, C, "Next Screen", move |v, _, cx| v.go(Page::Screen(i + 1), cx));
            }
            if i > 0 {
                out.on(this, C, "Previous Screen", move |v, _, cx| v.go(Page::Screen(i - 1), cx));
            }
            for (title, by) in [("Zoom the Screen In", 0.1f32), ("Zoom the Screen Out", -0.1)] {
                out.on(this, C, title, move |v, _, cx| {
                    v.zoom = Some((v.zoom.unwrap_or_else(|| v.fitted(i)) + by).clamp(MIN_ZOOM, MAX_ZOOM));
                    cx.notify();
                });
            }
            out.on(this, C, "Fit the Screen", |v, _, cx| {
                v.zoom = None;
                cx.notify();
            });
        }
        let colors: Vec<(String, u32)> = v.doc.tokens().colors.iter().filter_map(|(name, value)| Some((name.clone(), v.doc.color(value)?))).collect();
        if !colors.is_empty() {
            out.pick(C, "Copy a Color…", "Which color", move |out, _, _| {
                for (name, color) in &colors {
                    let hex = hex_label(*color);
                    out.add("", name.clone(), {
                        let hex = hex.clone();
                        move |window, cx| copy_text(hex.clone(), window, cx)
                    })
                    .detail(hex);
                }
            });
        }

        // The live view, and exporting.
        if !claude && v.doc.has_content() {
            let live = v.live;
            out.on(this, C, if live { "Show the Canvas" } else { "Show It Live" }, move |v, _, cx| {
                if live { v.stop_live(cx) } else { v.start_live(cx) }
                cx.notify();
            })
            .id("design.live")
            .alias("Toggle Live View")
            .detail(if live { "" } else { "In a Storybook of its own" });
            if live && v.has_repo_storybook() && !v.repo_storybook_started() {
                out.on(this, C, "Run the Repo's Own Storybook", |v, _, cx| v.start_repo_storybook(cx)).alias("Project Storybook");
            }
        }
        if !claude && !v.doc.is_empty() && v.exporting.is_none() {
            out.on(this, C, "Export as HTML…", |v, window, cx| v.export_html(window, cx)).detail("One file with every screen and the system");
            out.on(this, C, "Export as Storybook…", |v, window, cx| v.export_storybook(window, cx)).detail("A story per variant, built to a static site");
        }
        if !claude && local {
            let root = design_root(&v.project);
            out.add(C, "Show the Design's Files", move |_, cx| cx.reveal_path(&root));
        }
    }

    /// The pages the list on the left has, whatever is typed in its filter.
    fn pages(&self) -> Vec<(Page, String, &'static str)> {
        if !self.doc.has_content() {
            return vec![];
        }
        let t = self.doc.tokens();
        let mut all = vec![(Page::Overview, "Overview".to_string(), "")];
        let foundations =
            [(Page::Color, "Color", t.colors.len()), (Page::Type, "Typography", t.typography.len()), (Page::Space, "Space & radius", t.spacing.len() + t.radii.len()), (Page::Elevation, "Elevation", t.shadows.len())];
        all.extend(foundations.into_iter().filter(|f| f.2 > 0).map(|(page, name, _)| (page, name.to_string(), "Foundations")));
        all.extend(self.doc.system.iter().flat_map(|s| s.components.iter().enumerate()).map(|(i, c)| (Page::Component(i), c.name.clone(), "Component")));
        all.extend(self.doc.screens.iter().enumerate().map(|(i, s)| (Page::Screen(i), s.name.clone(), "Screen")));
        all
    }
}
