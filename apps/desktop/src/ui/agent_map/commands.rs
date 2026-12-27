//! What the agent map does, for the command palette. Opening and stopping agents is the chat's.

use super::*;
use crate::ui::palette::Commands;

impl AgentMap {
    pub fn commands(this: &Entity<Self>, out: &mut Commands, cx: &App) {
        out.on(this, "Agents Map", "Zoom In", |m, _, cx| m.zoom_centered(ZOOM_STEP, cx)).keys("+");
        out.on(this, "Agents Map", "Zoom Out", |m, _, cx| m.zoom_centered(1. / ZOOM_STEP, cx)).keys("-");
        out.on(this, "Agents Map", "Actual Size", |m, _, cx| m.zoom_to(1., cx));
        out.on(this, "Agents Map", "Fit to View", |m, _, cx| m.fit(cx)).keys("0");
        let done: Vec<SessionId> = this.read(cx).agents(cx).iter().filter(|k| rank(&k.meta.status) == 2).map(|k| k.meta.id).collect();
        if !done.is_empty() {
            let folded = done.iter().any(|id| !this.read(cx).unfolded.contains(id));
            out.on(this, "Agents Map", if folded { "Show Details of Finished Agents" } else { "Fold Finished Agents" }, move |m, _, cx| {
                for id in &done {
                    if folded {
                        m.unfolded.insert(*id);
                    } else {
                        m.unfolded.remove(id);
                    }
                }
                cx.notify();
            })
            .id("map.fold");
        }
    }
}
