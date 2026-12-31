//! Client-side state: the hub's snapshot kept current by applying the same events through the
//! same reducer ([`SessionState::apply`]) every other view uses, and what the app's screens ask
//! of it: the chat list, a chat's transcript, what an agent offers, what needs the user.

use crate::changes::{Change, SessionChange};
use crate::pages::Pages;
use chrono::{DateTime, Local, Utc};
use mothr_core::{
    AccountId, AgentAccount, AgentInstall, AgentKind, ChoiceInfo, CommandInfo, Draft, Entry, GithubSnapshot, HubEvent, HubSnapshot, ModelInfo, NoticeLevel, PermissionMode, PrDraftKind, PrStatus, ProjectRef,
    ProviderUsage, SessionId, SessionMeta, SessionState, SessionStatus, Shares, Skill, SkillSource, TerminalScreen, Unloaded, Workspace, WorkspaceId,
};
use serde::Deserialize;
use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

/// Messages the remote server pushes over the WebSocket.
#[derive(Debug, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ServerMsg {
    Snapshot {
        data: Box<HubSnapshot>,
        /// The desktop's name; older desktops don't send one.
        #[serde(default)]
        computer: Option<String>,
        /// The chats are outlines, and transcripts come when asked for. Older desktops send
        /// everything here.
        #[serde(default)]
        on_demand: bool,
    },
    Event { data: Box<HubEvent> },
    /// A page of a chat's transcript. The newest carries the chat itself; one without it goes
    /// before the entries already held.
    Transcript {
        session_id: SessionId,
        #[serde(default)]
        state: Option<Box<SessionState>>,
        entries: Vec<Entry>,
        /// What's above the page; absent when it reaches the top.
        #[serde(default)]
        unloaded: Option<Unloaded>,
    },
    Ack {
        /// The number the request came with.
        #[serde(default)]
        id: Option<u64>,
        #[serde(default)]
        ok: bool,
        #[serde(default)]
        session_id: Option<SessionId>,
        #[serde(default)]
        error: Option<String>,
    },
}

pub use crate::pages::PageRequest;

/// A notice from the hub to show for a moment.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Toast {
    pub level: NoticeLevel,
    pub text: String,
}

/// A commit message or pull request text the hub drafted for a chat.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PrDraftText {
    /// Goes up with each draft, so a screen can tell a new one from the one it showed.
    pub seq: u32,
    pub what: PrDraftKind,
    pub title: String,
    pub body: String,
    /// A model wrote it; otherwise it is what the hub could fill in itself.
    pub generated: bool,
    /// Why writing it failed.
    pub error: Option<String>,
}

/// The sections of the chat list, in order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ChatGroupKind {
    Pinned,
    NeedsYou,
    Working,
    Today,
    Yesterday,
    ThisWeek,
    Older,
}

impl ChatGroupKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::Pinned => "Pinned",
            Self::NeedsYou => "Needs you",
            Self::Working => "Working",
            Self::Today => "Today",
            Self::Yesterday => "Yesterday",
            Self::ThisWeek => "This week",
            Self::Older => "Older",
        }
    }

    fn of(m: &SessionMeta, now: DateTime<Local>) -> Self {
        match m.status {
            _ if m.pinned => Self::Pinned,
            SessionStatus::NeedsInput => Self::NeedsYou,
            SessionStatus::Working | SessionStatus::Starting => Self::Working,
            _ => match (now.date_naive() - m.updated_at.with_timezone(&Local).date_naive()).num_days() {
                ..=0 => Self::Today,
                1 => Self::Yesterday,
                2..=6 => Self::ThisWeek,
                _ => Self::Older,
            },
        }
    }
}

/// A section of the chat list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChatGroup {
    pub kind: ChatGroupKind,
    /// In the order to show them.
    pub chats: Vec<SessionId>,
}

/// Cloning it is cheap, so a screen can keep a copy to draw from: what is large is shared, and
/// copied only when it changes while a copy still holds it.
#[derive(Debug, Clone, Default)]
pub struct Store {
    /// Every chat, subagents included. Unless its transcript was asked for, a chat's entries are
    /// only an outline: [`Store::transcript`] has what a chat's screen shows.
    pub sessions: HashMap<SessionId, Arc<SessionState>>,
    pub agents: Vec<AgentInstall>,
    pub usage: Vec<ProviderUsage>,
    pub pinned_projects: Vec<ProjectRef>,
    pub recent_projects: Vec<ProjectRef>,
    /// Models each agent offers, so a new chat can pick one before any session exists.
    pub agent_models: Arc<BTreeMap<AgentKind, Vec<ModelInfo>>>,
    /// Slash commands each agent has of its own, for the same reason.
    pub agent_commands: Arc<BTreeMap<AgentKind, Vec<CommandInfo>>>,
    /// The accounts of the agents that can have several.
    pub accounts: Arc<Vec<AgentAccount>>,
    /// The account the workspace open on the desktop uses (None: the main one).
    pub workspace_account: Option<AccountId>,
    /// In order; never empty once the hub has started.
    pub workspaces: Vec<Workspace>,
    /// The workspace open on the desktop.
    pub active_workspace: Option<WorkspaceId>,
    /// The permission mode a new chat starts in, per agent.
    pub new_chat_modes: BTreeMap<AgentKind, PermissionMode>,
    /// Mothr's skill library.
    pub skills: Arc<Vec<Skill>>,
    /// Skill installs running now.
    pub skills_installing: Vec<SkillSource>,
    /// `gh` state, the workflow runs of the repos Mothr watches, and a sign-in in progress.
    pub github: Arc<GithubSnapshot>,
    /// Notices nobody has shown yet, oldest first (see [`crate::Client::take_toasts`]).
    pub toasts: Vec<Toast>,
    /// True once the first snapshot arrived.
    pub loaded: bool,
    /// The name the desktop goes by.
    pub computer: Option<String>,
    /// The terminals open beside chats, by chat.
    pub terminals: HashMap<SessionId, Arc<TerminalScreen>>,
    /// Unsent new chats, most recently edited first.
    pub drafts: Vec<Draft>,
    /// What the hub knows of each chat's pull request and checkout.
    pub pull_requests: HashMap<SessionId, Arc<PrStatus>>,
    /// The last commit message or pull request text the hub drafted for each chat.
    pub pr_drafts: HashMap<SessionId, PrDraftText>,
    /// The files with a public link.
    pub shares: Arc<Shares>,
    /// Which transcripts are held, when the hub sends chats as outlines.
    pages: Pages,
}

