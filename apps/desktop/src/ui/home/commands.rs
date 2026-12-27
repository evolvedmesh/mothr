//! Everything the new-chat box offers, for the command palette.

use super::*;
use crate::ui::commands::options::{mode_command, setting_commands};
use crate::ui::palette::Commands;
use mothr_core::permission_modes;

impl Home {
    pub fn commands(this: &Entity<Self>, out: &mut Commands, window: &mut Window, cx: &mut App) {
        let _ = window;
        let h = this.read(cx);
        let store = h.store.clone();
        Self::branch_question(h, this, out);
        if let Some((editor, _)) = &h.editor {
            crate::ui::commands::prompt_editor::commands(editor, out, cx);
        }
        if h.gate.is_none() && h.agent.is_some() && h.has_draft(cx) && h.editor.is_none() {
            out.on(this, "Chat", "Start the Chat", |h, window, cx| h.start(window, cx)).keys("enter").alias("Send Message");
        }

        // Who runs it, and how.
        let agents = store.read(cx).agents.clone();
        if !agents.is_empty() {
            let (me, current) = (this.clone(), h.agent);
            out.pick("Chat", "Change Agent…", "Which agent to chat with", {
                let agents = agents.clone();
                move |out, _, _| {
                    for a in agents.iter().filter(|a| a.available()) {
                        let kind = a.kind;
                        out.item(&me, kind.display_name(), move |h, _, cx| h.select_agent(kind, cx)).detail(a.version.clone().unwrap_or_default()).on(current == Some(kind));
                    }
                }
            })
            .alias("Switch Agent")
            .detail(h.agent.map(|a| a.display_name()).unwrap_or_default())
            .about(agents.iter().map(|a| a.kind.display_name()).collect::<Vec<_>>().join(" "));
        }
        if let Some(agent) = h.agent {
            let models = h.known_models(agent, cx);
            let (efforts, contexts) = settings_for(&models, h.model.as_deref());
            let modes = permission_modes(agent, &models, h.model.as_deref());
            let run = RunSettings { agents: vec![], agent: h.agent, models, model: h.model.clone(), efforts, effort: h.effort.clone(), contexts, context: h.context.clone(), allow_default: true, compact: false };
            let me = this.downgrade();
            setting_commands(out, &run, move |pick, _, cx| {
                me.update(cx, |h, cx| match pick {
                    Pick::Agent(k) => h.select_agent(k, cx),
                    Pick::Model(m) => h.select_model(m, cx),
                    Pick::Effort(e) => h.select_effort(e, cx),
                    Pick::Context(c) => h.select_context(c, cx),
                })
                .ok();
            });
            let (me, mode) = (this.downgrade(), h.new_mode(agent, cx).closest_in(&modes));
            mode_command(out, agent, modes, mode, move |m, _, cx| {
                me.update(cx, |h, cx| {
                    h.mode = Some(m);
                    cx.notify();
                })
                .ok();
            });
            let s = store.read(cx);
            let choices: Vec<AgentAccount> = account_choices(&s.accounts, agent).into_iter().cloned().collect();
            if !choices.is_empty() {
                let me = this.downgrade();
                crate::ui::accounts::account_command(out, "Chat", "Change Account…", choices, s.account_for_new(agent, h.account.as_ref()), move |id, _, cx| {
                    me.update(cx, |h, cx| h.select_account(id, cx)).ok();
                });
            }
        }

        // Where it runs.
        out.on(this, "Chat", "Choose the Repo…", |_, _, cx| cx.emit(HomeEvent::PickProject)).action(crate::OpenProjectPalette).detail(h.project_name()).alias("Change Repo");
        if !h.general {
            if h.project.is_some() {
                out.on(this, "Chat", "Add Another Repo…", |_, _, cx| cx.emit(HomeEvent::AddProject)).alias("Work Across Repos");
            }
            for (i, p) in h.extra.iter().enumerate() {
                out.on(this, "Chat", format!("Make {} the Primary Repo", p.name), move |h, _, cx| h.make_primary(i, cx));
                out.on(this, "Chat", format!("Remove {} From This Chat", p.name), move |h, _, cx| h.remove_extra(i, cx));
            }
        }
        if h.can_worktree(cx) {
            let on = h.use_worktree(cx);
            out.on(this, "Chat", if on { "Run in the Repo's Own Checkout" } else { "Run in a New Worktree" }, move |h, _, cx| if on { h.set_worktree(false, cx) } else { h.set_worktree_base(None, cx) })
                .id("chat.worktree")
                .alias("Toggle Worktree")
                .detail(if on { "It runs in a worktree now" } else { "Its own branch and folder" });
            let (me, repo, base) = (this.clone(), h.project.as_ref().map(|p| p.path.clone()).unwrap_or_default(), h.worktree_base.clone());
            out.pick("Chat", "Start the Worktree From a Branch…", "Which branch the chat's worktree starts from", move |out, _, cx| {
                let git = crate::repo::Repo::new(me.read(cx).store.read(cx).hub.clone());
                out.item(&me, "What the repo has checked out", |h, _, cx| h.set_worktree_base(None, cx)).on(on && base.is_none());
                for b in git.local_branches(&repo) {
                    let pick = b.clone();
                    out.item(&me, b.clone(), move |h, _, cx| h.set_worktree_base(Some(pick.clone()), cx)).icon("git-branch").on(on && base.as_ref() == Some(&b));
                }
            });
        }

        // What goes with it.
        out.on(this, "Chat", "Attach Files…", |h, _, cx| h.attach(cx)).alias("Add Images");
        for (i, path) in h.attachments.iter().enumerate() {
            let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            out.on(this, "Chat", format!("Remove Attachment {name}"), move |h, _, cx| {
                if i < h.attachments.len() {
                    h.attachments.remove(i);
                    h.changed(cx);
                    cx.notify();
                }
            })
            .id("chat.unattach");
        }
        for (i, r) in h.commit_refs.iter().enumerate() {
            out.on(this, "Chat", format!("Remove Commit {}", r.short()), move |h, _, cx| {
                if i < h.commit_refs.len() {
                    h.commit_refs.remove(i);
                    h.changed(cx);
                    cx.notify();
                }
            })
            .id("chat.unref")
            .detail(r.subject.clone());
        }
        if h.editor.is_none() {
            out.on(this, "Chat", "Write in the Full-Screen Editor", |h, window, cx| h.open_editor(window, cx)).keys("secondary-shift-e").alias("Open Prompt Editor");
        }
        if let Some(agent) = h.agent {
            for c in store.read(cx).known_commands(agent) {
                let text = format!("/{} ", c.name);
                out.on(this, "Slash", format!("/{}", c.name), move |h, window, cx| {
                    h.prefill(&text, window, cx);
                    h.focus(window, cx);
                })
                .detail(c.description.clone().unwrap_or_default())
                .about(if c.skill { "skill slash command" } else { "slash command" });
            }
        }
        if let Some((t, _)) = h.terminal.as_ref().filter(|_| h.terminal_open) {
            TerminalView::commands(t, out);
        }
    }

