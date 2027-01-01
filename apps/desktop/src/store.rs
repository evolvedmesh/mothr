//! UI-side mirror of the hub, kept in sync from what the background hub sends.

use gpui_kit::*;
use mothr_client::local::{Feed, HubClient, Link, Page, REJECTED};
use mothr_client::pages::Pages;
use mothr_core::*;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::mpsc::UnboundedReceiver;

/// A chat's files are read again this long after the last thing that may have changed them.
const FILES_AFTER: Duration = Duration::from_millis(400);

pub struct Store {
    /// The hub whose chats these are: this computer's, or another's.
    pub hub: Arc<HubClient>,
    /// This computer's hub, which keeps the desktop's own settings (theme, size, updates) whatever
    /// computer is on screen.
    pub desktop: Arc<HubClient>,
    /// What this computer is called in the switcher.
    pub computer_name: String,
    /// Which transcripts are held, for a hub that sends chats as outlines.
    pages: Pages,
    pub sessions: Vec<SessionState>,
    pub agents: Vec<AgentInstall>,
    pub agents_scanned: bool,
    /// Per agent and account (None: its main one).
    pub usage: BTreeMap<(Provider, Option<AccountId>), ProviderUsage>,
    /// The accounts of the agents that can have several, each agent's main one first.
    pub accounts: Vec<AgentAccount>,
    pub pinned: Vec<ProjectRef>,
    pub recent: Vec<ProjectRef>,
    pub project_count: Option<usize>,
    /// Hub's cached model lists per agent.
    pub agent_models: BTreeMap<AgentKind, Vec<ModelInfo>>,
    /// Hub's remembered slash commands per agent (its own, not Mothr's skills).
    pub agent_commands: BTreeMap<AgentKind, Vec<CommandInfo>>,
    /// In order; never empty once the hub has started.
    pub workspaces: Vec<Workspace>,
    /// The workspace on screen.
    pub active_workspace: Option<WorkspaceId>,
    /// Mothr's skill library.
    pub skills: Vec<Skill>,
    /// Skill installs running now.
    pub skills_installing: Vec<SkillSource>,
    /// `gh` state, the workflow runs of the repos Mothr watches, and a sign-in in progress.
    pub github: GithubSnapshot,
    /// What happened outside the chats lately, oldest first.
    pub alerts: Vec<Alert>,
    /// Unsent new chats, most recently edited first (kept by the hub, shared with remote views).
    pub drafts: Vec<Draft>,
    /// What the hub knows of each chat's checkout and pull request (for the chats it was asked about).
    pub pull_requests: BTreeMap<SessionId, PrStatus>,
    /// The files with a public link, and whether the links can be opened.
    pub shares: Shares,
    /// The files each chat made, as last read, for the chats that were asked about.
    files: HashMap<SessionId, Vec<ChatFile>>,
    reading_files: HashMap<SessionId, Task<()>>,
    /// Limit windows we already warned about (provider, account, label, level).
    warned: HashSet<(Provider, Option<AccountId>, String, UsageLevel)>,
    _task: Task<()>,
}

#[derive(Debug, Clone)]
pub enum StoreEvent {
    Session(SessionId, SessionEvent),
    #[allow(dead_code)]
    Created(SessionId),
    Removed(SessionId),
    Changed,
    Toast(NoticeLevel, String),
    /// The link to the hub dropped or came back.
    Link(LinkState),
    /// A draft was saved (here or by a remote view).
    Draft(Draft),
    /// A draft was sent or deleted.
    DraftRemoved(DraftId),
    /// The hub drafted a commit message or pull request text for a chat.
    PrDraft { id: SessionId, what: PrDraftKind, title: String, body: String, generated: bool, error: Option<String> },
    /// The drafts were reloaded wholesale (after falling behind).
    Drafts,
}

#[derive(Debug, Clone)]
pub enum LinkState {
    Lost(String),
    /// The other computer no longer takes this link's token.
    Rejected,
    Back,
}

impl EventEmitter<StoreEvent> for Store {}