impl Store {
    pub fn load(&mut self, snap: HubSnapshot) {
        self.sessions = snap.sessions.into_iter().map(|s| (s.meta.id, Arc::new(s))).collect();
        self.agents = snap.agents;
        self.usage = snap.usage;
        self.pinned_projects = snap.pinned_projects;
        self.recent_projects = snap.recent_projects;
        self.agent_models = Arc::new(snap.agent_models);
        self.agent_commands = Arc::new(snap.agent_commands);
        self.accounts = Arc::new(snap.accounts);
        self.set_workspaces(snap.workspaces, snap.active_workspace);
        self.new_chat_modes = snap.new_chat_modes;
        self.skills = Arc::new(snap.skills);
        self.skills_installing = snap.skills_installing;
        self.github = Arc::new(snap.github);
        self.terminals = snap.terminals.into_iter().map(|t| (t.id, Arc::new(t))).collect();
        self.drafts = snap.drafts;
        self.pull_requests = snap.pull_requests.into_iter().map(|p| (p.chat, Arc::new(p))).collect();
        self.shares = Arc::new(snap.shares);
        self.loaded = true;
    }

    fn set_workspaces(&mut self, workspaces: Vec<Workspace>, active: Option<WorkspaceId>) {
        // The first is the open one until one is chosen.
        self.workspace_account = workspaces.iter().find(|w| Some(w.id) == active).or(workspaces.first()).and_then(|w| w.account.clone());
        self.workspaces = workspaces;
        self.active_workspace = active;
    }

    /// Apply one server message, and say what it changed.
    pub fn apply_msg(&mut self, msg: ServerMsg) -> Option<Change> {
        match msg {
            ServerMsg::Snapshot { data, computer, on_demand } => {
                // The chats on screen stay readable while their transcripts are fetched again.
                let taken = self.pages.open_ids().iter().filter_map(|id| self.sessions.remove(id)).map(Arc::unwrap_or_clone).collect();
                self.load(*data);
                self.computer = computer;
                self.pages.snapshot(on_demand, taken);
                Some(Change::Snapshot)
            }
            ServerMsg::Event { data } => {
                let change = Change::of(&data);
                self.apply_event(*data);
                Some(change)
            }
            ServerMsg::Transcript { session_id, state, entries, unloaded } => {
                // A chat that has since been removed stays removed.
                let s = Arc::make_mut(self.sessions.get_mut(&session_id)?);
                self.pages.transcript(s, state, entries, unloaded).then_some(Change::Session(session_id, SessionChange::Transcript))
            }
            ServerMsg::Ack { .. } => None,
        }
    }

    /// These chats are on screen: their transcripts are the ones to fetch.
    pub fn open(&mut self, ids: Vec<SessionId>) {
        self.pages.set_open(ids);
    }

    /// The newest pages to ask the hub for now: those of the open chats, once a connection.
    pub fn next_requests(&mut self) -> Vec<PageRequest> {
        let sessions = &self.sessions;
        self.pages.next_requests(|id| sessions.contains_key(&id))
    }

    /// The page above what's held of a chat, if there is one and it isn't on its way.
    pub fn earlier_request(&mut self, id: SessionId) -> Option<PageRequest> {
        let first = self.sessions.get(&id)?.entries.first()?.id().to_string();
        self.pages.earlier_request(id, Some(first))
    }

    /// The connection is gone: nothing can be asked until the next snapshot.
    pub fn disconnected(&mut self) {
        self.pages.disconnected();
    }

