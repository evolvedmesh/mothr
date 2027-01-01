//! What can be done from anywhere in a computer's window, for the command palette: going places,
//! new chats and drafts, chats side by side, the sidebar and updates. What the page on screen
//! adds comes from the page.

use super::*;
use crate::ui::palette::{Commands, Search, not_empty};
use crate::ui::workspaces;
use std::rc::Rc;

/// The repo a chat or page is about, for the palette's lines.
fn repo_line(p: &ProjectRef) -> String {
    tildify(&p.path)
}

impl Workspace {
    pub fn commands(this: &Entity<Self>, out: &mut Commands, window: &mut Window, cx: &mut App) {
        let ws = this.read(cx);
        let store = ws.store.clone();
        let (route, home) = (ws.route, ws.home.clone());
        let chat_id = ws.focused_chat(window, cx);
        let chat = chat_id.and_then(|id| ws.chats.get(&id).cloned());
        let (designs, projects, skills, sidebar) = (ws.designs.clone(), ws.projects.clone(), ws.skills.clone(), ws.sidebar.clone());
        let lightbox = ws.lightbox.clone();
        let project = match route {
            Route::Session(_) => chat_id.and_then(|id| store.read(cx).session(id).map(|s| s.meta.project.clone())),
            Route::Projects => projects.read(cx).open_path(cx),
            _ => None,
        };

        // The picture over everything comes first, then the page.
        if let Some(lightbox) = lightbox {
            crate::ui::commands::lightbox::commands(&lightbox, out, cx);
        }
        match route {
            Route::Home => Home::commands(&home, out, window, cx),
            Route::Session(_) => {
                if let Some(chat) = chat {
                    ChatView::commands(&chat, out, window, cx);
                }
            }
            Route::Designs => DesignsPage::commands(&designs, out, window, cx),
            Route::Projects => ProjectsPage::commands(&projects, out, window, cx),
            _ => {}
        }
        Self::places(this, out, cx);
        Self::starting(this, out, cx);
        Self::panes(this, out, window, cx);
        Sidebar::commands(&sidebar, out, cx);
        WorkspacesPage::commands(this, out, cx);
        SkillsPage::commands(&skills, this, out, cx);
        crate::ui::commands::github::commands(&store, project.as_deref(), out, cx);
        let me = this.downgrade();
        crate::ui::commands::news::commands(&store, chat_id, move |id, window, cx| _ = me.update(cx, |w, cx| w.go_to_chat(id, false, window, cx)), out, cx);
        SettingsView::commands(this, out, window, cx);
        Self::updates(this, out, cx);
    }