impl Store {
    /// `snap` is the first snapshot of `feed`, which carries what follows.
    pub fn new(hub: Arc<HubClient>, desktop: Arc<HubClient>, computer_name: String, snap: HubSnapshot, on_demand: bool, mut feed: UnboundedReceiver<Feed>, cx: &mut Context<Self>) -> Self {
        let task = cx.spawn(async move |this, cx| {
            while let Some(item) = feed.recv().await {
                let alive = match item {
                    Feed::Event(event) => this.update(cx, |s, cx| s.on_event(*event, cx)),
                    // The hub says to start over (we fell behind, or it came back).
                    Feed::Snapshot(snap, on_demand) => this.update(cx, |s, cx| s.resync(*snap, on_demand, cx)),
                    Feed::Transcript(page) => this.update(cx, |s, cx| s.on_page(*page, cx)),
                    Feed::Link(link) => this.update(cx, |s, cx| s.on_link(link, cx)),
                };
                if alive.is_err() {
                    break;
                }
            }
        });
        let mut store = Self {
            hub,
            desktop,
            computer_name,
            pages: Pages::default(),
            sessions: vec![],
            agents: vec![],
            agents_scanned: false,
            usage: BTreeMap::new(),
            accounts: vec![],
            pinned: vec![],
            recent: vec![],
            project_count: None,
            warned: HashSet::new(),
            agent_models: BTreeMap::new(),
            agent_commands: BTreeMap::new(),
            workspaces: vec![],
            active_workspace: None,
            skills: vec![],
            skills_installing: vec![],
            github: GithubSnapshot::default(),
            alerts: vec![],
            drafts: vec![],
            pull_requests: BTreeMap::new(),
            shares: Shares::default(),
            files: HashMap::new(),
            reading_files: HashMap::new(),
            _task: task,
        };
        store.apply_snapshot(snap);
        store.pages.snapshot(on_demand, vec![]);
        let n = store.hub.info().project_count;
        if n > 0 {
            store.project_count = Some(n);
        }
        store
    }

    fn apply_snapshot(&mut self, snap: HubSnapshot) {
        self.sessions = snap.sessions;
        if !snap.agents.is_empty() {
            self.agents = snap.agents;
            self.agents_scanned = true;
        }
        self.usage = snap.usage.into_iter().map(|u| ((u.provider, u.account.clone()), u)).collect();
        self.accounts = snap.accounts;
        self.pinned = snap.pinned_projects;
        self.recent = snap.recent_projects;
        self.agent_models = snap.agent_models;
        self.agent_commands = snap.agent_commands;
        self.workspaces = snap.workspaces;
        self.active_workspace = snap.active_workspace;
        self.skills = snap.skills;
        self.skills_installing = snap.skills_installing;
        self.github = snap.github;
        self.alerts = snap.alerts;
        self.drafts = snap.drafts;
        self.pull_requests = snap.pull_requests.into_iter().map(|p| (p.chat, p)).collect();
        self.shares = snap.shares;
    }

    fn resync(&mut self, snap: HubSnapshot, on_demand: bool, cx: &mut Context<Self>) {
        // The chats on screen stay readable while their transcripts are fetched again.
        let taken = self.pages.open_ids().iter().filter_map(|id| self.sessions.iter().position(|s| s.meta.id == *id)).collect::<Vec<_>>();
        let taken = taken.into_iter().rev().map(|i| self.sessions.remove(i)).collect();
        self.apply_snapshot(snap);
        self.pages.snapshot(on_demand, taken);
        self.ask_for_pages();
        for id in self.files.keys().copied().collect::<Vec<_>>() {
            self.load_files(id, cx);
        }
        cx.emit(StoreEvent::Changed);
        cx.emit(StoreEvent::Drafts);
        cx.notify();
    }

    fn on_link(&mut self, link: Link, cx: &mut Context<Self>) {
        match link {
            Link::Lost(why) => {
                tracing::warn!("lost the background hub: {why}");
                self.pages.disconnected();
                cx.emit(StoreEvent::Link(LinkState::Lost(why)));
                cx.emit(StoreEvent::Toast(NoticeLevel::Warning, if self.hub.is_local() { "Lost the background hub. Reconnecting…".into() } else { "Lost the connection. Reconnecting…".into() }));
            }
            Link::Rejected => {
                tracing::warn!("the hub doesn't accept the token anymore");
                self.pages.disconnected();
                cx.emit(StoreEvent::Link(LinkState::Rejected));
                cx.emit(StoreEvent::Toast(NoticeLevel::Warning, REJECTED.into()));
            }
            Link::Back => {
                cx.emit(StoreEvent::Link(LinkState::Back));
                cx.emit(StoreEvent::Toast(NoticeLevel::Info, if self.hub.is_local() { "Reconnected to the background hub".into() } else { "Reconnected".into() }));
            }
        }
    }

