//! The run settings of a new or a running chat, for the command palette.

use crate::ui::palette::Commands;
use gpui_kit::*;
use mothr_core::*;
use mothr_ui::options::{OnPick, Pick, RunSettings, mode_icon};
use std::rc::Rc;

/// Model, reasoning and context, each asking which one. The agent isn't one of them.
pub fn setting_commands(out: &mut Commands, s: &RunSettings, apply: impl Fn(Pick, &mut Window, &mut App) + 'static) {
    let apply: OnPick = Rc::new(apply);
    let allow_default = s.allow_default;
    let mut choice = |title: &str, alias: &str, prompt: &'static str, current: Option<String>, list: Vec<(String, String, String)>, wrap: fn(Option<String>) -> Pick| {
        if list.is_empty() {
            return;
        }
        let now = current.as_ref().and_then(|c| list.iter().find(|(id, ..)| id == c).map(|(_, name, _)| name.clone()));
        let words = list.iter().map(|(_, name, _)| name.as_str()).collect::<Vec<_>>().join(" ");
        let apply = apply.clone();
        out.pick("Chat", format!("{title}…"), prompt, move |out, _, _| {
            let mut add = |value: Option<String>, name: String, detail: String| {
                let (apply, on) = (apply.clone(), value == current);
                out.add("", name, move |window, cx| apply(wrap(value.clone()), window, cx)).detail(detail).on(on);
            };
            if allow_default {
                add(None, "Default".into(), "What the agent uses by itself".into());
            }
            for (id, name, detail) in &list {
                add(Some(id.clone()), name.clone(), detail.clone());
            }
        })
        .detail(now.unwrap_or_else(|| "Default".into()))
        .alias(alias)
        .about(words);
    };
    let models = s.models.iter().map(|m| (m.id.clone(), m.name.clone(), m.description.clone().unwrap_or_default())).collect();
    choice("Change Model", "Switch Model", "Which model to run", s.model.clone(), models, Pick::Model);
    let efforts = s.efforts.iter().map(|e| (e.clone(), effort_label(e), String::new())).collect();
    choice("Change Reasoning Effort", "Thinking Effort", "How hard to think", s.effort.clone(), efforts, Pick::Effort);
    let contexts = s.contexts.iter().map(|c| (c.id.clone(), c.label.clone(), String::new())).collect();
    choice("Change Context Window", "Context Size", "How large a context to use", s.context.clone(), contexts, Pick::Context);
}

/// The agent's own permission modes.
pub fn mode_command(out: &mut Commands, agent: AgentKind, modes: Vec<PermissionMode>, current: PermissionMode, set: impl Fn(PermissionMode, &mut Window, &mut App) + 'static) {
    let set = Rc::new(set);
    let words = modes.iter().map(|m| agent.mode_label(*m)).collect::<Vec<_>>().join(" ");
    out.pick("Chat", "Change Permission Mode…", "What the agent may do without asking", move |out, _, _| {
        for m in &modes {
            let (m, set, spec) = (*m, set.clone(), agent.mode_spec(*m));
            out.add("", spec.label, move |window, cx| set(m, window, cx)).detail(spec.description).icon(mode_icon(m)).on(m == current);
        }
    })
    .alias("Switch Permission Mode")
    .detail(agent.mode_label(current))
    .about(words);
}