    pub fn apply_event(&mut self, ev: HubEvent) {
        match ev {
            HubEvent::SessionCreated { state } => {
                let id = state.meta.id;
                self.pages.forget(id);
                self.sessions.insert(id, Arc::from(state));
            }
            HubEvent::Session { id, event } => {
                if let Some(s) = self.sessions.get_mut(&id) {
                    self.pages.apply(Arc::make_mut(s), &event);
                }
            }
            HubEvent::SessionMeta { meta } => match self.sessions.get_mut(&meta.id) {
                Some(s) => Arc::make_mut(s).meta = meta,
                None => {
                    self.sessions.insert(meta.id, Arc::new(SessionState::new(meta)));
                }
            },
            HubEvent::SessionRemoved { id } => {
                self.pages.forget(id);
                self.sessions.remove(&id);
            }
            HubEvent::Usage { usage } => match self.usage.iter_mut().find(|u| u.same_account(&usage)) {
                Some(u) => *u = usage,
                None => self.usage.push(usage),
            },
            HubEvent::Agents { agents } => self.agents = agents,
            HubEvent::Projects { pinned, recent } => {
                self.pinned_projects = pinned;
                self.recent_projects = recent;
            }
            HubEvent::Accounts { accounts } => {
                self.usage.retain(|u| u.account.is_none() || mothr_core::find_account(&accounts, u.provider.agent(), u.account.as_deref()).is_some());
                self.accounts = Arc::new(accounts);
            }
            HubEvent::Workspaces { workspaces, active } => self.set_workspaces(workspaces, active),
            HubEvent::AgentCommands { agent, commands } => {
                Arc::make_mut(&mut self.agent_commands).insert(agent, commands);
            }
            HubEvent::AgentModels { agent, models } => {
                Arc::make_mut(&mut self.agent_models).insert(agent, models);
            }
            HubEvent::Skills { skills, installing } => {
                self.skills = Arc::new(skills);
                self.skills_installing = installing;
            }
            HubEvent::GithubStatus { status } => {
                let github = Arc::make_mut(&mut self.github);
                if !status.is_ready() {
                    for r in &mut github.repos {
                        r.runs.clear();
                        r.error = None;
                    }
                }
                github.status = status;
            }
            HubEvent::Github { repo } => {
                let repos = &mut Arc::make_mut(&mut self.github).repos;
                match repos.iter_mut().find(|r| r.project == repo.project) {
                    Some(r) => *r = repo,
                    None => repos.push(repo),
                }
            }
            HubEvent::GithubAuth { flow } => Arc::make_mut(&mut self.github).auth = flow,
            HubEvent::NewChatModes { modes } => self.new_chat_modes = modes,
            // Only the desktop's own connection gets the settings.
            HubEvent::ProjectsIndexed { .. } | HubEvent::Settings { .. } => {}
            HubEvent::PrStatus { status } => {
                self.pull_requests.insert(status.chat, Arc::new(status));
            }
            HubEvent::PrDraft { id, what, title, body, generated, error } => {
                let seq = self.pr_drafts.get(&id).map_or(1, |d| d.seq + 1);
                self.pr_drafts.insert(id, PrDraftText { seq, what, title, body, generated, error });
            }
            HubEvent::Draft { draft } => {
                self.drafts.retain(|d| d.id != draft.id);
                self.drafts.insert(0, draft);
            }
            HubEvent::Shares { shares } => self.shares = Arc::new(shares),
            HubEvent::DraftRemoved { id } => self.drafts.retain(|d| d.id != id),
            HubEvent::Terminal { screen } => {
                self.terminals.insert(screen.id, Arc::from(screen));
            }
            HubEvent::TerminalClosed { id } => {
                self.terminals.remove(&id);
            }
            HubEvent::Toast { level, text } => {
                self.toasts.push(Toast { level, text });
                if self.toasts.len() > 20 {
                    self.toasts.remove(0);
                }
            }
        }
    }

    // -----------------------------------------------------------------------------------------
    // Chats

    pub fn meta(&self, id: SessionId) -> Option<&SessionMeta> {
        self.sessions.get(&id).map(|s| &s.meta)
    }

    /// Top-level chats in sections: Pinned, Needs you, Working, then by recency.
    pub fn groups(&self, query: &str) -> Vec<ChatGroup> {
        let q = query.trim().to_lowercase();
        let found = |m: &SessionMeta| q.is_empty() || [m.title.as_str(), &m.project_name(), m.agent.display_name()].iter().any(|t| t.to_lowercase().contains(&q));
        let mut list: Vec<&SessionMeta> = self.sessions.values().map(|s| &s.meta).filter(|m| !m.archived && m.parent.is_none() && found(m)).collect();
        list.sort_by(|a, b| SessionMeta::list_order(a, b));
        let now = Local::now();
        let mut groups: BTreeMap<ChatGroupKind, Vec<SessionId>> = BTreeMap::new();
        for m in list {
            groups.entry(ChatGroupKind::of(m, now)).or_default().push(m.id);
        }
        groups.into_iter().map(|(kind, chats)| ChatGroup { kind, chats }).collect()
    }

    /// The chat with its transcript, as far as it is held. While that comes back after a
    /// reconnect this is the chat as it was before (its status too: [`Self::meta`] has today's).
    /// `None` until the first page is here ([`Self::loading`]).
    pub fn transcript(&self, id: SessionId) -> Option<&SessionState> {
        let s = self.sessions.get(&id)?;
        // An outline's few entries aren't the chat.
        if self.pages.has_transcript(id) { Some(&**s) } else { self.pages.previous(id) }
    }

    /// There is nothing of the chat's transcript to show yet.
    pub fn loading(&self, id: SessionId) -> bool {
        self.sessions.contains_key(&id) && self.transcript(id).is_none()
    }

