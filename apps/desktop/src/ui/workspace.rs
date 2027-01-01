//! The root view: the sidebar (which is also the window's frame), the routed main area and
//! overlays.

use super::chat::{ChatEvent, ChatView};
use super::design::{DesignPage, DesignsEvent, DesignsPage};
use super::detached;
use super::home::{Home, HomeEvent};
use super::kit::*;
use super::lightbox::{Lightbox, LightboxEvent, ViewImage};
use super::panes::Panes;
use super::picker::{PickerEvent, ProjectPicker};
use super::resume::{ResumeEvent, ResumePicker};
use super::projects::{Location, ProjectsEvent, ProjectsPage};
use super::settings::{Section, SectionChanged, SettingsView};
use super::sidebar::{DraftRow, Sidebar, SidebarEvent};
use super::skills::SkillsPage;
use super::split::{ChatSwitcher, DraggedChat, SwitcherEvent};
use super::usage;
use super::workspaces::{WorkspacesEvent, WorkspacesPage};
use super::{theme, tokens};
use crate::alerts::Alerts;
use crate::computers::{ComputerId, Computers};
use crate::hub_link::Linked;
use crate::remote::RemoteController;
use crate::update::{UpdateEvent, UpdateState, Updater};
use crate::store::{Store, StoreEvent};
use crate::{
    ClosePane, DetachChat, FocusComposer, GoBack, GoForward, NewChat, NewDesign, NextPane, NextWorkspace, OpenProjectPalette, OpenProjects, OpenSettings, OpenWorkspaces, PrevPane, PrevWorkspace, SplitChat, SwitchWorkspace,
    ToggleSidebar,
};
use gpui_kit::component::{
    ActiveTheme as _, TitleBar, WindowExt as _,
    button::{Button, ButtonVariants as _},
    h_flex,
    notification::Notification,
    v_flex,
};
use gpui_kit::*;
use super::tokens::sz;
use gpui_kit::prelude::FluentBuilder as _;
use mothr_core::*;
use mothr_client::local::HubClient;
use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

mod commands;
mod frame;

/// Tags the undo toast of a deleted draft.
struct UndoDraft;

/// How long a deleted draft can be brought back.
const UNDO_FOR: Duration = Duration::from_secs(5);

#[derive(Clone, Copy, PartialEq)]
pub enum Route {
    Home,
    Session(SessionId),
    Designs,
    Projects,
    Workspaces,
    Skills,
    Remote,
    Settings,
}

/// A place in the app, as the back/forward history remembers it.
#[derive(Clone, PartialEq, Debug)]
enum Place {
    Home,
    Session(SessionId),
    /// One section of it.
    Settings(Option<Section>),
    /// The gallery, or one page of a design.
    Designs(Option<(PathBuf, DesignPage)>),
    /// The list, or a folder or file of one project.
    Projects(Option<(PathBuf, Location)>),
    Workspaces,
    Skills,
    Remote,
}

/// Back/forward through the places visited, like a browser.
#[derive(Default)]
struct History {
    back: Vec<Place>,
    forward: Vec<Place>,
    /// Where we are, as last recorded.
    here: Option<Place>,
    /// A sync is queued for the end of the current update.
    sync_queued: bool,
}

/// Who asked for the project picker.
#[derive(Clone, Copy, PartialEq)]
enum PickerFor {
    Chat,
    Design,
    /// Another project for the new-chat box on screen.
    AddToDraft,
    /// Another project for a running chat.
    AddToChat(SessionId),
}

/// Where a workspace sits among the computers.
pub struct Seat {
    /// This computer's hub, which keeps the desktop's own settings.
    pub desktop: Arc<HubClient>,
    pub computers: Entity<Computers>,
    pub alerts: Entity<Alerts>,
    pub me: ComputerId,
}

pub struct Workspace {
    store: Entity<Store>,
    /// Every computer this desktop works with, and this one's place among them.
    computers: Entity<Computers>,
    alerts: Entity<Alerts>,
    me: ComputerId,
    remote: RemoteController,
    updater: Entity<Updater>,
    sidebar: Entity<Sidebar>,
    sidebar_open: bool,
    /// The new-chat box on screen.
    home: Entity<Home>,
    /// Drafts set aside while another new chat is started (shown in the sidebar).
    drafts: Vec<Entity<Home>>,
    /// Drafts just deleted, kept while their undo toast is up.
    discarded: Vec<Entity<Home>>,
    designs: Entity<DesignsPage>,
    projects: Entity<ProjectsPage>,
    workspaces: Entity<WorkspacesPage>,
    skills: Entity<SkillsPage>,
    remote_page: Entity<super::remote::RemotePage>,
    /// The chat each workspace had open, to come back to it when you switch back.
    workspace_chats: HashMap<WorkspaceId, SessionId>,
    chats: HashMap<SessionId, Entity<ChatView>>,
    /// Chats shown in side panes beside the main one, left to right.
    split: Vec<SessionId>,
    /// How wide the chats on screen are against each other, the main one first; empty is evenly.
    pane_shares: Vec<f32>,
    /// The chat switcher (Ctrl+\), for opening a chat beside the one on screen.
    switcher: Option<Entity<ChatSwitcher>>,
    settings_view: Option<Entity<SettingsView>>,
    picker: Option<Entity<ProjectPicker>>,
    picker_for: PickerFor,
    /// The past-chats picker (Ctrl+Shift+R).
    resume: Option<Entity<ResumePicker>>,
    usage_open: bool,
    /// The computer switcher's list is open.
    computers_open: bool,
    /// The image viewer, over the main area.
    lightbox: Option<Entity<Lightbox>>,
    /// Where focus was before the viewer opened, to put it back.
    lightbox_return: Option<FocusHandle>,
    route: Route,
    history: History,
    focus: FocusHandle,
    _subs: Vec<Subscription>,
    _ticker: Task<()>,
    _pr_watch: Task<()>,
}