    fn on_event(&mut self, event: HubEvent, cx: &mut Context<Self>) {
        match event {
            // The desktop reads the settings from the hub link when it draws, which has them already.
            HubEvent::NewChatModes { .. } | HubEvent::Settings { .. } => {}
            HubEvent::SessionCreated { state } => {
                let id = state.meta.id;
                self.pages.forget(id);
                self.sessions.retain(|s| s.meta.id != id);
                self.sessions.push(*state);
                cx.emit(StoreEvent::Created(id));
            }
            HubEvent::Session { id, event } => {
                if let Some(s) = self.sessions.iter_mut().find(|s| s.meta.id == id) {
                    self.pages.apply(s, &event);
                    // An older page the event cut into is fetched again.
                    if !self.pages.has_transcript(id) {
                        self.ask_for_pages();
                    }
                }
                // A subagent's files are in its parent's list.
                let top = self.sessions.iter().find(|s| s.meta.id == id).and_then(|s| s.meta.parent).unwrap_or(id);
                if event.may_change_files() && self.files.contains_key(&top) {
                    self.load_files(top, cx);
                }
                cx.emit(StoreEvent::Session(id, event));
            }
            HubEvent::SessionMeta { meta } => {
                if let Some(s) = self.sessions.iter_mut().find(|s| s.meta.id == meta.id) {
                    s.meta = meta;
                } else if !meta.archived {
                    // Un-archived: pull the full state.
                    if let Some(s) = self.hub_session(meta.id) {
                        self.pages.forget(meta.id);
                        self.sessions.push(if self.pages.on_demand() { s.outline() } else { s });
                    }
                }
                self.sessions.retain(|s| !s.meta.archived);
                cx.emit(StoreEvent::Changed);
            }
            HubEvent::SessionRemoved { id } => {
                self.pages.forget(id);
                self.sessions.retain(|s| s.meta.id != id);
                self.files.remove(&id);
                self.reading_files.remove(&id);
                cx.emit(StoreEvent::Removed(id));
            }
            HubEvent::Usage { usage } => {
                let warn_at = self.hub.settings().warn_threshold;
                for w in &usage.windows {
                    let level = w.level();
                    if w.used_fraction >= warn_at && self.warned.insert((usage.provider, usage.account.clone(), w.label.clone(), level)) {
                        let reset = w.resets_at.map(|r| format!(" — resets {}", format_reset(r))).unwrap_or_default();
                        cx.emit(StoreEvent::Toast(
                            if level >= UsageLevel::Critical { NoticeLevel::Error } else { NoticeLevel::Warning },
                            format!(
                                "{} {} limit at {:.0}%{}",
                                self.usage_name(&usage),
                                w.label,
                                w.used_fraction * 100.0,
                                reset
                            ),
                        ));
                    }
                }
                self.usage.insert((usage.provider, usage.account.clone()), usage);
            }
            HubEvent::Accounts { accounts } => {
                self.usage.retain(|(p, account), _| account.is_none() || find_account(&accounts, p.agent(), account.as_deref()).is_some());
                self.accounts = accounts;
                cx.emit(StoreEvent::Changed);
            }
            HubEvent::Agents { agents } => {
                self.agents = agents;
                self.agents_scanned = true;
            }
            HubEvent::AgentModels { agent, models } => {
                self.agent_models.insert(agent, models);
                cx.emit(StoreEvent::Changed);
                cx.notify();
            }
            HubEvent::AgentCommands { agent, commands } => {
                self.agent_commands.insert(agent, commands);
                cx.emit(StoreEvent::Changed);
                cx.notify();
            }
            HubEvent::Projects { pinned, recent } => {
                self.pinned = pinned;
                self.recent = recent;
            }
            HubEvent::ProjectsIndexed { count } => self.project_count = Some(count),
            HubEvent::Toast { level, text } => cx.emit(StoreEvent::Toast(level, text)),
            HubEvent::Workspaces { workspaces, active } => {
                self.workspaces = workspaces;
                self.active_workspace = active;
                cx.emit(StoreEvent::Changed);
            }
            HubEvent::Skills { skills, installing } => {
                self.skills = skills;
                self.skills_installing = installing;
                cx.emit(StoreEvent::Changed);
            }
            HubEvent::GithubStatus { status } => {
                if !status.is_ready() {
                    for r in &mut self.github.repos {
                        r.runs.clear();
                        r.error = None;
                    }
                }
                self.github.status = status;
                cx.emit(StoreEvent::Changed);
            }
            HubEvent::Github { repo } => {
                match self.github.repos.iter_mut().find(|r| r.project == repo.project) {
                    Some(r) => *r = repo,
                    None => self.github.repos.push(repo),
                }
                cx.emit(StoreEvent::Changed);
            }
            HubEvent::Alert { alert } => {
                keep_alert(&mut self.alerts, alert);
            }
            HubEvent::AlertsSeen { ids } => {
                see_alerts(&mut self.alerts, &ids);
            }
            // That is for the other devices.
            HubEvent::Desk { .. } => {}
            HubEvent::GithubAuth { flow } => self.github.auth = flow,
            HubEvent::PrStatus { status } => {
                self.pull_requests.insert(status.chat, status);
                cx.emit(StoreEvent::Changed);
            }
            HubEvent::Shares { shares } => {
                self.shares = shares;
                cx.emit(StoreEvent::Changed);
            }
            HubEvent::PrDraft { id, what, title, body, generated, error } => cx.emit(StoreEvent::PrDraft { id, what, title, body, generated, error }),
            HubEvent::Draft { draft } => {
                self.drafts.retain(|d| d.id != draft.id);
                self.drafts.insert(0, draft.clone());
                cx.emit(StoreEvent::Draft(draft));
            }
            HubEvent::DraftRemoved { id } => {
                self.drafts.retain(|d| d.id != id);
                cx.emit(StoreEvent::DraftRemoved(id));
            }
            // Terminal views follow their shell's raw bytes; these are for remote clients.
            // Don't re-render the whole app for every burst of shell output.
            HubEvent::Terminal { .. } | HubEvent::TerminalClosed { .. } => return,
        }
        cx.notify();
    }