    /// Whether the chat has older entries than the ones held.
    pub fn has_earlier(&self, id: SessionId) -> bool {
        self.pages.has_earlier(id)
    }

    /// Whether a page of those is on its way.
    pub fn loading_earlier(&self, id: SessionId) -> bool {
        self.pages.paging(id)
    }

    /// A chat's subagents that are still running: the ones waiting on the user first, then
    /// working, then idle; newest first within each.
    pub fn subagents(&self, id: SessionId) -> Vec<&SessionState> {
        let rank = |s: &SessionStatus| match s {
            SessionStatus::NeedsInput => 0,
            SessionStatus::Starting | SessionStatus::Working => 1,
            _ => 2,
        };
        let mut subs: Vec<&SessionState> = self.sessions.values().map(|s| &**s).filter(|c| c.meta.parent == Some(id) && c.meta.status.is_live()).collect();
        subs.sort_by_key(|c| (rank(&c.meta.status), std::cmp::Reverse(c.meta.created_at)));
        subs
    }

    /// How many of a chat's subagents are busy, and how many it has had.
    pub fn subagent_counts(&self, id: SessionId) -> (usize, usize) {
        let all = self.sessions.values().filter(|c| c.meta.parent == Some(id));
        all.fold((0, 0), |(busy, total), c| (busy + usize::from(c.meta.status.is_busy()), total + 1))
    }

    /// The chats to open to get to `id`: its orchestrator first when it is a subagent, and itself
    /// last.
    pub fn open_path(&self, id: SessionId) -> Vec<SessionId> {
        let mut path = vec![id];
        while let Some(parent) = self.meta(path[0]).and_then(|m| m.parent).filter(|p| self.sessions.contains_key(p)) {
            if path.len() > 8 {
                break;
            }
            path.insert(0, parent);
        }
        path
    }

    // -----------------------------------------------------------------------------------------
    // What agents offer

    /// Every agent Mothr knows with what was found of it on the computer, usable ones first.
    pub fn agent_list(&self) -> Vec<(AgentKind, Option<&AgentInstall>)> {
        let mut out: Vec<_> = AgentKind::ALL.iter().map(|&k| (k, self.agents.iter().find(|a| a.kind == k))).collect();
        out.sort_by_key(|(_, install)| !install.is_some_and(|a| a.available()));
        out
    }

    /// The models `agent` offers on one of its accounts (None: its main one): the account's own
    /// list, else the agent's.
    pub fn models_on(&self, agent: AgentKind, account: Option<&str>) -> &[ModelInfo] {
        let own = mothr_core::find_account(&self.accounts, agent, account).map(|a| a.models.as_slice()).filter(|m| !m.is_empty());
        own.or_else(|| self.agent_models.get(&agent).map(Vec::as_slice)).unwrap_or_default()
    }

    /// The models a chat can switch to.
    pub fn chat_models(&self, id: SessionId) -> &[ModelInfo] {
        let own = self.transcript(id).map(|t| t.models.as_slice()).filter(|m| !m.is_empty());
        own.or_else(|| self.meta(id).map(|m| self.models_on(m.agent, m.account.as_deref()))).unwrap_or_default()
    }

    /// The permission modes a chat can switch to: only what its model can run (Claude's auto mode
    /// needs a model with it).
    pub fn chat_modes(&self, id: SessionId) -> Vec<PermissionMode> {
        self.meta(id).map(|m| mothr_core::permission_modes(m.agent, self.chat_models(id), m.model.as_deref())).unwrap_or_default()
    }

    /// The reasoning levels and context sizes a chat can switch to.
    pub fn chat_settings(&self, id: SessionId) -> (Vec<String>, Vec<ChoiceInfo>) {
        self.meta(id).map(|m| mothr_core::model_settings(self.chat_models(id), m.model.as_deref())).unwrap_or_default()
    }

    /// The reasoning levels and context sizes a new chat with `agent` on `model` (None: its
    /// default) can pick, on `account` (None: the workspace's).
    pub fn new_chat_settings(&self, agent: AgentKind, model: Option<&str>, account: Option<&str>) -> (Vec<String>, Vec<ChoiceInfo>) {
        mothr_core::model_settings(self.new_chat_models(agent, account), model)
    }

    /// The models a new chat with `agent` can pick, on `account` (None: the workspace's).
    pub fn new_chat_models(&self, agent: AgentKind, account: Option<&str>) -> &[ModelInfo] {
        self.models_on(agent, account.or(self.workspace_account.as_deref()))
    }

    /// The permission mode a new chat with `agent` starts in.
    pub fn new_chat_mode(&self, agent: AgentKind) -> PermissionMode {
        self.new_chat_modes.get(&agent).copied().unwrap_or_default().for_agent(agent)
    }

    /// The accounts to choose from for `agent`; empty when there is no choice to make.
    pub fn account_choices(&self, agent: AgentKind) -> Vec<&AgentAccount> {
        mothr_core::account_choices(&self.accounts, agent)
    }

    /// The account a new chat with `agent` runs on unless another is picked.
    pub fn new_chat_account(&self, agent: AgentKind) -> AccountId {
        let of_workspace = self.workspace_account.clone().filter(|id| mothr_core::find_account(&self.accounts, agent, Some(id)).is_some());
        of_workspace.unwrap_or_else(|| mothr_core::MAIN_ACCOUNT.into())
    }