    /// Where each page is, and back and forward.
    fn places(this: &Entity<Self>, out: &mut Commands, cx: &App) {
        let ws = this.read(cx);
        out.on(this, "View", "Show Workspaces", |w, window, cx| w.open_workspaces(window, cx)).action(OpenWorkspaces).alias("Go to Workspaces");
        out.on(this, "View", "Show Repos", |w, window, cx| w.open_projects(window, cx)).action(OpenProjects).alias("Go to Repos").alias("Show Projects");
        out.on(this, "View", "Show Design", |w, window, cx| w.open_designs(window, cx)).alias("Go to Designs");
        out.on(this, "View", "Show Skills", |w, window, cx| w.open_skills(window, cx)).alias("Go to Skills");
        out.on(this, "View", "Show Remote", |w, window, cx| w.open_remote(window, cx)).alias("Go to Remote").detail("Screens and computers nearby");
        out.on(this, "View", "Show New Chat", |w, window, cx| {
            w.navigate(Route::Home, window, cx);
            w.home.update(cx, |h, cx| h.focus(window, cx));
        })
        .alias("Go to Home")
        .detail("With what you typed there");
        out.on(this, "Settings", "Open Settings", |w, window, cx| w.navigate(Route::Settings, window, cx)).action(OpenSettings).alias("Preferences").alias("Go to Settings");
        if !ws.history.back.is_empty() {
            out.on(this, "", "Go Back", |w, window, cx| w.go_history(NavigationDirection::Back, window, cx)).action(GoBack);
        }
        if !ws.history.forward.is_empty() {
            out.on(this, "", "Go Forward", |w, window, cx| w.go_history(NavigationDirection::Forward, window, cx)).action(GoForward);
        }
        out.on(this, "View", if ws.sidebar_open { "Hide Sidebar" } else { "Show Sidebar" }, |w, _, cx| w.toggle_sidebar(cx)).id("view.sidebar").alias("Toggle Sidebar").action(ToggleSidebar);
        out.on(this, "View", "Focus the Message Box", |w, window, cx| w.focus_page(window, cx)).action(FocusComposer).alias("Focus Composer").alias("Focus Page");
        out.on(this, "View", if ws.usage_open { "Hide Account Limits" } else { "Show Account Limits" }, |w, _, cx| {
            w.usage_open = !w.usage_open;
            // The card hangs off the sidebar.
            cx.notify();
        })
        .id("view.usage")
        .alias("Show Usage")
        .alias("Toggle Account Limits");
        out.send(&ws.store, "Agents", "Refresh Account Limits", AppCommand::RefreshUsage).alias("Refresh Usage");
        let terminal = matches!(ws.route, Route::Home | Route::Session(_));
        if terminal {
            out.on(this, "View", "Toggle Terminal", |w, window, cx| w.toggle_terminal(window, cx)).action(crate::ToggleTerminal).alias("Show Terminal").alias("Hide Terminal").alias("Open Terminal");
        }
    }

