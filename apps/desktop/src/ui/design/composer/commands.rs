//! The prompt box of a new design, for the command palette.

use super::super::commands::C;
use super::*;
use crate::ui::palette::Commands;

impl DesignComposer {
    pub fn commands(this: &Entity<Self>, out: &mut Commands, cx: &App) {
        let c = this.read(cx);
        let store = c.store.read(cx);
        if c.agent.is_some() {
            out.on(this, C, "Start the Design", |c, window, cx| c.start(window, cx)).keys("enter");
        }
        let (me, agents, now) = (this.clone(), store.available_agents(), c.agent);
        if !agents.is_empty() {
            let words = agents.iter().map(|a| a.display_name()).collect::<Vec<_>>().join(" ");
            out.pick(C, "Change Agent…", "Which agent makes the design", move |out, _, _| {
                for k in agents.iter().copied() {
                    out.item(&me, k.display_name(), move |c, _, cx| c.set_agent(k, cx)).on(now == Some(k));
                }
            })
            .detail(now.map(|a| a.display_name()).unwrap_or_default())
            .about(words);
        }
        if !c.locked {
            out.on(this, C, "Keep It in a Repo…", |_, _, cx| cx.emit(ComposerEvent::PickProject)).detail(c.project.as_ref().map(|p| p.name.clone()).unwrap_or_else(|| "A new folder now".into()));
            if c.project.is_some() {
                out.on(this, C, "Keep It in a New Folder", |c, _, cx| c.set_project(None, cx));
            }
        }
        if let Some(agent) = c.agent.filter(|a| a.supports_claude_design()) {
            let engine = store.hub.settings().design_engine(agent);
            if let Some(other) = DesignEngine::ALL.into_iter().find(|e| *e != engine) {
                out.on(this, C, format!("Design with {}", other.label()), move |c, _, cx| c.toggle_engine(agent, cx)).id("design.engine").detail(format!("Now {}", engine.label())).about(other.detail());
            }
        }
    }
}