    /// What to call the account a chat runs on; None while its agent has only one.
    pub fn account_label(&self, m: &SessionMeta) -> Option<String> {
        mothr_core::account_label(&self.accounts, m.agent, m.account.as_deref())
    }

    /// The slash commands of a chat, skills included.
    pub fn chat_commands(&self, id: SessionId) -> Vec<CommandInfo> {
        match (self.transcript(id), self.meta(id)) {
            (Some(t), _) if !t.commands.is_empty() => t.commands.clone(),
            (_, Some(m)) => self.commands(m.agent),
            _ => vec![],
        }
    }

    /// The slash commands a new chat with `agent` will have, skills included: what its latest chat
    /// reported, else what the hub remembers.
    pub fn commands(&self, agent: AgentKind) -> Vec<CommandInfo> {
        let reported = self.sessions.values().filter(|s| s.meta.agent == agent && s.commands.iter().any(|c| !c.skill)).max_by_key(|s| s.meta.updated_at);
        let own = reported.map(|s| &s.commands).or_else(|| self.agent_commands.get(&agent));
        mothr_core::merge_skill_commands(own.map(Vec::as_slice).unwrap_or_default(), &self.skills)
    }

    // -----------------------------------------------------------------------------------------
    // The rest

    /// Pinned then recent projects.
    pub fn projects(&self) -> Vec<&ProjectRef> {
        let mut seen = std::collections::HashSet::new();
        self.pinned_projects.iter().chain(&self.recent_projects).filter(|p| seen.insert(&p.path)).collect()
    }

    /// The project a path names: a known one, or one made from the path.
    pub fn project_ref(&self, path: &str) -> ProjectRef {
        let path = std::path::PathBuf::from(path);
        self.pinned_projects.iter().chain(&self.recent_projects).find(|p| p.path == path).cloned().unwrap_or_else(|| ProjectRef::from_path(path))
    }

    pub fn draft(&self, id: mothr_core::DraftId) -> Option<&Draft> {
        self.drafts.iter().find(|d| d.id == id)
    }

    /// Keep what the server will echo back, so the screen doesn't wait for it.
    pub fn put_draft(&mut self, draft: Draft) {
        self.drafts.retain(|d| d.id != draft.id);
        if !draft.is_empty() {
            self.drafts.insert(0, draft);
        }
    }

    /// The limits of every account, by agent.
    pub fn usage_list(&self) -> Vec<&ProviderUsage> {
        let mut out: Vec<_> = self.usage.iter().collect();
        out.sort_by_cached_key(|u| (u.provider.agent().id(), self.usage_name(u)));
        out
    }