    /// The question about the branch the repo is on, while it is asked.
    fn branch_question(h: &Self, this: &Entity<Self>, out: &mut Commands) {
        let Some(g) = h.gate.as_ref().filter(|g| !g.busy) else { return };
        if !g.target.is_empty() {
            out.on(this, "Needs You", format!("Switch to {} and Pull", g.target), |h, window, cx| h.switch_then_start(window, cx)).id("gate.switch");
        }
        out.on(this, "Needs You", format!("Start on {}", g.current), |h, window, cx| {
            h.gate = None;
            h.start_now(window, cx);
        })
        .id("gate.here");
        if g.options.len() > 1 {
            let (me, options, target) = (this.clone(), g.options.clone(), g.target.clone());
            out.pick("Needs You", "Switch to Another Branch…", "Which branch to switch to before starting", move |out, _, _| {
                for o in &options {
                    let name = o.clone();
                    out.item(&me, o.clone(), move |h, window, cx| {
                        if let Some(g) = h.gate.as_mut() {
                            g.target = name.clone();
                        }
                        h.switch_then_start(window, cx);
                    })
                    .icon("git-branch")
                    .on(*o == target);
                }
            });
        }
        out.on(this, "Needs You", "Don't Start Yet", |h, _, cx| {
            h.gate = None;
            cx.notify();
        })
        .alias("Cancel");
    }

    /// The agent asked for by name ("New Chat with …").
    pub fn use_agent(&mut self, agent: AgentKind, cx: &mut Context<Self>) {
        self.select_agent(agent, cx);
    }
}