    /// New chats, drafts, and chats waiting.
    fn starting(this: &Entity<Self>, out: &mut Commands, cx: &App) {
        let ws = this.read(cx);
        let store = ws.store.read(cx);
        out.on(this, "Chat", "New Chat", |w, window, cx| w.new_chat(None, window, cx)).action(NewChat).alias("Start Chat");
        out.on(this, "Chat", "New Chat in a Repo…", |w, window, cx| {
            w.new_chat(None, window, cx);
            w.open_picker(PickerFor::Chat, window, cx);
        })
        .action(OpenProjectPalette)
        .alias("Choose Repo");
        out.on(this, "Chat", "New General Chat", |w, window, cx| w.new_general_chat(window, cx)).action(crate::NewGeneralChat).detail("No repo");
        for agent in store.available_agents() {
            out.on(this, "Chat", format!("New Chat with {}", agent.display_name()), move |w, window, cx| {
                w.new_chat(None, window, cx);
                w.home.update(cx, |h, cx| h.use_agent(agent, cx));
            });
        }
        for p in store.pinned.iter().chain(store.recent.iter().filter(|r| !store.pinned.iter().any(|p| p.path == r.path)).take(8)) {
            let project = p.clone();
            out.on(this, "Chat", format!("New Chat in {}", p.name), move |w, window, cx| w.new_chat(Some(project.clone()), window, cx)).id(format!("chat.new-in.{}", p.path.display())).detail(repo_line(p));
            let project = p.clone();
            out.on(this, "Repos", format!("Open {}", p.name), move |w, window, cx| w.open_project(project.clone(), window, cx)).id(format!("repos.open.{}", p.path.display())).detail(repo_line(p));
        }
        let me = this.clone();
        out.pick("Repos", "Show a Repo's Git Graph…", "Which repo", move |out, _, cx| {
            for hit in me.read(cx).store.read(cx).hub.search_projects("", 200) {
                let project = hit.project.clone();
                out.item(&me, hit.project.name.clone(), move |w, window, cx| {
                    w.open_project(project.clone(), window, cx);
                    w.projects.update(cx, |p, cx| p.show_graph(window, cx));
                })
                .icon("git-graph")
                .detail(repo_line(&hit.project));
            }
        })
        .alias("Toggle Git Graph")
        .alias("Open Git Graph")
        .about("commits history log");
        out.on(this, "Chat", "Resume a Chat…", |w, window, cx| w.open_resume(window, cx)).action(crate::ResumeChat).detail("Conversations your agents keep on their own").alias("Import Chat").alias("Past Chats");
        out.on(this, "Design", "New Design", |w, window, cx| w.new_design(None, window, cx)).action(NewDesign);
        out.on(this, "Design", "New Design in a Repo…", |w, window, cx| w.open_picker(PickerFor::Design, window, cx));

        // Drafts.
        for h in &ws.drafts {
            let h = h.read(cx);
            let (id, text) = (h.id, h.preview(cx));
            out.on(this, "Draft", format!("Open “{text}”"), move |w, window, cx| w.open_draft(id, window, cx)).id(format!("draft.open.{id}"));
            out.on(this, "Draft", "Delete Draft", move |w, window, cx| w.discard_draft(id, window, cx)).id(format!("draft.delete.{id}")).alias("Discard Draft").detail(text.clone());
        }
        if ws.home.read(cx).has_draft(cx) {
            let id = ws.home.read(cx).id;
            out.on(this, "Draft", "Delete This Draft", move |w, window, cx| w.discard_draft(id, window, cx)).alias("Discard Draft").alias("Clear Message Box");
        }
        if let Some(h) = ws.discarded.last() {
            let id = h.read(cx).id;
            out.on(this, "Draft", "Bring Back the Deleted Draft", move |w, window, cx| w.undo_discard(id, window, cx)).alias("Undo Delete Draft");
        }

        // Chats that want something.
        let busy = ws.activity(cx);
        for (needs, id, title) in busy.waiting() {
            let id = *id;
            out.on(this, "", format!("Go to “{title}”"), move |w, window, cx| w.open_session(id, window, cx)).id(format!("chat.go.{id}")).detail(if needs { "Needs you" } else { "Working" });
        }
        if busy.first().is_some() {
            out.on(this, "", "Go to the Next Chat That Needs You", |w, window, cx| {
                if let Some(id) = w.activity(cx).first() {
                    w.open_session(id, window, cx);
                }
            })
            .detail("Or one that is working");
        }
        // The chat above and below the one on screen, as the sidebar lists them.
        for (title, step) in [("Go to the Next Chat", 1isize), ("Go to the Previous Chat", -1)] {
            out.on(this, "", title, move |w, window, cx| {
                let order = w.sidebar.read(cx).order(cx);
                if order.is_empty() {
                    return;
                }
                let here = match w.route {
                    Route::Session(id) => order.iter().position(|o| *o == id),
                    _ => None,
                };
                let to = match here {
                    Some(i) => (i as isize + step).rem_euclid(order.len() as isize) as usize,
                    None => 0,
                };
                w.open_session(order[to], window, cx);
            })
            .detail("In the sidebar's order");
        }
    }

    /// Chats side by side, and in windows of their own.
    fn panes(this: &Entity<Self>, out: &mut Commands, window: &Window, cx: &App) {
        let ws = this.read(cx);
        let Some(chat) = ws.focused_chat(window, cx) else { return };
        out.on(this, "View", "Open a Chat Beside…", |w, window, cx| w.open_switcher(window, cx)).action(SplitChat).alias("Split Chat").alias("Split Right");
        out.on(this, "View", "Move Chat to a New Window", move |w, window, cx| w.detach(chat, window, cx)).action(DetachChat).alias("Detach Chat").alias("Open in New Window");
        let panes = ws.visible_chats();
        if panes.len() > 1 {
            out.on(this, "View", "Close This Pane", move |w, window, cx| w.close_pane(chat, window, cx)).action(ClosePane).alias("Close Split");
            out.on(this, "View", "Close the Other Panes", move |w, window, cx| {
                for id in w.visible_chats().into_iter().filter(|id| *id != chat) {
                    w.close_pane(id, window, cx);
                }
            });
            out.on(this, "View", "Make This Pane Wider", move |w, _, cx| w.scale_pane(chat, 1.25, cx)).alias("Resize Split");
            out.on(this, "View", "Make This Pane Narrower", move |w, _, cx| w.scale_pane(chat, 0.8, cx)).alias("Resize Split");
            if !ws.pane_shares.is_empty() {
                out.on(this, "View", "Make All Panes the Same Width", |w, _, cx| {
                    w.pane_shares.clear();
                    cx.notify();
                })
                .alias("Reset Split")
                .alias("Even Out Panes");
            }
            out.on(this, "View", "Focus the Next Pane", |w, window, cx| w.step_pane(1, window, cx)).action(NextPane);
            out.on(this, "View", "Focus the Previous Pane", |w, window, cx| w.step_pane(-1, window, cx)).action(PrevPane);
        }
    }