    /// What the chats want from the user.
    pub fn attention(&self) -> Vec<Attention> {
        self.sessions.iter().flat_map(|s| s.attention()).collect()
    }

    /// Everything there is to notify about ([`crate::alerts`]).
    pub fn news(&self) -> Vec<News> {
        self.attention().iter().map(News::from).chain(self.alerts.iter().filter(|a| !a.seen).map(News::from)).collect()
    }

    /// A page of a chat's transcript arrived.
    fn on_page(&mut self, page: Page, cx: &mut Context<Self>) {
        let Some(s) = self.sessions.iter_mut().find(|s| s.meta.id == page.session_id) else { return };
        if self.pages.transcript(s, page.state, page.entries, page.unloaded) {
            cx.notify();
        }
    }

    /// These chats are on screen: their transcripts are the ones to hold. A hub on this computer
    /// sends every transcript at once, so this only matters for another computer's.
    pub fn show_chats(&mut self, ids: Vec<SessionId>) {
        if self.pages.open_ids() != ids {
            self.pages.set_open(ids);
        }
        self.ask_for_pages();
    }

    fn ask_for_pages(&mut self) {
        if !self.pages.on_demand() {
            return;
        }
        let sessions = &self.sessions;
        for want in self.pages.next_requests(|id| sessions.iter().any(|s| s.meta.id == id)) {
            self.hub.request_transcript(want.session_id, want.before);
        }
    }

    /// The files a chat and its subagents made, once [`Self::load_files`] has read them.
    pub fn chat_files(&self, id: SessionId) -> Option<&[ChatFile]> {
        self.files.get(&id).map(Vec::as_slice)
    }

    /// One file of a chat, whichever chat's list has it.
    pub fn chat_file(&self, id: SessionId, entry: &str) -> Option<ChatFile> {
        let listed = || self.files.values().flatten().find(|f| f.session == id && f.entry == entry).cloned();
        self.session(id).and_then(|s| s.file(entry)).or_else(listed)
    }

