//! The Design page, for the command palette: the gallery with its prompt box, and an open design.

use super::composer::DesignComposer;
use super::gallery::DesignsPage;
use super::*;
use crate::ui::palette::Commands;
use std::path::PathBuf;

pub(super) const C: &str = "Design";

impl DesignsPage {
    pub fn commands(this: &Entity<Self>, out: &mut Commands, window: &mut Window, cx: &mut App) {
        let (open, composer, designs, store) = this.read(cx).parts();
        let named: Vec<(PathBuf, String)> = {
            let s = store.read(cx);
            designs.iter().map(|d| (d.project.clone(), design_name(&d.doc, &d.project, s))).collect()
        };
        if let Some(viewer) = open {
            viewer::DesignViewer::commands(&viewer, out, window, cx);
        } else {
            DesignComposer::commands(&composer, out, cx);
        }
        for (project, name) in named {
            let key = project.display().to_string();
            out.on(this, C, format!("Open {name}"), move |d, window, cx| d.open_project(project.clone(), None, window, cx)).id(format!("design.open.{key}")).detail(tildify(std::path::Path::new(&key)));
        }
        out.on(this, C, "Look for Designs Again", |d, _, cx| d.refresh(cx));
    }
}
