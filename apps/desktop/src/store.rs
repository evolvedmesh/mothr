//! UI-side mirror of the hub, kept in sync from what the background hub sends.

use gpui_kit::*;
use mothr_client::local::{Feed, HubClient, Link};
use mothr_core::*;
use std::collections::{BTreeMap, HashSet};
use std::sync::Arc;
use tokio::sync::mpsc::UnboundedReceiver;

pub struct Store {
    pub hub: Arc<HubClient>,
    pub sessions: Vec<SessionState>,
    pub agents: Vec<AgentInstall>,
    pub agents_scanned: bool,
    pub usage: BTreeMap<Provider, ProviderUsage>,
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
    /// Unsent new chats, most recently edited first (kept by the hub, shared with remote views).
    pub drafts: Vec<Draft>,
    /// What the hub knows of each chat's checkout and pull request (for the chats it was asked about).
    pub pull_requests: BTreeMap<SessionId, PrStatus>,
    /// Limit windows we already warned about (provider, label, level).
    warned: HashSet<(Provider, String, UsageLevel)>,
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
    /// A draft was saved (here or by a remote view).
    Draft(Draft),
    /// A draft was sent or deleted.
    DraftRemoved(DraftId),
    /// The hub drafted a commit message or pull request text for a chat.
    PrDraft { id: SessionId, what: PrDraftKind, title: String, body: String, generated: bool, error: Option<String> },
    /// The drafts were reloaded wholesale (after falling behind).
    Drafts,
}

impl EventEmitter<StoreEvent> for Store {}

impl Store {
    /// `snap` is the first snapshot of `feed`, which carries what follows.
    pub fn new(hub: Arc<HubClient>, snap: HubSnapshot, mut feed: UnboundedReceiver<Feed>, cx: &mut Context<Self>) -> Self {
        let task = cx.spawn(async move |this, cx| {
            while let Some(item) = feed.recv().await {
                let alive = match item {
                    Feed::Event(event) => this.update(cx, |s, cx| s.on_event(*event, cx)),
                    // The hub says to start over (we fell behind, or it came back).
                    Feed::Snapshot(snap) => this.update(cx, |s, cx| s.resync(*snap, cx)),
                    Feed::Link(link) => this.update(cx, |s, cx| s.on_link(link, cx)),
                };
                if alive.is_err() {
                    break;
                }
            }
        });
        let mut store = Self {
            hub,
            sessions: vec![],
            agents: vec![],
            agents_scanned: false,
            usage: BTreeMap::new(),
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
            drafts: vec![],
            pull_requests: BTreeMap::new(),
            _task: task,
        };
        store.apply_snapshot(snap);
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
        self.usage = snap.usage.into_iter().map(|u| (u.provider, u)).collect();
        self.pinned = snap.pinned_projects;
        self.recent = snap.recent_projects;
        self.agent_models = snap.agent_models;
        self.agent_commands = snap.agent_commands;
        self.workspaces = snap.workspaces;
        self.active_workspace = snap.active_workspace;
        self.skills = snap.skills;
        self.skills_installing = snap.skills_installing;
        self.github = snap.github;
        self.drafts = snap.drafts;
        self.pull_requests = snap.pull_requests.into_iter().map(|p| (p.chat, p)).collect();
    }

    fn resync(&mut self, snap: HubSnapshot, cx: &mut Context<Self>) {
        self.apply_snapshot(snap);
        cx.emit(StoreEvent::Changed);
        cx.emit(StoreEvent::Drafts);
        cx.notify();
    }

    fn on_link(&mut self, link: Link, cx: &mut Context<Self>) {
        match link {
            Link::Lost(why) => {
                tracing::warn!("lost the background hub: {why}");
                cx.emit(StoreEvent::Toast(NoticeLevel::Warning, "Lost the background hub. Reconnecting…".into()));
            }
            Link::Back => cx.emit(StoreEvent::Toast(NoticeLevel::Info, "Reconnected to the background hub".into())),
        }
    }

    fn on_event(&mut self, event: HubEvent, cx: &mut Context<Self>) {
        match event {
            // The desktop reads the settings from the hub link when it draws, which has them already.
            HubEvent::NewChatModes { .. } | HubEvent::Settings { .. } => {}
            HubEvent::SessionCreated { state } => {
                let id = state.meta.id;
                self.sessions.retain(|s| s.meta.id != id);
                self.sessions.push(*state);
                cx.emit(StoreEvent::Created(id));
            }
            HubEvent::Session { id, event } => {
                if let Some(s) = self.sessions.iter_mut().find(|s| s.meta.id == id) {
                    s.apply(&event);
                }
                cx.emit(StoreEvent::Session(id, event));
            }
            HubEvent::SessionMeta { meta } => {
                if let Some(s) = self.sessions.iter_mut().find(|s| s.meta.id == meta.id) {
                    s.meta = meta;
                } else if !meta.archived {
                    // Un-archived: pull the full state.
                    if let Some(s) = self.hub_session(meta.id) {
                        self.sessions.push(s);
                    }
                }
                self.sessions.retain(|s| !s.meta.archived);
                cx.emit(StoreEvent::Changed);
            }
            HubEvent::SessionRemoved { id } => {
                self.sessions.retain(|s| s.meta.id != id);
                cx.emit(StoreEvent::Removed(id));
            }
            HubEvent::Usage { usage } => {
                let warn_at = self.hub.settings().warn_threshold;
                for w in &usage.windows {
                    let level = w.level();
                    if w.used_fraction >= warn_at && self.warned.insert((usage.provider, w.label.clone(), level)) {
                        let reset = w.resets_at.map(|r| format!(" — resets {}", format_reset(r))).unwrap_or_default();
                        cx.emit(StoreEvent::Toast(
                            if level >= UsageLevel::Critical { NoticeLevel::Error } else { NoticeLevel::Warning },
                            format!(
                                "{} {} limit at {:.0}%{}",
                                usage.provider.display_name(),
                                w.label,
                                w.used_fraction * 100.0,
                                reset
                            ),
                        ));
                    }
                }
                self.usage.insert(usage.provider, usage);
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
            HubEvent::GithubAuth { flow } => self.github.auth = flow,
            HubEvent::PrStatus { status } => {
                self.pull_requests.insert(status.chat, status);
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

    fn hub_session(&self, id: SessionId) -> Option<SessionState> {
        self.hub.session(id)
    }

    pub fn session(&self, id: SessionId) -> Option<&SessionState> {
        self.sessions.iter().find(|s| s.meta.id == id)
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

    /// Models an agent offers: from its most recent chat that listed any, else the hub's
    /// cache (startup probe / earlier runs), so the picker works before the first chat.
    pub fn known_models(&self, agent: AgentKind) -> Vec<ModelInfo> {
        self.sessions
            .iter()
            .rev()
            .find(|s| s.meta.agent == agent && !s.models.is_empty())
            .map(|s| s.models.clone())
            .or_else(|| self.agent_models.get(&agent).cloned())
            .unwrap_or_default()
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

    /// The workflow runs of the repo at `project`, if Mothr watches it.
    pub fn github_repo(&self, project: &std::path::Path) -> Option<&RepoRuns> {
        self.github.repos.iter().find(|r| r.project == project)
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