    /// Read a chat's files, and from then on whenever it may have changed them. More to read in
    /// the meantime starts the wait again.
    pub fn load_files(&mut self, id: SessionId, cx: &mut Context<Self>) {
        let hub = self.hub.clone();
        // Kept by an older hub, or a chat only this window has (a developer hook): what is here.
        let held: Vec<ChatFile> = self.session(id).into_iter().chain(self.children(id)).flat_map(SessionState::files).collect();
        let first = !self.files.contains_key(&id);
        let task = cx.spawn(async move |this, cx| {
            if !first {
                cx.background_executor().timer(FILES_AFTER).await;
            }
            let files = cx
                .background_executor()
                .spawn(async move { hub.chat_files(id).unwrap_or_else(|_| if hub.is_local() { look_at_files(held) } else { held }) })
                .await;
            let _ = this.update(cx, |s, cx| {
                if s.files.get(&id) != Some(&files) {
                    s.files.insert(id, files);
                    cx.emit(StoreEvent::Changed);
                    cx.notify();
                }
            });
        });
        self.reading_files.insert(id, task);
    }

    /// The chat's transcript (or what of it is held) is still on its way.
    pub fn loading(&self, id: SessionId) -> bool {
        self.pages.on_demand() && !self.pages.has_transcript(id) && self.pages.previous(id).is_none()
    }

    /// Whether the chat has older entries that haven't been fetched.
    pub fn has_earlier(&self, id: SessionId) -> bool {
        self.pages.has_earlier(id)
    }

    /// Fetch the page above what's held of a chat, if there is one.
    pub fn load_earlier(&mut self, id: SessionId) {
        let first = self.session(id).and_then(|s| s.entries.first()).map(|e| e.id().to_string());
        if let Some(want) = self.pages.earlier_request(id, first) {
            self.hub.request_transcript(want.session_id, want.before);
        }
    }

    /// Whether an older page of the chat is on its way.
    pub fn loading_earlier(&self, id: SessionId) -> bool {
        self.pages.paging(id)
    }

    fn hub_session(&self, id: SessionId) -> Option<SessionState> {
        self.hub.session(id)
    }

    /// The chat as the screen shows it: what is held, or what was held before a reconnect while
    /// its transcript comes back.
    pub fn session(&self, id: SessionId) -> Option<&SessionState> {
        let held = self.sessions.iter().find(|s| s.meta.id == id)?;
        if self.pages.has_transcript(id) { Some(held) } else { Some(self.pages.previous(id).unwrap_or(held)) }
    }

    /// The workspace on screen (the first one until the hub says otherwise).
    pub fn active_workspace(&self) -> Option<&Workspace> {
        self.active_workspace.and_then(|id| self.workspace(id)).or(self.workspaces.first())
    }

    pub fn active_workspace_id(&self) -> Option<WorkspaceId> {
        self.active_workspace().map(|w| w.id)
    }

    pub fn workspace(&self, id: WorkspaceId) -> Option<&Workspace> {
        self.workspaces.iter().find(|w| w.id == id)
    }

    /// The workspace a chat belongs to; one Mothr doesn't know (yet) counts as the first.
    pub fn workspace_of(&self, meta: &SessionMeta) -> Option<WorkspaceId> {
        meta.workspace.filter(|w| self.workspace(*w).is_some()).or_else(|| self.workspaces.first().map(|w| w.id))
    }

    /// Top-level chats (not designs, not subagents) of a workspace, most recent first.
    pub fn workspace_chats(&self, id: WorkspaceId) -> Vec<&SessionState> {
        let mut out: Vec<&SessionState> = self
            .sessions
            .iter()
            .filter(|s| s.meta.parent.is_none() && s.meta.kind != SessionKind::Design && self.workspace_of(&s.meta) == Some(id))
            .collect();
        out.sort_by_key(|s| std::cmp::Reverse(s.meta.updated_at));
        out
    }

    /// Subagent sessions spawned by an orchestrator chat, oldest first.
    pub fn children(&self, id: SessionId) -> Vec<&SessionState> {
        self.sessions.iter().filter(|s| s.meta.parent == Some(id)).collect()
    }

    /// (running, total, needing input) subagents of a chat.
    pub fn subagent_counts(&self, id: SessionId) -> (usize, usize, usize) {
        let kids = self.children(id);
        let running = kids.iter().filter(|s| s.meta.status.is_live()).count();
        let needs = kids.iter().filter(|s| s.meta.status == SessionStatus::NeedsInput).count();
        (running, kids.len(), needs)
    }