impl Workspace {
    /// The window's content for one computer, connected as `linked`.
    pub fn new(linked: Linked, seat: Seat, remote: RemoteController, updater: Entity<Updater>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let Seat { desktop, computers, alerts, me } = seat;
        let Linked { hub, snapshot, on_demand, feed } = linked;
        let name = computers.read(cx).get(&me).map(|c| c.name.clone()).unwrap_or_default();
        let store = cx.new(|cx| Store::new(hub, desktop, name, snapshot, on_demand, feed, cx));
        let sidebar = cx.new(|cx| Sidebar::new(store.clone(), window, cx));
        sidebar.update(cx, |s, cx| s.set_computers(computers.clone(), cx));
        // Drafts kept from before: the newest is the box on screen, the others wait in the sidebar.
        let mut saved = store.read(cx).drafts.clone().into_iter();
        let home = match saved.next() {
            Some(d) => cx.new(|cx| Home::restore(d, store.clone(), window, cx)),
            None => cx.new(|cx| Home::new(DraftId::new_v4(), store.clone(), window, cx)),
        };
        let aside: Vec<Entity<Home>> = saved.map(|d| cx.new(|cx| Home::restore(d, store.clone(), window, cx))).collect();
        let designs = cx.new(|cx| DesignsPage::new(store.clone(), window, cx));
        let projects = cx.new(|cx| ProjectsPage::new(store.clone(), window, cx));
        let workspaces = cx.new(|cx| WorkspacesPage::new(store.clone(), window, cx));
        let skills = cx.new(|cx| SkillsPage::new(store.clone(), window, cx));
        let remote_page = cx.new(|cx| super::remote::RemotePage::new(computers.clone(), cx));
        let mut subs = vec![];
        subs.push(cx.subscribe_in(&sidebar, window, |this, _, ev: &SidebarEvent, window, cx| match ev {
            SidebarEvent::Open(id) => this.open_session(*id, window, cx),
            SidebarEvent::OpenBeside(id) => this.add_pane(*id, window, cx),
            SidebarEvent::NewChat => this.new_chat(None, window, cx),
            SidebarEvent::OpenDesigns => this.open_designs(window, cx),
            SidebarEvent::OpenProjects => this.open_projects(window, cx),
            SidebarEvent::OpenProject(p) => this.open_project(p.clone(), window, cx),
            SidebarEvent::NewGeneral => this.new_general_chat(window, cx),
            SidebarEvent::NewChatIn(p) => this.new_chat(Some(p.clone()), window, cx),
            SidebarEvent::OpenDraft(id) => this.open_draft(*id, window, cx),
            SidebarEvent::DiscardDraft(id) => this.discard_draft(*id, window, cx),
            SidebarEvent::OpenWorkspaces => this.open_workspaces(window, cx),
            SidebarEvent::OpenSkills => this.open_skills(window, cx),
            SidebarEvent::OpenRemote => this.open_remote(window, cx),
            SidebarEvent::NotificationSettings => this.open_settings(Some(Section::Notifications), window, cx),
        }));
        subs.push(cx.subscribe_in(&workspaces, window, |this, _, ev: &WorkspacesEvent, window, cx| match ev {
            WorkspacesEvent::OpenChat(id) => this.open_session(*id, window, cx),
            WorkspacesEvent::Switch(id) => {
                this.switch_workspace(*id, window, cx);
                this.show_workspace(*id, window, cx);
            }
            WorkspacesEvent::NewChatIn(id) => {
                this.switch_workspace(*id, window, cx);
                this.new_chat(None, window, cx);
            }
        }));
        subs.push(cx.subscribe_in(&designs, window, |this, _, ev: &DesignsEvent, window, cx| match ev {
            DesignsEvent::OpenChat(id) => this.open_session(*id, window, cx),
            DesignsEvent::PickProject => this.open_picker(PickerFor::Design, window, cx),
        }));
        subs.push(cx.subscribe_in(&projects, window, |this, _, ev: &ProjectsEvent, window, cx| match ev {
            ProjectsEvent::NewChatIn(p) => this.new_chat(Some(p.clone()), window, cx),
        }));
        // Full screen in a project hides the sidebar; moving around in it is history.
        subs.push(cx.observe(&projects, |this, _, cx| {
            this.queue_history_sync(cx);
            cx.notify();
        }));
        subs.push(cx.observe(&designs, |this, _, cx| this.queue_history_sync(cx)));
        subs.push(Self::watch_home(&home, window, cx));
        for h in &aside {
            subs.push(Self::watch_home(h, window, cx));
        }
        // Whatever is still waiting to be saved is saved before the app goes. The background hub
        // and its chats carry on, or stop with the app, as the setting says.
        subs.push(cx.on_app_quit(|this, cx| {
            for h in this.drafts.clone().into_iter().chain(std::iter::once(this.home.clone())) {
                h.update(cx, |h, cx| h.flush(cx));
            }
            let store = this.store.read(cx);
            let keep = store.desktop.settings().keep_chats_running;
            let busy = store.sessions.iter().filter(|s| s.meta.parent.is_none() && s.meta.status.is_busy()).count();
            store.hub.quit(keep);
            if keep && busy > 0 && store.hub.is_local() {
                crate::hub_link::say_chats_keep_running(busy);
            }
            async {}
        }));
        subs.push(cx.subscribe_in(&updater, window, |this, updater, ev: &UpdateEvent, window, cx| match ev {
            UpdateEvent::Ready { version, restart } => {
                let busy = this.store.read(cx).sessions.iter().filter(|s| s.meta.status.is_live()).count();
                if *restart && busy == 0 {
                    Updater::restart(updater, cx);
                    return;
                }
                let text = if *restart {
                    format!("Mothr {version} is installed. Restart from the sidebar when your chats are done.")
                } else {
                    format!("Mothr {version} is installed. It starts next time, or restart from the sidebar.")
                };
                window.push_notification(Notification::info(text), cx);
            }
        }));
        subs.push(cx.subscribe_in(&store, window, |this, _, ev: &StoreEvent, window, cx| match ev {
            StoreEvent::Toast(level, text) => {
                // Another computer's news says whose it is.
                let store = this.store.read(cx);
                let text = if store.hub.is_local() { text.clone() } else { format!("{}: {text}", store.computer_name) };
                let n = match level {
                    NoticeLevel::Info => Notification::info(text),
                    NoticeLevel::Warning => Notification::warning(text),
                    NoticeLevel::Error => Notification::error(text),
                };
                window.push_notification(n, cx);
            }
            StoreEvent::Draft(d) => this.draft_saved(d.clone(), window, cx),
            StoreEvent::DraftRemoved(id) => this.draft_removed(*id, window, cx),
            StoreEvent::Drafts => {
                for d in this.store.read(cx).drafts.clone() {
                    this.draft_saved(d, window, cx);
                }
            }
            StoreEvent::Removed(id) => {
                this.chats.remove(id);
                this.unsplit(*id);
                this.history.forget(&Place::Session(*id));
                if this.route == Route::Session(*id) {
                    this.navigate(Route::Home, window, cx);
                }
            }
            _ => {}
        }));
        // Refresh relative times and remote status once a second.
        let ticker = cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_secs(1)).await;
                if this.update(cx, |_, cx| cx.notify()).is_err() {
                    break;
                }
            }
        });
        // The chats on screen keep their checkout and pull request read: the hub only watches
        // what a view keeps asking about.
        let pr_watch = cx.spawn(async move |this, cx| {
            // The first look waits for the window to settle on a chat.
            cx.background_executor().timer(Duration::from_secs(2)).await;
            loop {
                if this.update(cx, |this, cx| this.refresh_pull_requests(cx)).is_err() {
                    break;
                }
                cx.background_executor().timer(Duration::from_secs(45)).await;
            }
        });
        let focus = cx.focus_handle();
        let pref = store.read(cx).desktop.settings().theme;
        theme::apply_preference(pref, window, cx);
        subs.push(cx.observe_window_appearance(window, |this, window, cx| {
            let pref = this.store.read(cx).desktop.settings().theme;
            if pref == ThemePreference::System {
                theme::apply_preference(pref, window, cx);
            }
        }));
        let sidebar_open = store.read(cx).desktop.settings().sidebar_open;
        subs.push(cx.observe_in(&computers, window, |this, _, window, cx| {
            this.read_on_screen(window, cx);
            cx.notify();
        }));
        subs.push(cx.observe_in(&store, window, |this, _, window, cx| this.read_on_screen(window, cx)));
        subs.push(cx.observe_window_activation(window, |this, window, cx| this.read_on_screen(window, cx)));
        // The user is back.
        subs.push(cx.observe_in(&alerts, window, |this, _, window, cx| this.read_on_screen(window, cx)));
        let mut this = Self {
            store,
            computers,
            alerts,
            me,
            remote,
            updater,
            sidebar,
            sidebar_open,
            home,
            drafts: aside,
            discarded: vec![],
            designs,
            projects,
            workspaces,
            skills,
            remote_page,
            workspace_chats: HashMap::new(),
            chats: HashMap::new(),
            split: vec![],
            pane_shares: vec![],
            switcher: None,
            settings_view: None,
            picker: None,
            picker_for: PickerFor::Chat,
            resume: None,
            usage_open: false,
            computers_open: false,
            lightbox: None,
            lightbox_return: None,
            route: Route::Home,
            history: History { here: Some(Place::Home), ..Default::default() },
            focus,
            _subs: subs,
            _ticker: ticker,
            _pr_watch: pr_watch,
        };
        let home = this.home.clone();
        window.defer(cx, move |window, cx| home.update(cx, |h, cx| h.focus(window, cx)));
        this.dev_hooks(window, cx);
        this.refresh_drafts(cx);
        this
    }

    pub fn alerts(&self) -> &Entity<Alerts> {
        &self.alerts
    }

    pub fn store(&self) -> &Entity<Store> {
        &self.store
    }

    /// Put the keyboard here (this computer was just put on screen).
    pub fn focus_content(&self, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus, cx);
    }

    fn watch_home(home: &Entity<Home>, window: &mut Window, cx: &mut Context<Self>) -> Subscription {
        cx.subscribe_in(home, window, |this, home, ev: &HomeEvent, window, cx| {
            let active = *home == this.home;
            match ev {
                HomeEvent::Started(id) if active => {
                    this.open_session(*id, window, cx);
                    // A terminal opened beside the box carries on beside the chat, unless the
                    // chat runs in a worktree of its own: that terminal sits in the repo.
                    let own_folder = this.store.read(cx).session(*id).is_some_and(|s| s.meta.worktree.is_some());
                    if let Some((term, open)) = home.update(cx, |h, cx| h.take_terminal(cx)) {
                        let draft = term.read(cx).id();
                        if own_folder {
                            let _ = this.store.read(cx).hub.dispatch(AppCommand::TerminalClose { id: draft });
                        } else if let Some(chat) = this.chats.get(id).cloned() {
                            term.update(cx, |t, _| t.adopted(*id));
                            chat.update(cx, |c, cx| c.adopt_terminal(term, open, window, cx));
                        }
                    }
                }
                HomeEvent::PickProject if active => this.open_picker(PickerFor::Chat, window, cx),
                HomeEvent::AddProject if active => this.open_picker(PickerFor::AddToDraft, window, cx),
                HomeEvent::Resume if active => this.open_resume(window, cx),
                HomeEvent::Changed => this.refresh_drafts(cx),
                HomeEvent::Editor => cx.notify(),
                HomeEvent::Delete => {
                    let id = home.read(cx).id;
                    this.discard_draft(id, window, cx);
                }
                _ => {}
            }
        })
    }

    /// Tell the sidebar which drafts exist: the ones set aside, plus the box on screen if it has
    /// something in it.
    fn refresh_drafts(&mut self, cx: &mut Context<Self>) {
        let on_home = self.route == Route::Home;
        let mut rows = vec![];
        for (home, active) in self.drafts.iter().map(|h| (h, false)).chain(std::iter::once((&self.home, on_home))) {
            let h = home.read(cx);
            if h.has_draft(cx) {
                rows.push(DraftRow { id: h.id, preview: h.preview(cx), agent: h.agent(), project: h.project_name(), active: active || (home == &self.home && on_home) });
            }
        }
        self.sidebar.update(cx, |s, cx| s.set_drafts(rows, cx));
    }

    fn fresh_home(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Entity<Home> {
        let store = self.store.clone();
        let home = cx.new(|cx| Home::new(DraftId::new_v4(), store, window, cx));
        let sub = Self::watch_home(&home, window, cx);
        self._subs.push(sub);
        home
    }

    /// Put the box on screen aside when it holds a draft; otherwise it can be reused.
    fn stash_home(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.home.read(cx).has_draft(cx) {
            let fresh = self.fresh_home(window, cx);
            let old = std::mem::replace(&mut self.home, fresh);
            self.drafts.push(old);
        }
    }

    fn open_draft(&mut self, id: DraftId, window: &mut Window, cx: &mut Context<Self>) {
        if self.home.read(cx).id != id {
            let Some(i) = self.drafts.iter().position(|h| h.read(cx).id == id) else { return };
            let wanted = self.drafts.remove(i);
            self.stash_home(window, cx);
            self.home = wanted;
        }
        self.navigate(Route::Home, window, cx);
        self.home.update(cx, |h, cx| h.focus(window, cx));
    }

    /// The box (on screen or aside) that holds draft `id`.
    fn draft_home(&self, id: DraftId, cx: &App) -> Option<Entity<Home>> {
        std::iter::once(&self.home).chain(&self.drafts).find(|h| h.read(cx).id == id).cloned()
    }

    /// Delete a draft, with a few seconds to take it back.
    fn discard_draft(&mut self, id: DraftId, window: &mut Window, cx: &mut Context<Self>) {
        let home = if self.home.read(cx).id == id {
            let fresh = self.fresh_home(window, cx);
            let old = std::mem::replace(&mut self.home, fresh);
            if self.route == Route::Home {
                self.home.update(cx, |h, cx| h.focus(window, cx));
            }
            old
        } else {
            let Some(i) = self.drafts.iter().position(|h| h.read(cx).id == id) else { return };
            self.drafts.remove(i)
        };
        home.update(cx, |h, cx| h.discard(cx));
        self.discarded.retain(|h| h.read(cx).id != id);
        self.discarded.push(home);
        self.refresh_drafts(cx);
        cx.notify();

        let ws = cx.entity().downgrade();
        let note = Notification::new()
            .id1::<UndoDraft>(id.to_string())
            .icon(icon("trash"))
            .message("Draft deleted")
            .action(move |_, _, cx| {
                let (ws, note) = (ws.clone(), cx.entity().downgrade());
                Button::new("undo-draft").label("Undo").on_click(move |_, window, cx| {
                    let _ = ws.update(cx, |ws, cx| ws.undo_discard(id, window, cx));
                    let _ = note.update(cx, |n, cx| n.dismiss(window, cx));
                })
            });
        window.push_notification(note, cx);
        // A toast with an action stays until closed: this one goes after five seconds, and the
        // draft with it.
        cx.spawn_in(window, async move |this, cx| {
            cx.background_executor().timer(UNDO_FOR).await;
            let _ = this.update_in(cx, |this, window, cx| {
                window.remove_notification1::<UndoDraft>(id.to_string(), cx);
                this.discarded.retain(|h| h.read(cx).id != id);
            });
        })
        .detach();
    }

    /// Bring back a draft deleted moments ago.
    fn undo_discard(&mut self, id: DraftId, window: &mut Window, cx: &mut Context<Self>) {
        let Some(i) = self.discarded.iter().position(|h| h.read(cx).id == id) else { return };
        let home = self.discarded.remove(i);
        home.update(cx, |h, cx| h.undiscard(cx));
        // Back in the box if that's empty and on screen, else among the drafts.
        if self.route == Route::Home && !self.home.read(cx).has_draft(cx) {
            self.home = home;
            self.home.update(cx, |h, cx| h.focus(window, cx));
        } else {
            self.drafts.push(home);
        }
        self.refresh_drafts(cx);
        cx.notify();
    }

    /// The hub has a draft, saved here or by a remote view: show what's new.
    fn draft_saved(&mut self, draft: Draft, window: &mut Window, cx: &mut Context<Self>) {
        if self.discarded.iter().any(|h| h.read(cx).id == draft.id) {
            return;
        }
        match self.draft_home(draft.id, cx) {
            Some(h) => h.update(cx, |h, cx| h.apply_remote(&draft, window, cx)),
            None => {
                // Started on the phone.
                let store = self.store.clone();
                let home = cx.new(|cx| Home::restore(draft, store, window, cx));
                let sub = Self::watch_home(&home, window, cx);
                self._subs.push(sub);
                self.drafts.push(home);
            }
        }
        self.refresh_drafts(cx);
    }

    /// A draft was sent or deleted, here or by a remote view.
    fn draft_removed(&mut self, id: DraftId, window: &mut Window, cx: &mut Context<Self>) {
        let Some(home) = self.draft_home(id, cx) else { return };
        // Our own deletion of an emptied box, or typing since: nothing to take away.
        let keep = home.read(cx).saving() || !home.read(cx).has_draft(cx);
        if keep {
            return;
        }
        if home == self.home {
            self.home = self.fresh_home(window, cx);
            if self.route == Route::Home {
                self.home.update(cx, |h, cx| h.focus(window, cx));
            }
        } else {
            self.drafts.retain(|h| *h != home);
        }
        self.refresh_drafts(cx);
        cx.notify();
    }

    /// Developer hooks for screenshots / smoke tests:
    /// `MOTHR_OPEN=settings|picker|resume|terminal|latest|changes|designs|design|projects|project:<path>[:<file>[:full]]` and
    /// `MOTHR_DEV_PROMPT="<agent_id>|<mode>|<model>|<chat|design>|<prompt>"` (project = cwd).
    /// `MOTHR_DEV_QUIT_MS=<n>` quits the app (as Ctrl+Q does) after that long.
    fn dev_hooks(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(ms) = std::env::var("MOTHR_DEV_QUIT_MS").ok().and_then(|v| v.parse::<u64>().ok()) {
            cx.spawn(async move |_, cx| {
                cx.background_executor().timer(Duration::from_millis(ms)).await;
                cx.update(|cx| cx.quit());
            })
            .detach();
        }
        let open = std::env::var("MOTHR_OPEN").ok();
        let prompt = std::env::var("MOTHR_DEV_PROMPT").ok();
        if open.is_none() && prompt.is_none() {
            return;
        }
        let open_delay = std::env::var("MOTHR_OPEN_DELAY_MS").ok().and_then(|v| v.parse::<u64>().ok());
        cx.spawn_in(window, async move |this, cx| {
            cx.background_executor().timer(Duration::from_millis(1500)).await;
            // Only the computer on screen follows them.
            if this.update(cx, |this, cx| this.computers.read(cx).active != this.me).unwrap_or(true) {
                return;
            }
            if let (Some(ms), Some(_)) = (open_delay, prompt.as_ref()) {
                // Start the dev prompt now, open the requested view later.
                let p = prompt.clone();
                let _ = this.update_in(cx, |this, window, cx| this.run_dev_prompt(p.as_deref(), window, cx));
                cx.background_executor().timer(Duration::from_millis(ms)).await;
                let _ = this.update_in(cx, |this, window, cx| this.run_dev_open(open.as_deref(), window, cx));
                return;
            }
            let _ = this.update_in(cx, |this, window, cx| {
                this.run_dev_prompt(prompt.as_deref(), window, cx);
                this.run_dev_open(open.as_deref(), window, cx);
            });
        })
        .detach();
    }

    /// Where we are now, in history terms.
    fn place(&self, cx: &App) -> Place {
        match self.route {
            Route::Home => Place::Home,
            Route::Session(id) => Place::Session(id),
            Route::Settings => Place::Settings(self.settings_view.as_ref().map(|v| v.read(cx).section())),
            Route::Designs => Place::Designs(self.designs.read(cx).place(cx)),
            Route::Projects => Place::Projects(self.projects.read(cx).place(cx)),
            Route::Workspaces => Place::Workspaces,
            Route::Skills => Place::Skills,
            Route::Remote => Place::Remote,
        }
    }

    /// Record the place once the current update has settled, so a move that changes the
    /// route and then the page within it is one step, not two.
    fn queue_history_sync(&mut self, cx: &mut Context<Self>) {
        if std::mem::replace(&mut self.history.sync_queued, true) {
            return;
        }
        let this = cx.entity().downgrade();
        cx.defer(move |cx| {
            let _ = this.update(cx, |this, cx| {
                this.history.sync_queued = false;
                let place = this.place(cx);
                this.history.arrive(place);
            });
        });
    }

    /// The mouse's back/forward buttons (and Alt+←/→, Cmd+[/] on macOS).
    fn go_history(&mut self, dir: NavigationDirection, window: &mut Window, cx: &mut Context<Self>) {
        let here = self.place(cx);
        let (from, to) = match dir {
            NavigationDirection::Back => (&mut self.history.back, &mut self.history.forward),
            NavigationDirection::Forward => (&mut self.history.forward, &mut self.history.back),
        };
        let Some(target) = from.pop() else { return };
        to.push(here);
        self.restore(target, window, cx);
        // Whatever we actually landed on is "here" now, so the step isn't recorded again.
        self.history.here = Some(self.place(cx));
    }

    fn restore(&mut self, place: Place, window: &mut Window, cx: &mut Context<Self>) {
        match place {
            Place::Home => {
                self.navigate(Route::Home, window, cx);
                self.home.update(cx, |h, cx| h.focus(window, cx));
            }
            Place::Session(id) => self.open_session(id, window, cx),
            Place::Settings(section) => self.open_settings(section, window, cx),
            Place::Designs(p) => {
                self.navigate(Route::Designs, window, cx);
                self.designs.update(cx, |d, cx| d.restore(p, window, cx));
            }
            Place::Projects(p) => {
                self.navigate(Route::Projects, window, cx);
                self.projects.update(cx, |pr, cx| pr.restore(p, window, cx));
            }
            Place::Workspaces => self.open_workspaces(window, cx),
            Place::Skills => self.open_skills(window, cx),
            Place::Remote => self.open_remote(window, cx),
        }
    }

    fn navigate(&mut self, route: Route, window: &mut Window, cx: &mut Context<Self>) {
        self.route = route;
        self.queue_history_sync(cx);
        self.picker = None;
        self.resume = None;
        self.usage_open = false;
        self.computers_open = false;
        self.lightbox = None;
        if route == Route::Settings && self.settings_view.is_none() {
            let store = self.store.clone();
            let remote = self.remote.clone();
            let updater = self.updater.clone();
            let alerts = self.alerts.clone();
            let view = cx.new(|cx| SettingsView::new(store, remote, updater, alerts, window, cx));
            // Moving between its sections is history.
            cx.subscribe(&view, |this, _, _: &SectionChanged, cx| this.queue_history_sync(cx)).detach();
            self.settings_view = Some(view);
        }
        let active = match route {
            Route::Session(id) => Some(id),
            _ => None,
        };
        // Each workspace remembers the chat it had open.
        if let Some(id) = active {
            let store = self.store.read(cx);
            if let Some(ws) = store.session(id).and_then(|s| store.workspace_of(&s.meta)) {
                self.workspace_chats.insert(ws, id);
            }
        }
        let designs = route == Route::Designs;
        let projects = route == Route::Projects;
        let workspaces = route == Route::Workspaces;
        let skills = route == Route::Skills;
        let remote = route == Route::Remote;
        self.sidebar.update(cx, |s, cx| {
            s.set_active(active, designs, projects, workspaces, skills, cx);
            s.set_remote_active(remote, cx);
        });
        self.refresh_drafts(cx);
        cx.notify();
    }

    /// Settings, on `section` or as it was left.
    pub fn open_settings(&mut self, section: Option<Section>, window: &mut Window, cx: &mut Context<Self>) {
        self.navigate(Route::Settings, window, cx);
        if let (Some(section), Some(view)) = (section, &self.settings_view) {
            view.update(cx, |v, cx| v.show(section, cx));
        }
    }

    /// The Design page, as it was left.
    fn open_designs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.navigate(Route::Designs, window, cx);
        self.designs.update(cx, |d, cx| d.refresh(cx));
    }

    /// The Projects page, as it was left.
    fn open_projects(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // Asking again while on it goes back to the list.
        if self.route == Route::Projects {
            self.projects.update(cx, |p, cx| p.show_list(window, cx));
        } else {
            self.navigate(Route::Projects, window, cx);
            self.projects.update(cx, |p, cx| p.focus(window, cx));
        }
    }

    /// The Workspaces overview.
    fn open_workspaces(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.navigate(Route::Workspaces, window, cx);
        self.workspaces.update(cx, |w, cx| w.focus(window, cx));
    }

    /// Screens and nearby computers.
    pub fn open_remote(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.navigate(Route::Remote, window, cx);
        self.remote_page.update(cx, |r, cx| r.focus(window, cx));
    }

    /// The skill library and discovery.
    pub fn open_skills(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.navigate(Route::Skills, window, cx);
        self.skills.update(cx, |s, cx| {
            s.refresh(cx);
            s.focus(window, cx);
        });
    }

    /// Make `id` the workspace on screen. A chat from another workspace gives way to the one
    /// this workspace had open (or a new chat), like switching spaces in a browser; pages that
    /// aren't chats stay put.
    fn switch_workspace(&mut self, id: WorkspaceId, window: &mut Window, cx: &mut Context<Self>) {
        let store = self.store.read(cx);
        if store.workspace(id).is_none() {
            return;
        }
        let changed = store.active_workspace_id() != Some(id);
        let showing_chat = match self.route {
            Route::Session(sid) => store.session(sid).is_some_and(|s| store.workspace_of(&s.meta) != Some(id)),
            _ => false,
        };
        if changed {
            self.store.update(cx, |s, cx| {
                // Show it now; the hub's broadcast confirms it a moment later.
                s.active_workspace = Some(id);
                s.dispatch(AppCommand::SelectWorkspace { id }, window, cx);
                cx.notify();
            });
        }
        if showing_chat {
            self.show_workspace(id, window, cx);
        }
        cx.notify();
    }

    /// Open the chat a workspace had open, else its most recent one, else a new chat.
    fn show_workspace(&mut self, id: WorkspaceId, window: &mut Window, cx: &mut Context<Self>) {
        let store = self.store.read(cx);
        let remembered = self.workspace_chats.get(&id).copied().filter(|c| store.session(*c).is_some_and(|s| store.workspace_of(&s.meta) == Some(id)));
        let target = remembered.or_else(|| store.workspace_chats(id).first().map(|s| s.meta.id));
        match target {
            Some(chat) => self.open_session(chat, window, cx),
            None => self.new_chat(None, window, cx),
        }
    }

    /// Step to the next (or previous) workspace, wrapping around.
    fn cycle_workspace(&mut self, step: isize, window: &mut Window, cx: &mut Context<Self>) {
        let store = self.store.read(cx);
        let n = store.workspaces.len() as isize;
        if n < 2 {
            return;
        }
        let at = store.active_workspace_id().and_then(|a| store.workspaces.iter().position(|w| w.id == a)).unwrap_or(0) as isize;
        let id = store.workspaces[(at + step).rem_euclid(n) as usize].id;
        self.switch_workspace(id, window, cx);
    }

    fn jump_to_workspace(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(id) = self.store.read(cx).workspaces.get(index).map(|w| w.id) {
            self.switch_workspace(id, window, cx);
        }
    }

    /// One project's files.
    fn open_project(&mut self, project: ProjectRef, window: &mut Window, cx: &mut Context<Self>) {
        self.navigate(Route::Projects, window, cx);
        self.projects.update(cx, |p, cx| p.open_project(project, window, cx));
    }

    /// The Design gallery, ready to describe a new design.
    fn new_design(&mut self, project: Option<ProjectRef>, window: &mut Window, cx: &mut Context<Self>) {
        self.navigate(Route::Designs, window, cx);
        self.designs.update(cx, |d, cx| d.start_new(project, window, cx));
    }

    fn open_session(&mut self, id: SessionId, window: &mut Window, cx: &mut Context<Self>) {
        // Design chats live next to their design, on the Design page.
        // (A session started a moment ago may not have reached the store yet.)
        let store = self.store.read(cx);
        let meta = store.session(id).map(|s| s.meta.clone()).or_else(|| store.hub.session(id).map(|s| s.meta));
        let design = meta.filter(|m| m.kind == SessionKind::Design).map(|m| m.project);
        if let Some(project) = design {
            self.navigate(Route::Designs, window, cx);
            self.designs.update(cx, |d, cx| d.open_project(project, Some(id), window, cx));
            self.store.update(cx, |s, cx| {
                s.dispatch(AppCommand::MarkRead { id }, window, cx);
            });
            return;
        }
        // A chat from another workspace brings its workspace along.
        let ws = {
            let store = self.store.read(cx);
            let meta = store.session(id).map(|s| s.meta.clone()).or_else(|| store.hub.session(id).map(|s| s.meta));
            meta.and_then(|m| {
                let root = m.parent.and_then(|p| store.session(p)).map(|p| p.meta.clone()).unwrap_or(m);
                store.workspace_of(&root)
            })
        };
        if let Some(ws) = ws
            && self.store.read(cx).active_workspace_id() != Some(ws)
        {
            self.store.update(cx, |s, cx| {
                s.active_workspace = Some(ws);
                s.dispatch(AppCommand::SelectWorkspace { id: ws }, window, cx);
                cx.notify();
            });
        }
        self.ensure_chat(id, window, cx);
        // A chat opened from a side pane takes the main place.
        self.unsplit(id);
        if let Some(c) = self.chats.get(&id) {
            c.update(cx, |c, cx| c.set_pane(false, cx));
        }
        self.navigate(Route::Session(id), window, cx);
        self.store.update(cx, |s, cx| {
            s.dispatch(AppCommand::MarkRead { id }, window, cx);
        });
        if let Some(chat) = self.chats.get(&id).cloned() {
            window.defer(cx, move |window, cx| chat.update(cx, |c, cx| c.focus(window, cx)));
        }
    }

    /// Ask the hub to read the checkout and pull request of the chats on screen.
    fn refresh_pull_requests(&self, cx: &mut Context<Self>) {
        let store = self.store.read(cx);
        for id in self.visible_chats() {
            let Some(m) = store.session(id).map(|s| &s.meta) else { continue };
            if m.parent.is_none() && !m.general && m.kind == SessionKind::Chat && crate::repo::is_repo(&store.hub, m.cwd()) {
                let _ = store.hub.dispatch(AppCommand::PrRefresh { id });
            }
        }
    }

    /// The chat view for `id`, made the first time.
    fn ensure_chat(&mut self, id: SessionId, window: &mut Window, cx: &mut Context<Self>) {
        if self.chats.contains_key(&id) {
            return;
        }
        let store = self.store.clone();
        let view = cx.new(|cx| ChatView::new(id, store, window, cx));
        self._subs.push(cx.subscribe_in(&view, window, |this, _, ev: &ChatEvent, window, cx| match ev {
            ChatEvent::Open(id) => this.open_session(*id, window, cx),
            ChatEvent::AddProject(id) => this.open_picker(PickerFor::AddToChat(*id), window, cx),
            ChatEvent::ClosePane(id) => this.close_pane(*id, window, cx),
            ChatEvent::Detach(id) => this.detach(*id, window, cx),
            ChatEvent::Editor => cx.notify(),
        }));
        self.chats.insert(id, view);
    }

    /// The chats on screen, the main one first.
    fn visible_chats(&self) -> Vec<SessionId> {
        match self.route {
            Route::Session(id) => std::iter::once(id).chain(self.split.iter().copied()).collect(),
            _ => vec![],
        }
    }

    /// What ends in a chat the user is looking at is read, so no device tells them about it.
    fn read_on_screen(&self, window: &mut Window, cx: &mut Context<Self>) {
        if !window.is_window_active() || self.alerts.read(cx).away(cx) || self.computers.read(cx).active != self.me {
            return;
        }
        let store = self.store.read(cx);
        let unread = self.visible_chats().into_iter().filter(|id| store.session(*id).is_some_and(|s| s.meta.unread));
        for id in unread {
            let _ = store.hub.dispatch(AppCommand::MarkRead { id });
        }
    }

    /// The share of each chat on screen. One without a width yet gets an average one.
    fn shares(&self) -> Vec<f32> {
        let mut shares = self.pane_shares.clone();
        let usual = if shares.is_empty() { 1. } else { shares.iter().sum::<f32>() / shares.len() as f32 };
        shares.resize(self.split.len() + 1, usual);
        shares
    }

    /// Take chat `id` out of the side panes; the others share its room.
    fn unsplit(&mut self, id: SessionId) {
        if let Some(i) = self.split.iter().position(|s| *s == id) {
            self.split.remove(i);
            self.drop_share(i + 1);
        }
    }

    /// The first side pane, to take the main chat's place at its own width.
    fn take_first_pane(&mut self) -> Option<SessionId> {
        (!self.split.is_empty()).then(|| {
            self.drop_share(0);
            self.split.remove(0)
        })
    }

    fn drop_share(&mut self, pane: usize) {
        if pane < self.pane_shares.len() {
            self.pane_shares.remove(pane);
        }
    }

    /// Give pane `id` more of the room (`by` above 1) or less.
    fn scale_pane(&mut self, id: SessionId, by: f32, cx: &mut Context<Self>) {
        let Some(i) = self.visible_chats().iter().position(|v| *v == id) else { return };
        let mut shares = self.shares();
        let total: f32 = shares.iter().sum();
        shares[i] = (shares[i] * by).clamp(total * 0.1, total * 4.);
        self.pane_shares = shares;
        cx.notify();
    }

    /// Open chat `id` beside the one on screen (as a side pane). Anywhere but a chat, it just opens.
    fn add_pane(&mut self, id: SessionId, window: &mut Window, cx: &mut Context<Self>) {
        let main = match self.route {
            Route::Session(main) => main,
            _ => return self.open_session(id, window, cx),
        };
        let design = self.store.read(cx).session(id).is_some_and(|s| s.meta.kind == SessionKind::Design);
        if design || self.store.read(cx).session(id).is_none() {
            return self.open_session(id, window, cx);
        }
        self.ensure_chat(id, window, cx);
        if id != main && !self.split.contains(&id) {
            self.split.push(id);
            if let Some(c) = self.chats.get(&id) {
                c.update(cx, |c, cx| c.set_pane(true, cx));
            }
            self.store.update(cx, |s, cx| {
                s.dispatch(AppCommand::MarkRead { id }, window, cx);
            });
        }
        if let Some(c) = self.chats.get(&id).cloned() {
            window.defer(cx, move |window, cx| c.update(cx, |c, cx| c.focus(window, cx)));
        }
        cx.notify();
    }

    /// Close a side pane. The chat isn't touched; it is still in the sidebar.
    fn close_pane(&mut self, id: SessionId, window: &mut Window, cx: &mut Context<Self>) {
        if self.route == Route::Session(id) {
            // The main chat goes: the first pane takes its place.
            if let Some(next) = self.take_first_pane() {
                self.open_session(next, window, cx);
            }
            return;
        }
        self.unsplit(id);
        if let Some(c) = self.chats.get(&id) {
            c.update(cx, |c, cx| c.set_pane(false, cx));
        }
        if let Some(main) = self.visible_chats().first().and_then(|m| self.chats.get(m)).cloned() {
            window.defer(cx, move |window, cx| main.update(cx, |c, cx| c.focus(window, cx)));
        }
        cx.notify();
    }

    /// The chat with the keyboard, or the main one.
    fn focused_chat(&self, window: &Window, cx: &App) -> Option<SessionId> {
        let visible = self.visible_chats();
        visible.iter().copied().find(|id| self.chats.get(id).is_some_and(|c| c.read(cx).has_focus(window, cx))).or_else(|| visible.first().copied())
    }

    /// Move the keyboard to the next (`step` 1) or previous (-1) pane, wrapping around.
    fn step_pane(&mut self, step: isize, window: &mut Window, cx: &mut Context<Self>) {
        let visible = self.visible_chats();
        if visible.len() < 2 {
            return;
        }
        let at = self.focused_chat(window, cx).and_then(|id| visible.iter().position(|v| *v == id)).unwrap_or(0);
        let next = (at as isize + step).rem_euclid(visible.len() as isize) as usize;
        if let Some(c) = self.chats.get(&visible[next]).cloned() {
            c.update(cx, |c, cx| c.focus(window, cx));
        }
    }

    /// Move a chat to a window of its own, leaving the panes without it.
    fn detach(&mut self, id: SessionId, window: &mut Window, cx: &mut Context<Self>) {
        detached::open(self.store.clone(), id, cx);
        if self.route == Route::Session(id) {
            match self.take_first_pane() {
                Some(next) => self.open_session(next, window, cx),
                None => self.navigate(Route::Home, window, cx),
            }
        } else {
            self.close_pane(id, window, cx);
        }
        // The window owns its own view of the chat now.
        self.chats.remove(&id);
    }

    fn open_switcher(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let skip = self.visible_chats();
        let store = self.store.clone();
        let sw = cx.new(|cx| ChatSwitcher::new(store, skip, window, cx));
        self._subs.push(cx.subscribe_in(&sw, window, |this, _, ev: &SwitcherEvent, window, cx| {
            this.switcher = None;
            match ev {
                SwitcherEvent::Picked(id) => this.add_pane(*id, window, cx),
                SwitcherEvent::Dismiss => {
                    let main = this.visible_chats().first().and_then(|m| this.chats.get(m)).cloned();
                    if let Some(c) = main {
                        c.update(cx, |c, cx| c.focus(window, cx));
                    }
                }
            }
            cx.notify();
        }));
        sw.update(cx, |s, cx| s.focus(window, cx));
        self.picker = None;
        self.resume = None;
        self.switcher = Some(sw);
        cx.notify();
    }

    fn new_chat(&mut self, project: Option<ProjectRef>, window: &mut Window, cx: &mut Context<Self>) {
        // A new chat while writing one starts a second draft; an empty box is just reused.
        if self.route != Route::Home || self.home.read(cx).has_draft(cx) {
            self.stash_home(window, cx);
        }
        self.navigate(Route::Home, window, cx);
        self.home.update(cx, |h, cx| {
            if let Some(p) = project {
                h.set_project(p, cx);
            }
            h.focus(window, cx);
        });
    }

    fn run_dev_prompt(&mut self, prompt: Option<&str>, window: &mut Window, cx: &mut Context<Self>) {
        let this = self;
        if let Some(spec) = prompt {
            let parts: Vec<&str> = spec.splitn(5, '|').collect();
            if let [agent, mode, model, kind, text] = parts[..] {
                let cmd = AppCommand::NewSession {
                    agent: AgentKind::from_id(agent).unwrap_or(AgentKind::ClaudeCode),
                    kind: if kind == "design" { SessionKind::Design } else { SessionKind::Chat },
                    project: std::env::current_dir().unwrap_or_default(),
                    mode: PermissionMode::from_id(mode).unwrap_or_default(),
                    model: (!model.is_empty()).then(|| model.to_string()),
                    effort: None,
                    context: None,
                    prompt: Some(text.to_string()),
                    workspace: None,
                    extra_projects: vec![],
                    worktree: (kind == "worktree").then(WorktreeRequest::default),
                    account: None,
                };
                if let Some(id) = this.store.update(cx, |s, cx| s.dispatch(cmd, window, cx)) {
                    this.open_session(id, window, cx);
                }
            }
        }
    }

    fn run_dev_open(&mut self, open: Option<&str>, window: &mut Window, cx: &mut Context<Self>) {
        let this = self;
        if let Ok(text) = std::env::var("MOTHR_PREFILL") {
            let route = this.route;
            let chats = this.chats.clone();
            let text2 = text.clone();
            let home = this.home.clone();
            window.defer(cx, move |window, cx| {
                if route == Route::Home {
                    home.update(cx, |h, cx| h.prefill(&text2, window, cx));
                }
                if let Route::Session(id) = route
                    && let Some(c) = chats.get(&id) {
                        c.update(cx, |c, cx| c.prefill(&text2, window, cx));
                    }
            });
        }
        match open {
            Some("settings") => this.navigate(Route::Settings, window, cx),
            // MOTHR_OPEN=settings:<section>, e.g. settings:new-chats; remote is settings:remote.
            Some(s) if s.starts_with("settings:") => this.open_settings(Section::from_id(&s["settings:".len()..]), window, cx),
            Some("remote") => this.open_settings(Some(Section::Remote), window, cx),
            // MOTHR_OPEN=palette[:<text>]: the command palette, with this in its box (">" alone
            // unless it says, e.g. palette:@theme).
            Some(s) if s == "palette" || s.starts_with("palette:") => {
                let text = s.strip_prefix("palette:").unwrap_or(">").to_string();
                window.defer(cx, move |window, cx| crate::ui::palette::show(&text, window, cx));
            }
            // MOTHR_OPEN=editor: the prompt editor of the new chat, or of the open chat (with
            // MOTHR_PREFILL's text, MOTHR_EDITOR_LAYOUT=split|preview).
            Some("editor") => {
                let home = this.home.clone();
                let chat = match this.route {
                    Route::Session(id) => this.chats.get(&id).cloned(),
                    _ => None,
                };
                window.defer(cx, move |window, cx| match chat {
                    Some(c) => c.update(cx, |c, cx| c.open_editor(window, cx)),
                    None => home.update(cx, |h, cx| h.open_editor(window, cx)),
                });
            }
            // MOTHR_OPEN=discard: delete the draft in the box (MOTHR_PREFILL's), to see the undo toast.
            Some("discard") => {
                let ws = cx.entity();
                window.defer(cx, move |window, cx| {
                    ws.update(cx, |ws, cx| {
                        let id = ws.home.read(cx).id;
                        ws.home.update(cx, |h, cx| h.flush(cx));
                        ws.discard_draft(id, window, cx);
                    })
                });
            }
            // MOTHR_OPEN=computers: the switcher's list; MOTHR_OPEN=add-computer: the form.
            Some("computers") => {
                this.computers_open = true;
                cx.notify();
            }
            Some("add-computer") => super::computers::open_add(this.computers.clone(), window, cx),
            Some("picker") => this.open_picker(PickerFor::Chat, window, cx),
            Some("resume") => this.open_resume(window, cx),
            Some("terminal") => this.toggle_terminal(window, cx),
            // MOTHR_OPEN=resume:<agent id>:<agent session id> resumes that past chat.
            Some(p) if p.starts_with("resume:") => {
                let mut parts = p.splitn(3, ':').skip(1);
                let (Some(agent), Some(sid)) = (parts.next().and_then(AgentKind::from_id), parts.next()) else { return };
                let chat = this.store.read(cx).hub.past_chats(agent).ok().and_then(|cs| cs.into_iter().find(|c| c.id == sid));
                if let Some(chat) = chat {
                    let cmd = AppCommand::ResumePast { agent, agent_session_id: chat.id, project: chat.cwd, title: Some(chat.title), workspace: None };
                    if let Some(id) = this.store.update(cx, |s, cx| s.dispatch(cmd, window, cx)) {
                        this.open_session(id, window, cx);
                    }
                }
            }
            Some("usage") => {
                this.usage_open = true;
                cx.notify();
            }
            Some("designs") => this.open_designs(window, cx),
            Some("projects") => this.open_projects(window, cx),
            Some("workspaces") => this.open_workspaces(window, cx),
            Some("skills") => this.open_skills(window, cx),
            Some("screens") => this.open_remote(window, cx),
            // MOTHR_OPEN=skills:discover[:<owner/repo>] opens Discover (browsing a popular repo);
            // skills:search:<query> searches.
            Some(p) if p.starts_with("skills:discover") || p.starts_with("skills:search:") => {
                this.open_skills(window, cx);
                let repo = p.strip_prefix("skills:discover:").or(p.strip_prefix("skills:")).filter(|r| *r != "discover").map(str::to_string);
                this.skills.update(cx, |s, cx| s.open_discover(repo.as_deref(), window, cx));
            }
            // MOTHR_OPEN=image:<path> opens the image viewer (for screenshots).
            Some(p) if p.starts_with("image:") => {
                let path = PathBuf::from(&p["image:".len()..]);
                let ws = cx.entity();
                window.defer(cx, move |window, cx| ws.update(cx, |ws, cx| ws.view_image(path, window, cx)));
            }
            Some(p) if p.starts_with("project:") => {
                // MOTHR_OPEN=project:<path>[:<file>[:full]] opens a project (and a file) for screenshots.
                let mut parts = p["project:".len()..].splitn(3, ':');
                let path = PathBuf::from(parts.next().unwrap_or_default());
                let file = parts.next().map(str::to_string).filter(|f| !f.is_empty());
                let full = parts.next() == Some("full");
                let project = this.store.read(cx).hub.project(&path).unwrap_or_else(|| ProjectRef::from_path(path));
                this.open_project(project, window, cx);
                this.projects.update(cx, |pp, cx| pp.dev_open(file, full, window, cx));
            }
            Some("changes") => {
                let id = this.store.read(cx).sessions.iter().rev().find(|s| s.meta.parent.is_none() && s.meta.kind == SessionKind::Chat).map(|s| s.meta.id);
                if let Some(id) = id {
                    this.open_session(id, window, cx);
                    if let Some(chat) = this.chats.get(&id) {
                        chat.update(cx, |c, cx| c.set_changes_open(true, cx));
                    }
                }
            }
            // MOTHR_OPEN=files | files:share | files:shared: the newest chat with its files beside
            // it, and the share dialog of the first one that isn't shared, or is.
            Some(o) if o == "files" || o.starts_with("files:") => {
                let id = this.store.read(cx).sessions.iter().rev().find(|s| s.meta.parent.is_none() && s.meta.kind == SessionKind::Chat).map(|s| s.meta.id);
                let Some(id) = id else { return };
                this.open_session(id, window, cx);
                if let Some(chat) = this.chats.get(&id) {
                    chat.update(cx, |c, cx| c.set_files_open(true, window, cx));
                }
                let Some(shared) = o.strip_prefix("files:").map(|what| what == "shared") else { return };
                let store = this.store.clone();
                window
                    .spawn(cx, async move |cx| {
                        cx.background_executor().timer(std::time::Duration::from_millis(1500)).await;
                        let _ = cx.update(|window, cx| {
                            let s = store.read(cx);
                            let file = s.chat_files(id).unwrap_or_default().iter().find(|f| mothr_core::can_share(f) && s.shares.of(f.session, &f.entry).is_some() == shared).cloned();
                            if let Some(file) = file {
                                mothr_ui::share::open(super::host::host(&store), file, window, cx);
                            }
                        });
                    })
                    .detach();
            }
            // MOTHR_OPEN=chat | chatgraph: the newest chat, with its graph of commits open for chatgraph.
            Some("chat") | Some("chatgraph") => {
                let id = this.store.read(cx).sessions.iter().rev().find(|s| s.meta.parent.is_none() && s.meta.kind == SessionKind::Chat).map(|s| s.meta.id);
                if let Some(id) = id {
                    this.open_session(id, window, cx);
                    if open == Some("chatgraph")
                        && let Some(chat) = this.chats.get(&id)
                    {
                        chat.update(cx, |c, cx| c.set_graph_open(true, window, cx));
                    }
                }
            }
            Some("design") => {
                this.navigate(Route::Designs, window, cx);
                this.designs.update(cx, |d, cx| d.open_latest_when_ready(cx));
            }
            Some("subagent") => {
                let id = this.store.read(cx).sessions.iter().rev().find(|s| s.meta.parent.is_some()).map(|s| s.meta.id);
                if let Some(id) = id {
                    this.open_session(id, window, cx);
                }
            }
            Some("newchat") => {
                // MOTHR_OPEN=newchat: the new-chat box with the current folder as its repo.
                this.new_chat(Some(ProjectRef::from_path(std::env::current_dir().unwrap_or_default())), window, cx);
            }
            Some("branchgate") => {
                // MOTHR_OPEN=branchgate: a new chat in the current repo, sent once agents are known.
                let project = ProjectRef::from_path(std::env::current_dir().unwrap_or_default());
                this.new_chat(Some(project), window, cx);
                cx.spawn_in(window, async move |this, cx| {
                    cx.background_executor().timer(Duration::from_millis(2500)).await;
                    let _ = this.update_in(cx, |this, window, cx| this.home.update(cx, |h, cx| h.dev_send("Fix the flaky upload test", window, cx)));
                })
                .detach();
            }
            Some("graph") => {
                // A made-up chat in the current folder, with its git graph open beside it.
                let mut m = SessionMeta::new(AgentKind::ClaudeCode, SessionKind::Chat, std::env::current_dir().unwrap_or_default(), PermissionMode::Ask);
                m.title = "Tidy up the release workflow".into();
                m.status = SessionStatus::Idle;
                let repo = m.project.clone();
                let mut s = SessionState::new(m);
                // Two of the repo's commits: referenced in a sent message, and waiting in the composer.
                let refs: Vec<super::commit_ref::CommitRef> = mothr_git::snapshot(&repo, &mothr_git::Filter { limit: 4, ..Default::default() })
                    .map(|snap| {
                        snap.commits
                            .iter()
                            .map(|c| super::commit_ref::CommitRef {
                                repo: repo.clone(),
                                hash: c.hash.clone(),
                                subject: c.subject.clone(),
                                author: c.author.clone(),
                                date: chrono::DateTime::from_timestamp(c.time, 0).map(|d| d.format("%b %d, %Y").to_string()).unwrap_or_default(),
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                let text = super::commit_ref::with_refs("Which of these broke the release workflow?", &refs[..refs.len().min(2)]);
                s.entries.push(Entry::User { id: "u".into(), text, attachments: vec![], at: chrono::Utc::now(), agent_ref: None, prev_ref: None });
                s.entries.push(Entry::Assistant { id: "a".into(), text: "Looking at the history first.".into(), streaming: false });
                let id = s.meta.id;
                this.store.update(cx, |st, cx| {
                    st.sessions.push(s);
                    cx.notify();
                });
                this.open_session(id, window, cx);
                if let Some(chat) = this.chats.get(&id) {
                    let waiting = refs.into_iter().skip(2).collect();
                    chat.update(cx, |c, cx| {
                        c.set_graph_open(true, window, cx);
                        c.dev_commit_refs(waiting, cx);
                    });
                }
            }
            Some("split") | Some("switcher") | Some("detach") => {
                // Three made-up chats, side by side (the switcher: two, and the switcher open).
                let sessions: Vec<SessionState> = [("Fix the flaky upload test", AgentKind::ClaudeCode), ("Add dark mode to the settings page", AgentKind::Copilot), ("Review the release notes", AgentKind::Codex)]
                    .into_iter()
                    .map(|(title, agent)| {
                        let mut m = SessionMeta::new(agent, SessionKind::Chat, PathBuf::from("~/projects/web"), PermissionMode::Ask);
                        m.title = title.into();
                        m.status = SessionStatus::Idle;
                        let mut s = SessionState::new(m);
                        s.entries.push(Entry::Assistant { id: "a".into(), text: format!("Working on “{title}”."), streaming: false });
                        s
                    })
                    .collect();
                let ids: Vec<SessionId> = sessions.iter().map(|s| s.meta.id).collect();
                this.store.update(cx, |s, cx| {
                    s.sessions.extend(sessions);
                    cx.notify();
                });
                this.open_session(ids[0], window, cx);
                if open == Some("switcher") {
                    this.open_switcher(window, cx);
                } else if open == Some("detach") {
                    this.detach(ids[1], window, cx);
                } else {
                    for id in &ids[1..] {
                        this.add_pane(*id, window, cx);
                    }
                }
            }
            // MOTHR_OPEN=agents[:<count>]: the subagent map with made-up agents (more than six repeat them with long names).
            Some(o) if o == "agents" || o.starts_with("agents:") => {
                let (lead, sessions) = super::agent_map::demo_sessions(o.strip_prefix("agents:").and_then(|n| n.parse().ok()));
                this.store.update(cx, |s, cx| {
                    s.sessions.extend(sessions);
                    cx.notify();
                });
                this.open_session(lead, window, cx);
                if let Some(chat) = this.chats.get(&lead) {
                    chat.update(cx, |c, cx| c.set_agents_open(true, window, cx));
                }
            }
            // MOTHR_OPEN=design-demo:<claude|files>:<project>: a design chat on that folder (made in
            // Claude Design with two shared pages, or as Mothr design files), open in its view (for
            // screenshots; MOTHR_DESIGN_LIVE=1 opens the Live view).
            Some(o) if o.starts_with("design-demo:") => {
                let mut parts = o.splitn(3, ':').skip(1);
                let claude = parts.next() == Some("claude");
                let project = std::path::PathBuf::from(parts.next().unwrap_or("."));
                let mut meta = SessionMeta::new(AgentKind::ClaudeCode, SessionKind::Design, project.clone(), PermissionMode::Ask);
                meta.title = "A login card".into();
                meta.status = SessionStatus::Idle;
                meta.design_engine = Some(if claude { DesignEngine::ClaudeDesign } else { DesignEngine::MothrFiles });
                let id = meta.id;
                let mut state = SessionState::new(meta);
                state.entries.push(Entry::User { id: "u1".into(), text: "/design a login card with one button".into(), attachments: vec![], at: chrono::Utc::now(), agent_ref: None, prev_ref: None });
                state.entries.push(Entry::Assistant { id: "a1".into(), text: "The login card is ready. Tell me what to change.".into(), streaming: false });
                if claude {
                    for (n, title) in [("R6HcejchRDsbqQR4ZSXiWd", "Login Card"), ("QKN21svewxgyPb6SYRqWnd", "Login Card, dark")] {
                        let link = mothr_core::ClaudeLink { url: format!("https://claude.ai/artifact/{n}"), title: Some(title.into()) };
                        state.entries.push(mothr_core::link_entry(&link));
                    }
                }
                this.store.update(cx, |s, cx| {
                    s.sessions.push(state);
                    cx.notify();
                });
                this.navigate(Route::Designs, window, cx);
                this.designs.update(cx, |d, cx| d.open_project(project, Some(id), window, cx));
            }
            // MOTHR_OPEN=artifact:<document|slides|html|image>:<path>: a chat whose agent made that
            // file, with the panel open on it (for screenshots).
            Some(o) if o.starts_with("artifact:") => {
                let mut parts = o.splitn(3, ':').skip(1);
                let kind = parts.next().and_then(mothr_core::ArtifactKind::parse).unwrap_or(mothr_core::ArtifactKind::Document);
                let path = std::path::PathBuf::from(parts.next().unwrap_or(""));
                let mut meta = SessionMeta::new(AgentKind::ClaudeCode, SessionKind::Chat, path.parent().map(|p| p.to_path_buf()).unwrap_or_default(), PermissionMode::Ask);
                meta.title = "Write something".into();
                let id = meta.id;
                let mut state = SessionState::new(meta);
                let entry = "art-demo".to_string();
                state.entries.push(Entry::User { id: "u1".into(), text: format!("Write {}", path.display()), attachments: vec![], at: chrono::Utc::now(), agent_ref: None, prev_ref: None });
                state.entries.push(Entry::Assistant { id: "a1".into(), text: "Done. It's open in the panel.".into(), streaming: false });
                // MOTHR_DEV_VERSIONS=<n> gives it n earlier copies, to see the version picker.
                let versions = (1..=std::env::var("MOTHR_DEV_VERSIONS").ok().and_then(|n| n.parse::<usize>().ok()).unwrap_or(0))
                    .map(|n| {
                        let copy = std::env::temp_dir().join(format!("mothr-demo-v{n}-{}", path.file_name().map(|f| f.to_string_lossy().into_owned()).unwrap_or_default()));
                        let _ = std::fs::copy(&path, &copy);
                        ArtifactVersion { at: chrono::Utc::now() - chrono::Duration::minutes(10 * n as i64), file: copy }
                    })
                    .collect();
                state.entries.push(Entry::Artifact { id: entry.clone(), title: "Demo artifact".into(), kind, path, versions, at: chrono::Utc::now(), url: None });
                this.store.update(cx, |s, cx| {
                    s.sessions.push(state);
                    cx.notify();
                });
                this.open_session(id, window, cx);
                if let Some(chat) = this.chats.get(&id) {
                    chat.update(cx, |c, cx| c.open_artifact(id, entry, window, cx));
                }
            }
            Some("latest") => {
                let id = this.store.read(cx).sessions.iter().rev().find(|s| s.meta.parent.is_none()).map(|s| s.meta.id);
                if let Some(id) = id {
                    this.open_session(id, window, cx);
                }
            }
            // MOTHR_OPEN=pr:commit|pr:branch|pr:create|pr:merge: the latest chat with that form open.
            Some(form) if form.starts_with("pr:") => {
                let id = this.store.read(cx).sessions.iter().rev().find(|s| s.meta.parent.is_none()).map(|s| s.meta.id);
                if let Some(id) = id {
                    this.open_session(id, window, cx);
                    super::pr::dev_form(&form[3..], super::host::host(&this.store), id, window, cx);
                }
            }
            _ => {}
        }
    }

    fn new_general_chat(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.route != Route::Home || self.home.read(cx).has_draft(cx) {
            self.stash_home(window, cx);
        }
        self.navigate(Route::Home, window, cx);
        self.home.update(cx, |h, cx| {
            h.set_general(cx);
            h.focus(window, cx);
        });
    }

    /// Show an image in Mothr's viewer (`path` is on this computer). In a chat you can step
    /// through all of its images.
    fn view_image(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        let mut images: Vec<PathBuf> = match self.route {
            Route::Session(id) => {
                let store = self.store.read(cx);
                store.session(id).map(|s| chat_images(&s.entries)).unwrap_or_default()
            }
            _ => vec![],
        };
        let store = self.store.clone();
        let (index, resolve): (usize, mothr_ui::lightbox::Resolve) = match images.iter().position(|p| *p == path) {
            // The chat names them where the hub has them; the viewer shows the copies here.
            Some(i) => (i, Rc::new(move |p, cx| super::host::picture(store.read(cx), p, cx))),
            None => {
                // Not part of the transcript (a composer attachment): show it on its own.
                images = vec![path];
                (0, Rc::new(|p, _| mothr_ui::host::Picture::File(p.to_path_buf())))
            }
        };
        let lightbox = cx.new(|cx| Lightbox::new(images, index, resolve, cx));
        self._subs.push(cx.subscribe_in(&lightbox, window, |this, _, ev: &LightboxEvent, window, cx| match ev {
            LightboxEvent::Close => this.close_image(window, cx),
        }));
        if self.lightbox.is_none() {
            self.lightbox_return = window.focused(cx);
        }
        lightbox.update(cx, |l, cx| l.focus(window, cx));
        self.lightbox = Some(lightbox);
        cx.notify();
    }

    fn close_image(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.lightbox = None;
        if let Some(f) = self.lightbox_return.take() {
            window.focus(&f, cx);
        }
        cx.notify();
    }

    /// Show or hide the terminal of the chat (or new-chat box) on screen.
    fn toggle_terminal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.route {
            Route::Session(id) => {
                if let Some(chat) = self.chats.get(&id).cloned() {
                    chat.update(cx, |c, cx| c.toggle_terminal(window, cx));
                }
            }
            Route::Home => self.home.update(cx, |h, cx| h.toggle_terminal(window, cx)),
            _ => {}
        }
    }

    /// Pick one of the conversations the agents keep on their own and resume it here.
    fn open_resume(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.picker = None;
        let picker = cx.new(|cx| ResumePicker::new(self.store.clone(), window, cx));
        self._subs.push(cx.subscribe_in(&picker, window, |this, _, ev: &ResumeEvent, window, cx| {
            this.resume = None;
            if let ResumeEvent::Picked(chat) = ev {
                let cmd = AppCommand::ResumePast {
                    agent: chat.agent,
                    agent_session_id: chat.id.clone(),
                    project: chat.cwd.clone(),
                    title: Some(chat.title.clone()),
                    workspace: this.store.read(cx).active_workspace_id(),
                };
                if let Some(id) = this.store.update(cx, |s, cx| s.dispatch(cmd, window, cx)) {
                    this.open_session(id, window, cx);
                }
            }
            cx.notify();
        }));
        picker.update(cx, |p, cx| p.focus(window, cx));
        self.resume = Some(picker);
        cx.notify();
    }

    fn open_picker(&mut self, purpose: PickerFor, window: &mut Window, cx: &mut Context<Self>) {
        self.resume = None;
        self.picker_for = purpose;
        let adding = matches!(purpose, PickerFor::AddToDraft | PickerFor::AddToChat(_));
        let picker = cx.new(|cx| {
            let p = ProjectPicker::new(self.store.clone(), window, cx);
            if adding { p.adding(window, cx) } else { p }
        });
        self._subs.push(cx.subscribe_in(&picker, window, |this, _, ev: &PickerEvent, window, cx| {
            match ev {
                PickerEvent::Picked(p) => {
                    let p = p.clone();
                    this.picker = None;
                    match this.picker_for {
                        PickerFor::Chat if this.route == Route::Home => {
                            // Chosen from the new-chat box itself: this draft gets the project.
                            this.home.update(cx, |h, cx| {
                                h.set_project(p, cx);
                                h.focus(window, cx);
                            });
                        }
                        PickerFor::Chat => this.new_chat(Some(p), window, cx),
                        PickerFor::Design => this.new_design(Some(p), window, cx),
                        PickerFor::AddToDraft => this.home.update(cx, |h, cx| {
                            h.add_project(p, cx);
                            h.focus(window, cx);
                        }),
                        PickerFor::AddToChat(id) => {
                            let current = this.store.read(cx).session(id).map(|s| s.meta.extra_projects.clone());
                            if let Some(mut projects) = current {
                                projects.push(p.path);
                                this.store.update(cx, |s, cx| {
                                    s.dispatch(AppCommand::SetExtraProjects { id, projects }, window, cx);
                                });
                            }
                        }
                    }
                }
                PickerEvent::General => {
                    this.picker = None;
                    if matches!(this.picker_for, PickerFor::Chat | PickerFor::Design) {
                        this.new_general_chat(window, cx);
                    }
                    cx.notify();
                }
                PickerEvent::Dismiss => {
                    this.picker = None;
                    cx.notify();
                }
            }
        }));
        picker.update(cx, |p, cx| p.focus(window, cx));
        self.picker = Some(picker);
        cx.notify();
    }

    /// Put the keyboard in what the page is mostly for: a chat's message box, a page's search.
    fn focus_page(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.route {
            Route::Session(id) => {
                if let Some(c) = self.chats.get(&id).cloned() {
                    c.update(cx, |c, cx| c.focus(window, cx));
                }
            }
            Route::Designs => self.designs.update(cx, |d, cx| d.focus(window, cx)),
            Route::Projects => self.projects.update(cx, |p, cx| p.focus(window, cx)),
            Route::Workspaces => self.workspaces.update(cx, |w, cx| w.focus(window, cx)),
            Route::Skills => self.skills.update(cx, |s, cx| s.focus(window, cx)),
            Route::Remote => self.remote_page.update(cx, |r, cx| r.focus(window, cx)),
            _ => self.home.update(cx, |h, cx| h.focus(window, cx)),
        }
    }

    /// Show or hide the sidebar and remember the choice for next launch.
    fn toggle_sidebar(&mut self, cx: &mut Context<Self>) {
        self.sidebar_open = !self.sidebar_open;
        let hub = self.store.read(cx).desktop.clone();
        let mut s = hub.settings();
        s.sidebar_open = self.sidebar_open;
        hub.update_settings(s);
        cx.notify();
    }

    fn toggle_theme(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let dark = tokens::p(cx).dark;
        let pref = if dark { ThemePreference::Light } else { ThemePreference::Dark };
        let hub = self.store.read(cx).desktop.clone();
        let mut s = hub.settings();
        s.theme = pref;
        hub.update_settings(s);
        theme::apply_preference(pref, window, cx);
    }
}

impl Render for Workspace {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // gpui-kit components size in rems; keep them in step with the interface scale.
        let rem = sz(16.);
        if window.rem_size() != rem {
            window.set_rem_size(rem);
        }
        // Another computer's hub sends transcripts for the chats on screen (and their subagents).
        if !self.store.read(cx).hub.is_local() {
            let shown = self.visible_chats();
            let ids: Vec<SessionId> = {
                let store = self.store.read(cx);
                shown.iter().flat_map(|id| std::iter::once(*id).chain(store.children(*id).into_iter().map(|c| c.meta.id))).collect()
            };
            self.store.update(cx, |s, _| s.show_chats(ids));
        }
        // The prompt editor takes the whole window: no sidebar, its own title bar.
        let writing = if self.route == Route::Home { self.home.read(cx).editor() } else { None };
        // A chat's editor takes the window too, over any side panes.
        let chat_writing = self.visible_chats().into_iter().find_map(|id| self.chats.get(&id).filter(|c| c.read(cx).editor().is_some()).cloned());
        let any_writing = writing.is_some() || chat_writing.is_some();
        let main: AnyElement = match self.route {
            Route::Home => match writing.clone() {
                Some(editor) => editor.into_any_element(),
                None => self.home.clone().into_any_element(),
            },
            Route::Session(id) => match chat_writing.as_ref().or(self.chats.get(&id)) {
                Some(c) if chat_writing.is_some() || self.split.is_empty() => c.clone().into_any_element(),
                Some(c) => {
                    let pal = tokens::p(cx);
                    let shares = self.shares();
                    let this = cx.weak_entity();
                    let mut panes = Panes::new("panes", pal.border_strong, move |shares, _, cx| {
                        let shares = shares.map(<[f32]>::to_vec).unwrap_or_default();
                        this.update(cx, |this, cx| {
                            this.pane_shares = shares;
                            cx.notify();
                        })
                        .ok();
                    })
                    .pane(shares[0], sz(360.), c.clone());
                    for (sid, share) in self.split.iter().zip(&shares[1..]) {
                        if let Some(ch) = self.chats.get(sid) {
                            panes = panes.pane(*share, sz(360.), ch.clone());
                        }
                    }
                    panes.into_any_element()
                }
                None => self.home.clone().into_any_element(),
            },
            Route::Designs => self.designs.clone().into_any_element(),
            Route::Projects => self.projects.clone().into_any_element(),
            Route::Workspaces => self.workspaces.clone().into_any_element(),
            Route::Skills => self.skills.clone().into_any_element(),
            Route::Remote => self.remote_page.clone().into_any_element(),
            Route::Settings => match &self.settings_view {
                Some(s) => s.clone().into_any_element(),
                None => div().into_any_element(),
            },
        };
        let theme = cx.theme().clone();
        let route_key: SharedString = match self.route {
            Route::Home => "home".into(),
            Route::Session(id) => id.to_string().into(),
            Route::Designs => "designs".into(),
            Route::Projects => "projects".into(),
            Route::Workspaces => "workspaces".into(),
            Route::Skills => "skills".into(),
            Route::Remote => "remote".into(),
            Route::Settings => "settings".into(),
        };
        let sidebar_right = tokens::appearance().sidebar_side == Side::Right;
        let project_fullscreen = self.route == Route::Projects && self.projects.read(cx).fullscreen(cx);
        // The sidebar is the window's frame: open it's the full panel, collapsed (or while a
        // project is full screen) a rail of the same controls.
        let panel = self.sidebar_open && !project_fullscreen;
        let side_w = if panel { frame::SIDEBAR_W } else { frame::RAIL_W };
        let mut sidebar = (!any_writing).then(|| if panel { self.render_sidebar_panel(sidebar_right, cx) } else { self.render_rail(sidebar_right, cx) });
        // A thin strip across the top only where the window needs one: macOS draws its buttons
        // top-left (over the content when the sidebar is on the right), and a window that draws
        // its own buttons keeps them in the sidebar header, which a rail doesn't have.
        let client_drawn = matches!(window.window_decorations(), Decorations::Client { .. });
        let strip = !any_writing && if cfg!(target_os = "macos") { sidebar_right } else { client_drawn && !panel };

        v_flex()
            .id("workspace")
            .track_focus(&self.focus)
            .size_full()
            .bg(theme.background)
            .text_color(theme.foreground)
            .font_family(theme.font_family.clone())
            .on_action(cx.listener(|this, a: &ViewImage, window, cx| this.view_image(a.path.clone(), window, cx)))
            .on_action(cx.listener(|this, _: &NewChat, window, cx| this.new_chat(None, window, cx)))
            .on_action(cx.listener(|this, _: &NewDesign, window, cx| this.new_design(None, window, cx)))
            .on_action(cx.listener(|this, _: &crate::NewGeneralChat, window, cx| this.new_general_chat(window, cx)))
            .on_action(cx.listener(|this, _: &OpenProjectPalette, window, cx| this.open_picker(PickerFor::Chat, window, cx)))
            .on_action(cx.listener(|this, _: &crate::ResumeChat, window, cx| this.open_resume(window, cx)))
            .on_action(cx.listener(|this, _: &crate::ToggleTerminal, window, cx| this.toggle_terminal(window, cx)))
            .on_action(cx.listener(|this, _: &SplitChat, window, cx| this.open_switcher(window, cx)))
            .on_action(cx.listener(|this, _: &ClosePane, window, cx| {
                if this.visible_chats().len() > 1
                    && let Some(id) = this.focused_chat(window, cx)
                {
                    this.close_pane(id, window, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &DetachChat, window, cx| {
                if let Some(id) = this.focused_chat(window, cx) {
                    this.detach(id, window, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &NextPane, window, cx| this.step_pane(1, window, cx)))
            .on_action(cx.listener(|this, _: &PrevPane, window, cx| this.step_pane(-1, window, cx)))
            .on_action(cx.listener(|this, _: &OpenSettings, window, cx| this.navigate(Route::Settings, window, cx)))
            .on_action(cx.listener(|this, _: &OpenProjects, window, cx| this.open_projects(window, cx)))
            .on_action(cx.listener(|this, _: &OpenWorkspaces, window, cx| this.open_workspaces(window, cx)))
            .on_action(cx.listener(|this, _: &NextWorkspace, window, cx| this.cycle_workspace(1, window, cx)))
            .on_action(cx.listener(|this, _: &PrevWorkspace, window, cx| this.cycle_workspace(-1, window, cx)))
            .on_action(cx.listener(|this, a: &SwitchWorkspace, window, cx| this.jump_to_workspace(a.0, window, cx)))
            .on_action(cx.listener(|this, _: &ToggleSidebar, _, cx| this.toggle_sidebar(cx)))
            .on_action(cx.listener(|this, _: &GoBack, window, cx| this.go_history(NavigationDirection::Back, window, cx)))
            .on_action(cx.listener(|this, _: &GoForward, window, cx| this.go_history(NavigationDirection::Forward, window, cx)))
            // Capture phase, so chats, viewers and inputs can't swallow the side buttons.
            .capture_any_mouse_down(cx.listener(|this, ev: &MouseDownEvent, window, cx| {
                if let MouseButton::Navigate(dir) = ev.button {
                    cx.stop_propagation();
                    this.go_history(dir, window, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &FocusComposer, window, cx| this.focus_page(window, cx)))
            // bottom leaves a strip to hold them and to drag the window by.
            .when(strip, |d| d.child(TitleBar::new()))
            .child(
                h_flex()
                    .flex_1()
                    .min_h_0()
                    .relative()
                    .when(!sidebar_right, |el| el.children(sidebar.take()))
                    .child(
                        div()
                            .id(ElementId::Name(route_key.clone()))
                            .flex_1()
                            .min_w_0()
                            .h_full()
                            // A chat dragged from the sidebar opens beside the one here.
                            .drag_over::<DraggedChat>({
                                let brand = tokens::p(cx).brand;
                                move |style, _, _, _| style.bg(brand.opacity(0.07)).border_2().border_color(brand.opacity(0.55))
                            })
                            .on_drop(cx.listener(|this, d: &DraggedChat, window, cx| this.add_pane(d.id, window, cx)))
                            .child(main)
                            .with_animation(
                                ElementId::Name(format!("route-{route_key}").into()),
                                Animation::new(Duration::from_millis(200)).with_easing(ease_out_quint()),
                                |d, t| d.opacity(0.4 + 0.6 * t),
                            ),
                    )
                    .when(sidebar_right, |el| el.children(sidebar.take()))
                    .when(self.usage_open, |el| {
                        let store = self.store.read(cx);
                        let current = match self.route {
                            Route::Session(id) => store.session(id).map(|s| s.meta.clone()),
                            _ => None,
                        };
                        el.child(
                            div()
                                .id("usage-backdrop")
                                .absolute()
                                .inset_0()
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.usage_open = false;
                                    cx.notify();
                                })),
                        )
                        .child(
                            div()
                                .absolute()
                                // By the limits button at the foot of the sidebar.
                                .bottom(sz(8.))
                                .map(|d| if sidebar_right { d.right(sz(side_w + 8.)) } else { d.left(sz(side_w + 8.)) })
                                .occlude()
                                .child(usage::panel(&super::host::host(&self.store), current.as_ref(), cx)),
                        )
                    })
                    .when_some(self.picker.clone().map(|p| p.into_any_element()).or_else(|| self.resume.clone().map(|r| r.into_any_element())).or_else(|| self.switcher.clone().map(|s| s.into_any_element())), |el, picker| {
                        el.child(
                            div()
                                .id("picker-backdrop")
                                .absolute()
                                .inset_0()
                                .bg(gpui_kit::black().opacity(0.35))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.picker = None;
                                    this.resume = None;
                                    this.switcher = None;
                                    cx.notify();
                                }))
                                .with_animation(
                                    "picker-fade",
                                    Animation::new(Duration::from_millis(140)),
                                    |d, t| d.opacity(t),
                                ),
                        )
                        .child(
                            div()
                                .absolute()
                                .top(sz(64.))
                                .left_0()
                                .right_0()
                                .flex()
                                .justify_center()
                                .child(div().occlude().child(picker)),
                        )
                    })
                    .when_some(self.lightbox.clone(), |el, lightbox| el.child(div().absolute().inset_0().child(lightbox))),
            )
    }
}

/// Every image in a transcript, in order: attachments on your messages and images the agent showed.
fn chat_images(entries: &[Entry]) -> Vec<PathBuf> {
    let mut out = vec![];
    for e in entries {
        match e {
            Entry::User { attachments, .. } => out.extend(attachments.iter().filter(|a| mothr_ui::message::is_image(&a.path)).map(|a| a.path.clone())),
            Entry::Image { path, .. } => out.push(path.clone()),
            _ => {}
        }
    }
    out
}

impl History {
    /// Note the place we're at; a new place pushes the old one and drops the forward steps.
    fn arrive(&mut self, place: Place) {
        match self.here.replace(place.clone()) {
            Some(prev) if prev != place => {
                self.back.push(prev);
                self.forward.clear();
            }
            _ => {}
        }
    }

    /// Drop a place that no longer exists (a deleted chat).
    fn forget(&mut self, place: &Place) {
        for stack in [&mut self.back, &mut self.forward] {
            stack.retain(|p| p != place);
            stack.dedup();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{History, Place};

    #[test]
    fn history_records_new_places_and_drops_forward_steps() {
        let mut h = History { here: Some(Place::Home), ..Default::default() };
        h.arrive(Place::Home);
        assert!(h.back.is_empty(), "staying put isn't a step");
        h.arrive(Place::Settings(None));
        h.arrive(Place::Projects(None));
        assert_eq!(h.back, vec![Place::Home, Place::Settings(None)]);
        h.forward.push(Place::Designs(None));
        h.arrive(Place::Home);
        assert!(h.forward.is_empty(), "a new place drops the forward steps");
        assert_eq!(h.back, vec![Place::Home, Place::Settings(None), Place::Projects(None)]);
    }

    #[test]
    fn forgetting_a_place_collapses_repeats() {
        let mut h = History { back: vec![Place::Home, Place::Settings(None), Place::Home], ..Default::default() };
        h.forget(&Place::Settings(None));
        assert_eq!(h.back, vec![Place::Home]);
    }
}