    fn updates(this: &Entity<Self>, out: &mut Commands, cx: &App) {
        let ws = this.read(cx);
        let updater = ws.updater.clone();
        let u = updater.read(cx);
        if let Some(offer) = ws.update_offer(cx).filter(|o| !o.busy) {
            let can = offer.can_update;
            out.on(this, "Mothr", offer.label, move |w, window, cx| w.click_update(can, window, cx)).id("mothr.update").alias("Install Update").alias("Restart to Update").alias("Update Mothr");
        }
        if !matches!(u.state(), UpdateState::Checking | UpdateState::Installing { .. }) {
            out.on(&updater, "Mothr", "Check for Updates", |u, _, cx| u.check(true, cx)).detail(format!("This is Mothr {}", crate::update::VERSION));
        }
        if let Some(url) = u.release_url() {
            out.link("Mothr", "Show Release Notes", url).alias("What's New");
        }
        if let Some(url) = u.download_url() {
            out.link("Mothr", "Download the New Version", url);
        }
        out.copy("Mothr", "Copy Version", format!("Mothr {}", crate::update::VERSION)).alias("About Mothr");
    }

    /// The Settings page, once it was opened.
    pub fn settings_view(&self) -> Option<&Entity<SettingsView>> {
        self.settings_view.as_ref()
    }

    pub fn remote(&self) -> &RemoteController {
        &self.remote
    }

    pub fn updater(&self) -> &Entity<Updater> {
        &self.updater
    }

    /// The chat that has the page, if one does.
    pub fn shown_chat(&self) -> Option<SessionId> {
        match self.route {
            Route::Session(id) => Some(id),
            _ => None,
        }
    }

    /// Open a chat chosen in the palette, in this window or in a pane beside the one here.
    pub fn go_to_chat(&mut self, id: SessionId, beside: bool, window: &mut Window, cx: &mut Context<Self>) {
        if beside && matches!(self.route, Route::Session(_)) { self.add_pane(id, window, cx) } else { self.open_session(id, window, cx) }
    }

    /// The repos of this computer, for `#` in the palette.
    pub fn repo_search(this: &Entity<Self>) -> Search {
        let this = this.clone();
        Rc::new(move |query, cx| {
            let mut out = Commands::default();
            let hits = this.read(cx).store.read(cx).hub.search_projects(query, 60);
            for hit in hits {
                let (open, chat) = (hit.project.clone(), hit.project.clone());
                let ws = this.downgrade();
                out.on(&this, "", hit.project.name.clone(), move |w, window, cx| w.open_project(open.clone(), window, cx))
                    .icon("folder-git-2")
                    .detail(repo_line(&hit.project))
                    .beside(move |window, cx| {
                        ws.update(cx, |w, cx| w.new_chat(Some(chat.clone()), window, cx)).ok();
                    });
            }
            out
        })
    }
}