    /// Models an agent offers on `account` (None: its main one): the account's own list, else
    /// its most recent chat that listed any, else the hub's cache (startup probe / earlier
    /// runs), so the picker works before the first chat.
    pub fn known_models(&self, agent: AgentKind, account: Option<&str>) -> Vec<ModelInfo> {
        find_account(&self.accounts, agent, account)
            .map(|a| a.models.clone())
            .filter(|m| !m.is_empty())
            .or_else(|| self.sessions.iter().rev().find(|s| s.meta.agent == agent && s.meta.account.as_deref() == account && !s.models.is_empty()).map(|s| s.models.clone()))
            .or_else(|| self.agent_models.get(&agent).cloned())
            .unwrap_or_default()
    }

    /// The account a new chat of `agent` runs on: the one picked for it, else the workspace's
    /// (None: the main one).
    pub fn account_for_new(&self, agent: AgentKind, picked: Option<&AccountId>) -> Option<AccountId> {
        let known = |id: &AccountId| find_account(&self.accounts, agent, Some(id));
        picked.and_then(known).or_else(|| known(self.active_workspace()?.account.as_ref()?))?.key()
    }

    /// What to call the account a chat runs on; None while the agent has only one.
    pub fn account_label(&self, meta: &SessionMeta) -> Option<String> {
        account_label(&self.accounts, meta.agent, meta.account.as_deref())
    }

    /// The accounts a chat can be on, when there is another than its own.
    pub fn accounts_of(&self, meta: &SessionMeta) -> Vec<AgentAccount> {
        if meta.parent.is_some() || self.account_label(meta).is_none() {
            return vec![];
        }
        self.accounts.iter().filter(|a| a.agent == meta.agent).cloned().collect()
    }

    /// Whose limits these are: "Claude", or "Claude · Work" with several accounts.
    pub fn usage_name(&self, u: &ProviderUsage) -> String {
        match account_label(&self.accounts, u.provider.agent(), u.account.as_deref()) {
            Some(account) => format!("{} · {account}", u.provider.display_name()),
            None => u.provider.display_name().into(),
        }
    }

    /// Slash commands of an agent, with the skill library's: from its most recent chat that
    /// reported any, else what the hub remembers (learned from earlier runs and a startup
    /// probe), so a new chat's `/` menu has them before the agent has run.
    pub fn known_commands(&self, agent: AgentKind) -> Vec<CommandInfo> {
        let own = self
            .sessions
            .iter()
            .rev()
            .find(|s| s.meta.agent == agent && s.commands.iter().any(|c| !c.skill))
            .map(|s| s.commands.iter().filter(|c| !c.skill).cloned().collect())
            .or_else(|| self.agent_commands.get(&agent).cloned())
            .unwrap_or_default();
        merge_skill_commands(&own, &self.skills)
    }

    /// Whether `source` is being installed right now.
    pub fn installing(&self, source: &SkillSource) -> bool {
        self.skills_installing.contains(source)
    }

    /// Persist the agent/model the user just chose, if "remember" is on.
    pub fn record_selection(&self, agent: AgentKind, model: Option<&str>) {
        let mut s = self.hub.settings();
        if s.record_selection(agent, model) {
            self.hub.update_settings(s);
        }
    }

    /// Persist the model the user just chose (`None` = the agent's default), if "remember" is on.
    pub fn record_model(&self, agent: AgentKind, model: Option<&str>) {
        let mut s = self.hub.settings();
        if s.record_model(agent, model) {
            self.hub.update_settings(s);
        }
    }

    /// Persist the reasoning / context choice for `agent` (`None` = the agent's default).
    pub fn record_options(&self, agent: AgentKind, effort: Option<&str>, context: Option<&str>) {
        let mut s = self.hub.settings();
        if s.record_options(agent, effort, context) {
            self.hub.update_settings(s);
        }
    }

    pub fn available_agents(&self) -> Vec<AgentKind> {
        self.agents.iter().filter(|a| a.available()).map(|a| a.kind).collect()
    }

    /// Send a command to the hub; surface failures as a notification.
    pub fn dispatch(&self, command: AppCommand, window: &mut Window, cx: &mut App) -> Option<SessionId> {
        match self.hub.dispatch(command) {
            Ok(id) => id,
            Err(e) => {
                use gpui_kit::component::WindowExt as _;
                window.push_notification(gpui_kit::component::notification::Notification::error(e.to_string()), cx);
                None
            }
        }
    }
}