    /// Whose limits these are: "Claude", or "Claude · Work" with several accounts.
    pub fn usage_name(&self, u: &ProviderUsage) -> String {
        match mothr_core::account_label(&self.accounts, u.provider.agent(), u.account.as_deref()) {
            Some(account) => format!("{} · {account}", u.provider.display_name()),
            None => u.provider.display_name().into(),
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Helpers

/// The latest line worth showing under a chat's title, or what the agent waits for.
pub fn headline(s: &SessionState) -> String {
    latest(s).map(|(_, line)| line).unwrap_or_default()
}

/// [`headline`] and the entry it is from, which is the same in an outline and in the chat.
pub(crate) fn latest(s: &SessionState) -> Option<(&str, String)> {
    s.entries.iter().rev().find_map(|e| {
        let text = match e {
            Entry::Permission(p) if p.resolved.is_none() => return Some((e.id(), format!("Waiting: {}", p.title))),
            Entry::Question(q) if q.answers.is_none() => {
                return Some((e.id(), q.questions.first().map(|x| x.question.clone()).unwrap_or_else(|| "Question".into())));
            }
            Entry::Assistant { text, .. } | Entry::User { text, .. } => text,
            Entry::Tool(t) => &t.title,
            _ => return None,
        };
        let line = text.lines().map(str::trim).find(|l| !l.is_empty())?;
        Some((e.id(), clip(&line.replace(['#', '*', '`'], ""), 120)))
    })
}

pub(crate) fn clip(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        s.to_string()
    } else {
        let mut out: String = s.chars().take(max).collect();
        out.push('…');
        out
    }
}

/// Shorten a path on the *desktop* for display: `/home/me/x` → `~/x`. (The phone's own home
/// folder says nothing about the desktop's, so this goes by the usual home layouts.)
pub fn desktop_path(path: &str) -> String {
    for root in ["/home/", "/Users/"] {
        if let Some(rest) = path.strip_prefix(root) {
            return match rest.split_once('/') {
                Some((_, tail)) if !tail.is_empty() => format!("~/{tail}"),
                _ => "~".into(),
            };
        }
    }
    if let Some(i) = path.find(":\\Users\\") {
        let rest = &path[i + ":\\Users\\".len()..];
        return match rest.split_once('\\') {
            Some((_, tail)) if !tail.is_empty() => format!("~\\{tail}"),
            _ => "~".into(),
        };
    }
    path.to_string()
}

/// "now", "5m", "3h", "2d", or a date.
pub fn relative_time(t: DateTime<Utc>, now: DateTime<Utc>) -> String {
    let secs = (now - t).num_seconds().max(0);
    match secs {
        0..60 => "now".into(),
        60..3600 => format!("{}m", secs / 60),
        3600..86_400 => format!("{}h", secs / 3600),
        86_400..604_800 => format!("{}d", secs / 86_400),
        _ => t.with_timezone(&Local).format("%b %-d").to_string(),
    }
}

/// The name the server serves `path` by (`/api/images/{name}`): a raster file directly inside
/// Mothr's images folder, which is where agent output and pasted screenshots are stored.
pub fn stored_image(path: &std::path::Path) -> Option<String> {
    let s = path.to_string_lossy();
    let mut parts = s.rsplit(['/', '\\']);
    let name = parts.next()?;
    if parts.next()? != "images" || name.starts_with('.') {
        return None;
    }
    let ext = name.rsplit_once('.')?.1.to_ascii_lowercase();
    matches!(ext.as_str(), "png" | "jpg" | "jpeg" | "gif" | "webp").then(|| name.to_string())
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use mothr_core::{SessionEvent, SessionKind};

    pub(crate) fn session(title: &str, status: SessionStatus) -> SessionState {
        let mut m = SessionMeta::new(AgentKind::ClaudeCode, SessionKind::Chat, "/home/u/proj".into(), PermissionMode::Ask);
        m.title = title.into();
        m.status = status;
        SessionState::new(m)
    }

    pub(crate) fn store(sessions: Vec<SessionState>) -> Store {
        let mut st = Store::default();
        st.load(HubSnapshot { sessions, ..Default::default() });
        st
    }

    fn say(s: &mut SessionState, id: &str) {
        s.apply(&SessionEvent::Upsert { entry: Entry::Assistant { id: id.into(), text: id.into(), streaming: false } });
    }

    #[test]
    fn images_are_named_by_their_stored_file() {
        use std::path::Path;
        assert_eq!(stored_image(Path::new("/home/u/.local/share/mothr/data/images/ab12.png")).as_deref(), Some("ab12.png"));
        // A Windows desktop sends backslashes.
        assert_eq!(stored_image(Path::new(r"C:\Users\u\AppData\mothr\images\shot.JPG")).as_deref(), Some("shot.JPG"));
        assert_eq!(stored_image(Path::new("/home/u/project/out.png")), None);
        assert_eq!(stored_image(Path::new("/x/images/notes.txt")), None);
        assert_eq!(stored_image(Path::new("/x/images/.hidden.png")), None);
    }

    #[test]
    fn a_new_chat_starts_in_the_mode_the_desktop_says() {
        let mut st = store(vec![]);
        assert_eq!(st.agent_list().len(), AgentKind::ALL.len());
        assert_eq!(st.new_chat_mode(AgentKind::Copilot), PermissionMode::Ask);
        // A mode the agent lacks maps to its nearest.
        st.apply_event(HubEvent::NewChatModes { modes: [(AgentKind::Copilot, PermissionMode::Plan), (AgentKind::OpenCode, PermissionMode::AllowAll)].into() });
        assert_eq!(st.new_chat_mode(AgentKind::Copilot), PermissionMode::Plan);
        assert_eq!(st.new_chat_mode(AgentKind::OpenCode), PermissionMode::Ask);
    }

    #[test]
    fn two_accounts_keep_their_own_limits_and_models() {
        use mothr_core::{MAIN_ACCOUNT, Provider};
        const CLAUDE: AgentKind = AgentKind::ClaudeCode;
        let model = |id: &str| ModelInfo { id: id.into(), name: id.into(), ..Default::default() };
        let main = AgentAccount { email: Some("me@home.org".into()), ..AgentAccount::new(MAIN_ACCOUNT, CLAUDE, "") };
        let work = AgentAccount { models: vec![model("work-model")], signed_in: Some(true), ..AgentAccount::new("a1", CLAUDE, "Work") };
        let usage = |account: Option<&str>| ProviderUsage { account: account.map(Into::into), ..ProviderUsage::new(Provider::Anthropic, "test") };
        let mut chat = session("Ship it", SessionStatus::Idle);
        chat.meta.account = Some("a1".into());
        let id = chat.meta.id;
        let mut st = Store::default();
        st.load(HubSnapshot {
            sessions: vec![chat],
            accounts: vec![main.clone()],
            agent_models: [(CLAUDE, vec![model("main-model")])].into(),
            usage: vec![usage(None)],
            workspaces: vec![Workspace { account: Some("a1".into()), ..Workspace::new("Work") }],
            ..Default::default()
        });
        let names = |st: &Store| st.usage_list().into_iter().map(|u| st.usage_name(u)).collect::<Vec<_>>();
        // With one there is nothing to choose, and nothing says which it is.
        assert!(st.account_choices(CLAUDE).is_empty());
        assert_eq!((names(&st), st.new_chat_account(CLAUDE).as_str()), (vec!["Claude".to_string()], MAIN_ACCOUNT));

        st.apply_event(HubEvent::Accounts { accounts: vec![main.clone(), work] });
        st.apply_event(HubEvent::Usage { usage: usage(Some("a1")) });
        assert_eq!(names(&st), ["Claude · Work", "Claude · me@home.org"]);
        assert_eq!(st.new_chat_account(CLAUDE), "a1");
        let first = |models: &[ModelInfo]| models[0].id.clone();
        assert_eq!(first(st.new_chat_models(CLAUDE, None)), "work-model", "the workspace's account");
        assert_eq!(first(st.new_chat_models(CLAUDE, Some(MAIN_ACCOUNT))), "main-model");
        assert_eq!(first(st.chat_models(id)), "work-model");

        // Removed: its limits go with it, and its chat says so.
        st.apply_event(HubEvent::Accounts { accounts: vec![main] });
        assert_eq!(names(&st), ["Claude"]);
        assert_eq!(st.account_label(&st.sessions[&id].meta).as_deref(), Some("Removed account"));
    }

    #[test]
    fn a_new_chat_knows_its_agents_commands() {
        let command = |name: &str| CommandInfo { name: name.into(), ..Default::default() };
        let names = |c: Vec<CommandInfo>| c.into_iter().map(|c| c.name).collect::<Vec<_>>();
        let mut st = store(vec![session("Old", SessionStatus::Ended)]);
        st.apply_event(HubEvent::AgentCommands { agent: AgentKind::ClaudeCode, commands: vec![command("compact")] });
        assert_eq!(names(st.commands(AgentKind::ClaudeCode)), ["compact"]);
        assert!(st.commands(AgentKind::Codex).is_empty());
        let id = *st.sessions.keys().next().unwrap();
        assert_eq!(names(st.chat_commands(id)), ["compact"], "the chat hasn't reported any");
        st.apply_event(HubEvent::Session { id, event: SessionEvent::Commands { commands: vec![command("review")] } });
        assert_eq!((names(st.chat_commands(id)), names(st.commands(AgentKind::ClaudeCode))), (vec!["review".to_string()], vec!["review".to_string()]));
    }

    #[test]
    fn server_messages_parse_and_stream_through_the_shared_reducer() {
        let s = session("Fix bug", SessionStatus::Working);
        let id = s.meta.id;
        let mut st = Store::default();
        let snap = serde_json::json!({ "type": "snapshot", "data": HubSnapshot { sessions: vec![s], ..Default::default() } });
        assert_eq!(st.apply_msg(serde_json::from_value(snap).unwrap()), Some(Change::Snapshot));
        for d in ["Hel", "lo **there**"] {
            let ev = HubEvent::Session { id, event: SessionEvent::AppendText { entry_id: "a1".into(), thinking: false, delta: d.into() } };
            let msg = serde_json::json!({ "type": "event", "data": ev });
            assert_eq!(st.apply_msg(serde_json::from_value(msg).unwrap()), Some(Change::Session(id, SessionChange::Entry("a1".into()))));
        }
        let t = st.transcript(id).unwrap();
        assert!(matches!(&t.entries[0], Entry::Assistant { text, streaming: true, .. } if text == "Hello **there**"));
        assert_eq!(headline(t), "Hello there");
        // Acks as the server writes them, also to something it couldn't read.
        for ack in [r#"{"type":"ack","id":3,"ok":true}"#, r#"{"type":"ack","id":null,"ok":false,"error":"invalid JSON"}"#] {
            assert_eq!(st.apply_msg(serde_json::from_str(ack).unwrap()), None);
        }
    }

    #[test]
    fn a_copy_shares_what_did_not_change() {
        let (a, b) = (session("A", SessionStatus::Idle), session("B", SessionStatus::Idle));
        let (ia, ib) = (a.meta.id, b.meta.id);
        let mut st = store(vec![a, b]);
        let copy = st.clone();
        st.apply_event(HubEvent::Session { id: ia, event: SessionEvent::Title { title: "Renamed".into() } });
        assert_eq!((copy.meta(ia).unwrap().title.as_str(), st.meta(ia).unwrap().title.as_str()), ("A", "Renamed"));
        assert!(Arc::ptr_eq(&copy.sessions[&ib], &st.sessions[&ib]) && !Arc::ptr_eq(&copy.sessions[&ia], &st.sessions[&ia]));
    }

    #[test]
    fn transcripts_are_asked_for_once_and_survive_reconnects() {
        let mut full = session("Long", SessionStatus::Idle);
        let id = full.meta.id;
        say(&mut full, "a1");
        say(&mut full, "a2");
        let outline = |s: &SessionState| ServerMsg::Snapshot { data: Box::new(HubSnapshot { sessions: vec![s.outline()], ..Default::default() }), computer: None, on_demand: true };
        let held = |st: &Store| (st.loading(id), st.transcript(id).map_or(0, |t| t.entries.len()));

        let mut st = Store::default();
        st.apply_msg(outline(&full));
        assert_eq!(st.next_requests(), [], "nothing is open");
        st.open(vec![id]);
        let newest = [PageRequest { session_id: id, before: None }];
        assert_eq!(st.next_requests(), newest);
        assert_eq!(st.next_requests(), []);
        assert_eq!(held(&st), (true, 0));
        // The newest page, then the one above it when it's asked for.
        let page = |s: &SessionState, from: usize, to: usize, newest: bool| ServerMsg::Transcript {
            session_id: id,
            state: newest.then(|| Box::new(SessionState { entries: vec![], ..s.clone() })),
            entries: s.entries[from..to].to_vec(),
            unloaded: s.unloaded_before(from),
        };
        assert_eq!(st.apply_msg(page(&full, 1, 2, true)), Some(Change::Session(id, SessionChange::Transcript)));
        assert!(st.has_earlier(id) && !st.loading_earlier(id));
        // An older page nobody waits for is dropped.
        assert_eq!(st.apply_msg(page(&full, 0, 1, false)), None);
        assert_eq!(held(&st), (false, 1));
        let request = Some(PageRequest { session_id: id, before: Some("a2".into()) });
        assert_eq!((st.earlier_request(id), st.earlier_request(id)), (request, None));
        assert!(st.loading_earlier(id));
        st.apply_msg(page(&full, 0, 1, false));
        assert_eq!(st.sessions[&id].entries, full.entries);
        assert!(!st.has_earlier(id) && !st.loading_earlier(id));
        assert_eq!(st.earlier_request(id), None);

        // While away the agent asked for permission. The screen keeps the transcript, and
        // notifications go by what the desktop says now.
        st.disconnected();
        full.apply(&SessionEvent::Upsert {
            entry: Entry::Permission(mothr_core::PermissionRequest {
                id: "p".into(),
                tool_call_id: None,
                title: "Run tests".into(),
                detail: None,
                kind: mothr_core::ToolKind::Execute,
                options: vec![],
                resolved: None,
                diffs: vec![],
            }),
        });
        for _ in 0..2 {
            st.apply_msg(outline(&full));
            assert_eq!(held(&st), (false, 2));
            assert_eq!(st.attention().len(), 1);
        }
        assert_eq!(st.next_requests(), newest);
        // The newest page overlaps what was read before, which stays.
        st.apply_msg(page(&full, 1, 3, true));
        assert_eq!(st.sessions[&id].entries, full.entries);
        assert!(!st.has_earlier(id));

        // A cut above what's held means fetching again.
        st.disconnected();
        st.apply_msg(outline(&full));
        st.pages.drop_previous();
        assert_eq!(st.next_requests().len(), 1);
        st.apply_msg(page(&full, 1, 3, true));
        st.apply_event(HubEvent::Session { id, event: SessionEvent::Truncate { from_entry_id: "a1".into() } });
        assert_eq!(held(&st), (true, 0));
        assert_eq!(st.next_requests().len(), 1);
    }

    #[test]
    fn smart_groups_order_and_hide_subagents() {
        let mut pinned = session("Pinned one", SessionStatus::Idle);
        pinned.meta.pinned = true;
        let waiting = session("Needs approval", SessionStatus::NeedsInput);
        let working = session("Busy", SessionStatus::Working);
        let mut old = session("Old", SessionStatus::Idle);
        old.meta.updated_at -= chrono::Duration::days(30);
        let mut child = session("Sub", SessionStatus::Working);
        child.meta.parent = Some(working.meta.id);
        let busy = working.meta.id;
        let st = store(vec![session("Done", SessionStatus::Idle), old, child, working, waiting, pinned]);
        let groups = st.groups("");
        assert_eq!(groups.iter().map(|g| g.kind.label()).collect::<Vec<_>>(), ["Pinned", "Needs you", "Working", "Today", "Older"]);
        assert_eq!(groups[2].chats, [busy]);
        assert_eq!(st.subagent_counts(busy), (1, 1));
        assert_eq!(st.groups("approv").len(), 1);
        assert_eq!(st.groups("nothing like it"), []);
        assert_eq!(st.needs_you_count(), 1);
    }

    #[test]
    fn a_chat_lists_its_running_subagents_most_urgent_first() {
        let parent = session("Orchestrator", SessionStatus::Working);
        let pid = parent.meta.id;
        let mut sessions = vec![parent];
        let start = Utc::now();
        for (i, (title, status)) in [
            ("old working", SessionStatus::Working),
            ("done", SessionStatus::Ended),
            ("idle", SessionStatus::Idle),
            ("failed", SessionStatus::Error("boom".into())),
            ("new working", SessionStatus::Working),
            ("asking", SessionStatus::NeedsInput),
        ]
        .into_iter()
        .enumerate()
        {
            let mut s = session(title, status);
            s.meta.parent = Some(pid);
            s.meta.created_at = start + chrono::Duration::seconds(i as i64);
            sessions.push(s);
        }
        let st = store(sessions);
        let titles: Vec<_> = st.subagents(pid).into_iter().map(|s| s.meta.title.as_str()).collect();
        assert_eq!(titles, ["asking", "new working", "old working", "idle"]);
        assert_eq!(st.subagent_counts(pid), (3, 6));
    }

    #[test]
    fn desktop_paths_shorten_by_home_layout() {
        assert_eq!(desktop_path("/home/me/projects/mothr"), "~/projects/mothr");
        assert_eq!(desktop_path("/Users/ann"), "~");
        assert_eq!(desktop_path("C:\\Users\\ann\\code\\x"), "~\\code\\x");
        assert_eq!(desktop_path("/srv/app"), "/srv/app");
    }

    #[test]
    fn relative_times() {
        let now = Utc::now();
        assert_eq!(relative_time(now, now), "now");
        assert_eq!(relative_time(now - chrono::Duration::minutes(5), now), "5m");
        assert_eq!(relative_time(now - chrono::Duration::hours(3), now), "3h");
        assert_eq!(relative_time(now - chrono::Duration::days(2), now), "2d");
    }
}