/// Mothr's workspaces, whichever page is open.
impl WorkspacesPage {
    fn commands(ws: &Entity<Workspace>, out: &mut Commands, cx: &App) {
        let store = ws.read(cx).store.clone();
        let s = store.read(cx);
        let active = s.active_workspace_id();
        let all = s.workspaces.clone();
        for (i, w) in all.iter().enumerate() {
            if Some(w.id) == active {
                continue;
            }
            let id = w.id;
            let c = out.on(ws, "Workspace", format!("Switch to {}", w.name), move |ws, window, cx| ws.switch_workspace(id, window, cx)).id(format!("workspace.switch.{id}"));
            if i < MAX_WORKSPACES {
                c.action(SwitchWorkspace(i));
            }
        }
        if all.len() > 1 {
            out.on(ws, "Workspace", "Switch to the Next Workspace", |ws, window, cx| ws.cycle_workspace(1, window, cx)).action(NextWorkspace);
            out.on(ws, "Workspace", "Switch to the Previous Workspace", |ws, window, cx| ws.cycle_workspace(-1, window, cx)).action(PrevWorkspace);
        }
        if all.len() < MAX_WORKSPACES {
            let view = ws.downgrade();
            out.ask("Workspace", "New Workspace…", "Name of the new workspace", next_workspace_name(&all), not_empty, move |name, window, cx| {
                let Some(name) = clean_workspace_name(&name) else { return };
                let workspace = mothr_core::Workspace::new(name);
                let id = workspace.id;
                view.update(cx, |ws, cx| {
                    ws.store.update(cx, |s, cx| s.dispatch(AppCommand::CreateWorkspace { workspace: workspace.clone() }, window, cx));
                    // The hub's word for it may still be on its way.
                    if ws.store.read(cx).workspace(id).is_none() {
                        ws.store.update(cx, |s, _| s.workspaces.push(workspace));
                    }
                    ws.switch_workspace(id, window, cx);
                })
                .ok();
            })
            .alias("Create Workspace")
            .alias("Add Workspace");
        }
        let Some((i, w)) = active.and_then(|id| all.iter().cloned().enumerate().find(|(_, w)| w.id == id)) else { return };
        let id = w.id;
        out.ask("Workspace", "Rename This Workspace…", "Name of the workspace", w.name.clone(), not_empty, {
            let (store, w) = (store.downgrade(), w.clone());
            move |name, window, cx| {
                let Some(name) = clean_workspace_name(&name) else { return };
                let workspace = mothr_core::Workspace { name, ..w.clone() };
                store.update(cx, |s, cx| s.dispatch(AppCommand::UpdateWorkspace { workspace }, window, cx)).ok();
            }
        })
        .detail(w.name.clone());
        out.pick("Workspace", "Change This Workspace's Icon…", "Icon of the workspace", {
            let (store, w) = (store.clone(), w.clone());
            move |out, _, _| {
                for name in std::iter::once(None).chain(WORKSPACE_ICONS.iter().map(|n| Some(*n))) {
                    let workspace = mothr_core::Workspace { icon: name.map(str::to_string), ..w.clone() };
                    let title = name.map(workspaces::icon_label).unwrap_or_else(|| "Plain dot".into());
                    out.send(&store, "", title, AppCommand::UpdateWorkspace { workspace }).icon(name.unwrap_or("layers")).on(w.icon_name() == name);
                }
            }
        });
        if i > 0 {
            out.send(&store, "Workspace", "Move This Workspace Left", AppCommand::MoveWorkspace { id, index: i - 1 });
        }
        if i + 1 < all.len() {
            out.send(&store, "Workspace", "Move This Workspace Right", AppCommand::MoveWorkspace { id, index: i + 1 });
        }
        if all.len() > 1 {
            let to = all.iter().find(|o| o.id != id).map(|o| o.name.clone()).unwrap_or_default();
            out.send(&store, "Workspace", "Delete This Workspace", AppCommand::DeleteWorkspace { id }).id("workspace.delete").detail(format!("{}. Its chats move to {to}", w.name));
        }
        for agent in AgentKind::ALL.iter().copied().filter(|a| a.supports_accounts()) {
            let choices: Vec<AgentAccount> = account_choices(&s.accounts, agent).into_iter().cloned().collect();
            if choices.is_empty() {
                continue;
            }
            let current = s.account_for_new(agent, None);
            let store = store.clone();
            out.pick("Workspace", format!("{} Account for New Chats…", agent.display_name()), "New chats in this workspace run on", move |out, _, _| {
                for a in choices.iter().filter(|a| a.signed_in != Some(false)) {
                    out.send(&store, "", a.label(), AppCommand::SetWorkspaceAccount { id, account: Some(a.id.clone()) }).detail(a.detail()).on(a.key() == current);
                }
            });
        }
    }
}
