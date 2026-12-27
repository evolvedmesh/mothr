//! Client-side state: the desktop hub's snapshot kept current by applying the same events
//! through the same reducer ([`SessionState::apply`]) the desktop and web client use, plus
//! flattened, UI-friendly views of it for the mobile app.

use crate::pages::Pages;
use crate::views::*;
use chrono::{DateTime, Local, Utc};
use mothr_core::{
    AgentInstall, AgentKind, ChoiceInfo, Entry, HubEvent, HubSnapshot, ModelInfo, NoticeLevel, PermissionMode,
    PermissionOptionKind, PlanStatus, ProjectRef, model_settings, permission_modes, ProviderUsage, SessionId, SessionKind, SessionMeta, SessionState, SessionStatus, ToolKind,
    ToolStatus, Unloaded, UsageLevel,
};
use serde::Deserialize;
use std::collections::HashMap;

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
        #[serde(default)]
        ok: bool,
        #[serde(default)]
        error: Option<String>,
    },
}

pub use crate::pages::PageRequest;

/// Longest tool output / diff shown on the phone; the desktop has the rest.
const MAX_OUTPUT: usize = 6_000;

#[derive(Debug, Default)]
pub struct Store {
    pub sessions: HashMap<SessionId, SessionState>,
    pub agents: Vec<AgentInstall>,
    pub usage: Vec<ProviderUsage>,
    pub pinned_projects: Vec<ProjectRef>,
    pub recent_projects: Vec<ProjectRef>,
    /// Models each agent offers, so a new chat can pick one before any session exists.
    pub agent_models: std::collections::BTreeMap<AgentKind, Vec<ModelInfo>>,
    /// The accounts of the agents that can have several.
    pub accounts: Vec<mothr_core::AgentAccount>,
    /// The account the workspace open on the desktop uses (None: the main one).
    pub workspace_account: Option<mothr_core::AccountId>,
    /// The permission mode a new chat starts in, per agent.
    pub new_chat_modes: std::collections::BTreeMap<AgentKind, PermissionMode>,
    pub toasts: Vec<Toast>,
    /// True once the first snapshot arrived.
    pub loaded: bool,
    /// The name the desktop goes by.
    pub computer: Option<String>,
    /// The terminals open beside chats, by chat.
    pub terminals: HashMap<SessionId, mothr_core::TerminalScreen>,
    /// Unsent new chats, most recently edited first.
    pub drafts: Vec<mothr_core::Draft>,
    /// What the desktop knows of each chat's pull request and checkout.
    pub pull_requests: HashMap<SessionId, mothr_core::PrStatus>,
    /// The last commit message or pull request text the desktop drafted for each chat; its
    /// `seq` goes up each time, so the screen notices a new one.
    pub pr_drafts: HashMap<SessionId, crate::pr::PrDraftView>,
    /// Which transcripts are held, when the desktop sends chats as outlines.
    pages: Pages,
}

impl Store {
    pub fn load(&mut self, snap: HubSnapshot) {
        self.sessions = snap.sessions.into_iter().map(|s| (s.meta.id, s)).collect();
        self.agents = snap.agents;
        self.usage = snap.usage;
        self.pinned_projects = snap.pinned_projects;
        self.recent_projects = snap.recent_projects;
        self.agent_models = snap.agent_models;
        self.accounts = snap.accounts;
        self.workspace_account = active_account(&snap.workspaces, snap.active_workspace);
        self.new_chat_modes = snap.new_chat_modes;
        self.terminals = snap.terminals.into_iter().map(|t| (t.id, t)).collect();
        self.drafts = snap.drafts;
        self.pull_requests = snap.pull_requests.into_iter().map(|p| (p.chat, p)).collect();
        self.loaded = true;
    }

    /// Apply one server message. Returns the session it touched, if any.
    pub fn apply_msg(&mut self, msg: ServerMsg) -> Option<SessionId> {
        match msg {
            ServerMsg::Snapshot { data, computer, on_demand } => {
                // The chat on screen stays readable while its transcript is fetched again.
                let taken = self.pages.open_ids().iter().filter_map(|id| self.sessions.remove(id)).collect();
                self.load(*data);
                self.computer = computer;
                self.pages.snapshot(on_demand, taken);
                None
            }
            ServerMsg::Event { data } => self.apply_event(*data),
            ServerMsg::Transcript { session_id, state, entries, unloaded } => {
                // A chat that has since been removed stays removed.
                let s = self.sessions.get_mut(&session_id)?;
                self.pages.transcript(s, state, entries, unloaded).then_some(session_id)
            }
            ServerMsg::Ack { .. } => None,
        }
    }

    /// `id` is on screen: its transcript is the one to fetch.
    pub fn open(&mut self, id: SessionId) {
        self.pages.open(id);
    }

    /// The newest page to ask the desktop for now, if any: the open chat's, once a connection.
    pub fn next_request(&mut self) -> Option<PageRequest> {
        let sessions = &self.sessions;
        self.pages.next_requests(|id| sessions.contains_key(&id)).into_iter().next()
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

    pub fn apply_event(&mut self, ev: HubEvent) -> Option<SessionId> {
        match ev {
            HubEvent::SessionCreated { state } => {
                let id = state.meta.id;
                self.pages.forget(id);
                self.sessions.insert(id, *state);
                Some(id)
            }
            HubEvent::Session { id, event } => {
                if let Some(s) = self.sessions.get_mut(&id) {
                    self.pages.apply(s, &event);
                }
                Some(id)
            }
            HubEvent::SessionMeta { meta } => {
                let id = meta.id;
                match self.sessions.get_mut(&id) {
                    Some(s) => s.meta = meta,
                    None => {
                        self.sessions.insert(id, SessionState::new(meta));
                    }
                }
                Some(id)
            }
            HubEvent::SessionRemoved { id } => {
                self.pages.forget(id);
                self.sessions.remove(&id);
                Some(id)
            }
            HubEvent::Usage { usage } => {
                match self.usage.iter_mut().find(|u| u.same_account(&usage)) {
                    Some(u) => *u = usage,
                    None => self.usage.push(usage),
                }
                None
            }
            HubEvent::Agents { agents } => {
                self.agents = agents;
                None
            }
            HubEvent::Projects { pinned, recent } => {
                self.pinned_projects = pinned;
                self.recent_projects = recent;
                None
            }
            HubEvent::Accounts { accounts } => {
                self.usage.retain(|u| u.account.is_none() || mothr_core::find_account(&accounts, u.provider.agent(), u.account.as_deref()).is_some());
                self.accounts = accounts;
                None
            }
            HubEvent::Workspaces { workspaces, active } => {
                self.workspace_account = active_account(&workspaces, active);
                None
            }
            HubEvent::AgentCommands { .. } => None,
            HubEvent::AgentModels { agent, models } => {
                self.agent_models.insert(agent, models);
                None
            }
            HubEvent::ProjectsIndexed { .. }
            | HubEvent::Skills { .. }
            | HubEvent::GithubStatus { .. }
            | HubEvent::Github { .. }
            | HubEvent::GithubAuth { .. }
            // Only the desktop's own connection gets these.
            | HubEvent::Settings { .. } => None,
            HubEvent::NewChatModes { modes } => {
                self.new_chat_modes = modes;
                None
            }
            HubEvent::PrStatus { status } => {
                let id = status.chat;
                self.pull_requests.insert(id, status);
                Some(id)
            }
            HubEvent::PrDraft { id, what, title, body, generated, error } => {
                let seq = self.pr_drafts.get(&id).map_or(1, |d| d.seq + 1);
                self.pr_drafts.insert(id, crate::pr::draft_view(seq, what, title, body, generated, error));
                Some(id)
            }
            HubEvent::Draft { draft } => {
                self.drafts.retain(|d| d.id != draft.id);
                self.drafts.insert(0, draft);
                None
            }
            HubEvent::DraftRemoved { id } => {
                self.drafts.retain(|d| d.id != id);
                None
            }
            HubEvent::Terminal { screen } => {
                let id = screen.id;
                self.terminals.insert(id, *screen);
                Some(id)
            }
            HubEvent::TerminalClosed { id } => {
                self.terminals.remove(&id);
                Some(id)
            }
            HubEvent::Toast { level, text } => {
                self.toasts.push(Toast { level: level_name(level).into(), text });
                if self.toasts.len() > 20 {
                    self.toasts.remove(0);
                }
                None
            }
        }
    }

    // -----------------------------------------------------------------------------------------
    // Views

    /// The terminal beside a chat, as the phone shows it.
    pub fn terminal(&self, id: SessionId) -> Option<TerminalView> {
        let t = self.terminals.get(&id)?;
        Some(TerminalView {
            chat_id: id.to_string(),
            cwd: mothr_core::tildify(&t.cwd),
            title: t.title.clone(),
            cols: t.cols,
            rows: t.rows,
            lines: t
                .lines
                .iter()
                .map(|l| TermLineView {
                    spans: l
                        .iter()
                        .map(|s| TermSpanView {
                            text: s.text.clone(),
                            fg: s.fg,
                            bg: s.bg,
                            bold: s.bold,
                            italic: s.italic,
                            underline: s.underline,
                            dim: s.dim,
                            inverse: s.inverse,
                        })
                        .collect(),
                })
                .collect(),
            cursor_row: t.cursor.map(|c| c[0]),
            cursor_col: t.cursor.map(|c| c[1]),
            exited: t.exited.clone(),
            app_cursor: t.app_cursor,
        })
    }

    fn summary(&self, s: &SessionState) -> ChatSummary {
        let m = &s.meta;
        let running = self
            .sessions
            .values()
            .filter(|c| c.meta.parent == Some(m.id) && matches!(c.meta.status, SessionStatus::Working | SessionStatus::NeedsInput | SessionStatus::Starting))
            .count();
        let total = self.sessions.values().filter(|c| c.meta.parent == Some(m.id)).count();
        ChatSummary {
            id: m.id.to_string(),
            title: m.title.clone(),
            agent: agent_ref(m.agent),
            project_name: Some(m.project_name()).filter(|n| !n.is_empty() && !m.general).unwrap_or_else(|| "General".into()),
            project_path: m.project.display().to_string(),
            general: m.general,
            design: m.kind == SessionKind::Design,
            design_files: m.kind == SessionKind::Design && m.design_engine != Some(mothr_core::DesignEngine::ClaudeDesign),
            status: chat_status(&m.status),
            status_label: if m.worktree.as_ref().is_some_and(|w| w.creating) { "Creating worktree".into() } else { m.status.label().into() },
            error: match &m.status {
                SessionStatus::Error(e) => Some(e.clone()),
                _ => None,
            },
            unread: m.unread,
            pinned: m.pinned,
            updated_ms: m.updated_at.timestamp_millis(),
            updated_label: relative_time(m.updated_at, Utc::now()),
            preview: preview(s),
            subagents_running: running as u32,
            subagents_total: total as u32,
            queued: m.queue.len() as u32,
            parent_id: m.parent.map(|p| p.to_string()),
            pr: m.pr.as_ref().map(crate::pr::chip),
            worktree: m.worktree.as_ref().map(|w| WorktreeView {
                branch: w.branch.clone(),
                base: w.base.clone(),
                path: w.path.display().to_string(),
                creating: w.creating,
                removed: w.removed,
            }),
            account: mothr_core::account_label(&self.accounts, m.agent, m.account.as_deref()),
            account_id: m.account.clone().unwrap_or_else(|| mothr_core::MAIN_ACCOUNT.into()),
        }
    }

    /// Top-level chats in smart groups: Pinned, Needs you, Working, then by recency.
    pub fn groups(&self, query: &str) -> Vec<ChatGroup> {
        let q = query.trim().to_lowercase();
        let mut list: Vec<&SessionState> = self
            .sessions
            .values()
            .filter(|s| !s.meta.archived && s.meta.parent.is_none())
            .filter(|s| {
                q.is_empty()
                    || s.meta.title.to_lowercase().contains(&q)
                    || s.meta.project_name().to_lowercase().contains(&q)
                    || s.meta.agent.display_name().to_lowercase().contains(&q)
            })
            .collect();
        list.sort_by(|a, b| SessionMeta::list_order(&a.meta, &b.meta));

        let now = Local::now();
        let order = ["Pinned", "Needs you", "Working", "Today", "Yesterday", "This week", "Older"];
        let mut buckets: Vec<Vec<ChatSummary>> = vec![Vec::new(); order.len()];
        for s in list {
            let m = &s.meta;
            let i = if m.pinned {
                0
            } else if m.status == SessionStatus::NeedsInput {
                1
            } else if matches!(m.status, SessionStatus::Working | SessionStatus::Starting) {
                2
            } else {
                let local = m.updated_at.with_timezone(&Local);
                let days = (now.date_naive() - local.date_naive()).num_days();
                match days {
                    ..=0 => 3,
                    1 => 4,
                    2..=6 => 5,
                    _ => 6,
                }
            };
            buckets[i].push(self.summary(s));
        }
        order
            .iter()
            .zip(buckets)
            .filter(|(_, c)| !c.is_empty())
            .map(|(t, chats)| ChatGroup { title: (*t).into(), chats })
            .collect()
    }

    pub fn needs_you_count(&self) -> u32 {
        self.sessions
            .values()
            .filter(|s| !s.meta.archived && s.meta.status == SessionStatus::NeedsInput)
            .count() as u32
    }

    /// Every unanswered permission request and question in chats that are waiting on the user,
    /// oldest first.
    pub fn attention(&self) -> Vec<Attention> {
        let mut out: Vec<Attention> = Vec::new();
        for s in self.sessions.values() {
            let m = &s.meta;
            if m.archived || m.status != SessionStatus::NeedsInput {
                continue;
            }
            let mut open_path = vec![m.id.to_string()];
            let mut parent = m.parent;
            while let Some(p) = parent.and_then(|p| self.sessions.get(&p)) {
                if open_path.len() > 8 {
                    break;
                }
                open_path.insert(0, p.meta.id.to_string());
                parent = p.meta.parent;
            }
            let agent = m.agent.display_name();
            for e in &s.entries {
                let (entry_id, kind, title, body, quick_replies) = match e {
                    Entry::Permission(p) if p.resolved.is_none() => {
                        let body = match p.detail.as_deref().map(str::trim).filter(|d| !d.is_empty()) {
                            Some(d) => format!("{}\n{}", p.title, clip(d, 300)),
                            None => p.title.clone(),
                        };
                        let pick = |kind: PermissionOptionKind, allow: bool| {
                            p.options.iter().find(|o| o.kind == kind).map(|o| QuickReply { id: o.id.clone(), label: o.label.clone(), allow })
                        };
                        let quick = [pick(PermissionOptionKind::AllowOnce, true), pick(PermissionOptionKind::RejectOnce, false)].into_iter().flatten().collect();
                        (p.id.clone(), AttentionKind::Permission, format!("{agent} needs permission"), body, quick)
                    }
                    Entry::Question(q) if q.answers.is_none() => {
                        let body = q
                            .questions
                            .iter()
                            .map(|x| x.question.trim().to_string())
                            .filter(|t| !t.is_empty())
                            .collect::<Vec<_>>()
                            .join("\n");
                        let quick = match q.questions.as_slice() {
                            [only] if !only.multi_select && (1..=3).contains(&only.options.len()) => only
                                .options
                                .iter()
                                .map(|o| QuickReply { id: o.label.clone(), label: clip(&o.label, 24), allow: false })
                                .collect(),
                            _ => Vec::new(),
                        };
                        let title = if q.questions.len() > 1 { format!("{agent} has {} questions", q.questions.len()) } else { format!("{agent} has a question") };
                        (q.id.clone(), AttentionKind::Question, title, if body.is_empty() { "Question".into() } else { clip(&body, 400) }, quick)
                    }
                    _ => continue,
                };
                out.push(Attention {
                    key: format!("{}/{}", m.id, entry_id),
                    chat_id: m.id.to_string(),
                    entry_id: entry_id.to_string(),
                    open_path: open_path.clone(),
                    kind,
                    agent: agent_ref(m.agent),
                    chat_title: m.title.clone(),
                    project_name: if m.general { "General".into() } else { m.project_name() },
                    title,
                    body,
                    quick_replies,
                    updated_ms: m.updated_at.timestamp_millis(),
                });
            }
        }
        out.sort_by(|a, b| a.updated_ms.cmp(&b.updated_ms).then_with(|| a.key.cmp(&b.key)));
        out
    }

    pub fn detail(&self, id: SessionId) -> Option<ChatDetail> {
        let s = self.sessions.get(&id)?;
        let m = &s.meta;
        // An outline's few entries aren't the chat.
        let transcript = if self.pages.has_transcript(id) { Some(s) } else { self.pages.previous(id) };
        let own_models = transcript.map(|t| t.models.as_slice()).unwrap_or_default();
        let models = if own_models.is_empty() { self.agent_models.get(&m.agent).map(Vec::as_slice).unwrap_or_default() } else { own_models };
        let ctx = m.context;
        let (efforts, contexts) = model_settings(models, m.model.as_deref());
        // Subagents still running: the ones waiting on the user first, then working, then idle;
        // newest first within each. Finished ones aren't listed.
        let subagents = {
            let mut subs: Vec<&SessionState> = self.sessions.values().filter(|c| c.meta.parent == Some(id) && c.meta.status.is_live()).collect();
            subs.sort_by_key(|c| (subagent_rank(&c.meta.status), std::cmp::Reverse(c.meta.created_at)));
            subs.into_iter().map(|c| self.summary(c)).collect()
        };
        let entries: Vec<EntryView> = transcript.map(|t| entry_views(&t.entries)).unwrap_or_default();
        let steps = transcript.map(|t| steps_views(&t.entries, &entries)).unwrap_or_default();
        Some(ChatDetail {
            summary: self.summary(s),
            mode: mode_option(m.agent, m.permission_mode),
            // Only what the chat's model can run (Claude's auto mode needs a model with it).
            modes: permission_modes(m.agent, models, m.model.as_deref()).into_iter().map(|p| mode_option(m.agent, p)).collect(),
            model: m.model.clone(),
            model_name: m.model.as_deref().map(|id| mothr_core::model_name(models, id)),
            models: model_options(models),
            efforts: effort_options(&efforts),
            contexts: context_options(&contexts),
            effort: m.effort.clone(),
            context_limit: m.context_limit.clone(),
            commands: transcript
                .map(|t| t.commands.as_slice())
                .unwrap_or_default()
                .iter()
                .map(|c| CommandView { name: c.name.clone(), description: c.description.clone(), hint: c.hint.clone() })
                .collect(),
            queue: m.queue.iter().map(|q| QueuedView { id: q.id.clone(), text: q.text.clone() }).collect(),
            entries,
            steps,
            loading: transcript.is_none(),
            has_earlier: self.pages.has_earlier(id),
            context_fraction: ctx.fraction(),
            context_label: if ctx.window_tokens > 0 {
                format!(
                    "{} / {}",
                    mothr_core::format_tokens(ctx.used_tokens.min(ctx.window_tokens)),
                    mothr_core::format_tokens(ctx.window_tokens)
                )
            } else {
                String::new()
            },
            cost_label: ctx.cost_usd.map(|c| format!("${c:.2}")),
            credits_label: ctx.credits.map(mothr_core::format_credits),
            busy: matches!(m.status, SessionStatus::Working | SessionStatus::NeedsInput | SessionStatus::Starting),
            live: m.status.is_live(),
            can_steer: m.agent.supports_steering(),
            subagents,
        })
    }

    /// What a new chat with `agent` on `model` (None: its default) can set beside the model, on
    /// `account` (None: the workspace's).
    pub fn model_settings(&self, agent: AgentKind, model: Option<&str>, account: Option<&str>) -> ModelSettings {
        settings_view(self.models_on(agent, account.or(self.workspace_account.as_deref())), model)
    }

    /// The models `agent` offers on an account: its own list, else the agent's.
    fn models_on(&self, agent: AgentKind, account: Option<&str>) -> &[ModelInfo] {
        let own = mothr_core::find_account(&self.accounts, agent, account).map(|a| a.models.as_slice()).filter(|m| !m.is_empty());
        own.or_else(|| self.agent_models.get(&agent).map(Vec::as_slice)).unwrap_or_default()
    }

    pub fn agents(&self) -> Vec<AgentView> {
        let mut out: Vec<AgentView> = AgentKind::ALL
            .iter()
            .map(|&k| {
                let install = self.agents.iter().find(|a| a.kind == k);
                AgentView {
                    agent: agent_ref(k),
                    available: install.is_some_and(|a| a.available()),
                    version: install.and_then(|a| a.version.clone()),
                    note: install.and_then(|a| a.note.clone()),
                    modes: k.supported_modes().into_iter().map(|p| mode_option(k, p)).collect(),
                    default_mode: self.new_chat_modes.get(&k).copied().unwrap_or_default().for_agent(k).id().to_string(),
                    models: self.agent_models.get(&k).map(|m| model_options(m)).unwrap_or_default(),
                    accounts: mothr_core::account_choices(&self.accounts, k)
                        .into_iter()
                        .map(|a| AccountView {
                            id: a.id.clone(),
                            label: a.label(),
                            detail: a.detail(),
                            signed_in: a.signed_in != Some(false),
                            models: model_options(self.models_on(k, Some(&a.id))),
                        })
                        .collect(),
                    default_account: self
                        .workspace_account
                        .clone()
                        .filter(|id| mothr_core::find_account(&self.accounts, k, Some(id)).is_some())
                        .unwrap_or_else(|| mothr_core::MAIN_ACCOUNT.into()),
                }
            })
            .collect();
        out.sort_by_key(|a| !a.available);
        out
    }

    pub fn drafts(&self) -> Vec<DraftView> {
        let now = Utc::now();
        self.drafts.iter().map(|d| draft_view(d, now)).collect()
    }

    pub fn draft(&self, id: mothr_core::DraftId) -> Option<DraftView> {
        self.drafts.iter().find(|d| d.id == id).map(|d| draft_view(d, Utc::now()))
    }

    /// The project a path names: a known one, or one made from the path.
    pub fn project_ref(&self, path: &str) -> ProjectRef {
        let path = std::path::PathBuf::from(path);
        self.pinned_projects.iter().chain(&self.recent_projects).find(|p| p.path == path).cloned().unwrap_or_else(|| ProjectRef::from_path(path))
    }

    /// Keep what the server will echo back, so the screen doesn't wait for it.
    pub fn put_draft(&mut self, draft: mothr_core::Draft) {
        self.drafts.retain(|d| d.id != draft.id);
        if !draft.is_empty() {
            self.drafts.insert(0, draft);
        }
    }

    pub fn projects(&self) -> Vec<ProjectView> {
        let mut seen = std::collections::HashSet::new();
        self.pinned_projects
            .iter()
            .chain(&self.recent_projects)
            .filter(|p| seen.insert(p.path.clone()))
            .map(project_view)
            .collect()
    }

    pub fn usage(&self) -> Vec<UsageView> {
        let mut out: Vec<UsageView> = self
            .usage
            .iter()
            .map(|u| {
                let windows: Vec<WindowView> = u
                    .windows
                    .iter()
                    .map(|w| WindowView {
                        label: w.label.clone(),
                        fraction: w.used_fraction,
                        level: level_id(w.level()).into(),
                        resets: w.resets_at.map(mothr_core::format_reset),
                        amount: match (w.used, w.limit) {
                            (Some(a), Some(b)) => Some(format!("{} / {}", trim_num(a), trim_num(b))),
                            _ => None,
                        },
                        detail: w.detail.clone(),
                    })
                    .collect();
                UsageView {
                    agent: agent_ref(u.provider.agent()),
                    provider_name: match mothr_core::account_label(&self.accounts, u.provider.agent(), u.account.as_deref()) {
                        Some(account) => format!("{} · {account}", u.provider.display_name()),
                        None => u.provider.display_name().into(),
                    },
                    plan: u.plan.clone(),
                    error: u.error.clone(),
                    worst_fraction: u.windows.iter().map(|w| w.used_fraction).fold(0.0, f32::max),
                    level: level_id(u.worst_level()).into(),
                    updated_label: relative_time(u.updated_at, Utc::now()),
                    windows,
                }
            })
            .collect();
        out.sort_by(|a, b| (&a.agent.id, &a.provider_name).cmp(&(&b.agent.id, &b.provider_name)));
        out
    }
}

// ---------------------------------------------------------------------------------------------
// Helpers

pub fn agent_ref(k: AgentKind) -> AgentRef {
    AgentRef {
        id: k.id().into(),
        name: k.display_name().into(),
        short_name: k.short_name().into(),
        color: k.accent(),
        monogram: k.monogram().into(),
    }
}

/// The account the open workspace (the first until one is chosen) uses.
fn active_account(workspaces: &[mothr_core::Workspace], active: Option<mothr_core::WorkspaceId>) -> Option<mothr_core::AccountId> {
    workspaces.iter().find(|w| Some(w.id) == active).or(workspaces.first())?.account.clone()
}

fn draft_view(d: &mothr_core::Draft, now: DateTime<Utc>) -> DraftView {
    let line = d.text.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or("");
    let line = line.trim_start_matches('#').trim();
    let mut preview: String = line.chars().take(80).collect();
    if line.chars().count() > 80 {
        preview.push('…');
    }
    let place = match &d.project {
        _ if d.general => "General".to_string(),
        Some(p) if d.extra_projects.is_empty() => p.name.clone(),
        Some(p) => format!("{} +{}", p.name, d.extra_projects.len()),
        None => String::new(),
    };
    DraftView {
        id: d.id.to_string(),
        text: d.text.clone(),
        preview,
        agent: d.agent.map(agent_ref),
        model: d.model.clone(),
        effort: d.effort.clone(),
        context: d.context.clone(),
        account: d.account.clone(),
        project_path: if d.general { Some(String::new()) } else { d.project.as_ref().map(|p| p.path.display().to_string()) },
        place,
        general: d.general,
        attachments: d.attachments.len() as u32,
        updated_label: relative_time(d.updated_at, now),
    }
}

/// `mode` as `agent` presents it: its own name and description.
pub fn mode_option(agent: AgentKind, mode: PermissionMode) -> ModeOption {
    let spec = agent.mode_spec(mode);
    ModeOption { id: spec.mode.id().into(), label: spec.label.into(), description: spec.description.into(), dangerous: spec.mode.is_dangerous() }
}

fn project_view(p: &ProjectRef) -> ProjectView {
    ProjectView {
        path: p.path.display().to_string(),
        name: p.name.clone(),
        display_path: desktop_path(&p.path.display().to_string()),
        pinned: p.pinned,
        branch: p.git_branch.clone(),
        tags: p.tags.iter().filter(|t| *t != "git").cloned().collect(),
        name_indices: vec![],
    }
}

pub fn hit_view(h: &mothr_core::ProjectHit) -> ProjectView {
    let mut v = project_view(&h.project);
    if !h.display_path.is_empty() {
        v.display_path = h.display_path.clone();
    }
    v.name_indices = h.name_indices.clone();
    v
}

pub fn dir_view(l: mothr_core::DirListing) -> DirView {
    DirView {
        path: l.path,
        entries: l
            .entries
            .into_iter()
            .map(|e| FileEntryView {
                size_label: if e.dir { String::new() } else { mothr_core::format_size(e.size) },
                markdown: !e.dir && mothr_core::is_markdown_name(&e.name),
                name: e.name,
                path: e.path,
                dir: e.dir,
            })
            .collect(),
        truncated: l.truncated,
        readme: l.readme,
    }
}

pub fn file_view(f: mothr_core::FileContent) -> FileView {
    FileView {
        name: f.name().to_string(),
        size_label: mothr_core::format_size(f.size),
        markdown: f.is_markdown(),
        line_count: f.text.as_deref().map_or(0, |t| t.lines().count() as u32),
        path: f.path,
        language: f.language,
        text: f.text,
        truncated: f.truncated,
    }
}

/// A finder hit, with the match indices moved from the whole path onto the file name.
pub fn file_hit_view(h: mothr_core::FileHit) -> FileHitView {
    let folder = mothr_core::parent_path(&h.path).to_string();
    let name = mothr_core::file_name(&h.path).to_string();
    let offset = if folder.is_empty() { 0 } else { folder.chars().count() as u32 + 1 };
    FileHitView {
        name_indices: h.indices.iter().filter(|&&i| i >= offset).map(|i| i - offset).collect(),
        path: h.path,
        name,
        folder,
    }
}

fn chat_status(s: &SessionStatus) -> ChatStatus {
    match s {
        SessionStatus::Starting => ChatStatus::Starting,
        SessionStatus::Idle => ChatStatus::Ready,
        SessionStatus::Working => ChatStatus::Working,
        SessionStatus::NeedsInput => ChatStatus::NeedsYou,
        SessionStatus::Error(_) => ChatStatus::Error,
        SessionStatus::Ended => ChatStatus::Ended,
    }
}

/// Where a live subagent sits in its orchestrator's list: waiting on the user, busy, then idle.
fn subagent_rank(s: &SessionStatus) -> u8 {
    match s {
        SessionStatus::NeedsInput => 0,
        SessionStatus::Starting | SessionStatus::Working => 1,
        _ => 2,
    }
}

fn level_name(l: NoticeLevel) -> &'static str {
    match l {
        NoticeLevel::Info => "info",
        NoticeLevel::Warning => "warning",
        NoticeLevel::Error => "error",
    }
}

fn level_id(l: UsageLevel) -> &'static str {
    match l {
        UsageLevel::Ok => "ok",
        UsageLevel::Warn => "warn",
        UsageLevel::Critical => "critical",
        UsageLevel::Exhausted => "exhausted",
    }
}

fn trim_num(n: f64) -> String {
    if n.fract() == 0.0 { format!("{n:.0}") } else { format!("{n:.1}") }
}

/// The latest line worth showing under a chat's title.
fn preview(s: &SessionState) -> String {
    for e in s.entries.iter().rev() {
        let text = match e {
            Entry::Permission(p) if p.resolved.is_none() => return format!("Waiting: {}", p.title),
            Entry::Question(q) if q.answers.is_none() => {
                return q.questions.first().map(|x| x.question.clone()).unwrap_or_else(|| "Question".into());
            }
            Entry::Assistant { text, .. } | Entry::User { text, .. } => text,
            Entry::Tool(t) => &t.title,
            _ => continue,
        };
        let line = text.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or("");
        if !line.is_empty() {
            return clip(&line.replace(['#', '*', '`'], ""), 120);
        }
    }
    String::new()
}

fn clip(s: &str, max: usize) -> String {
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

fn tool_kind(k: ToolKind) -> &'static str {
    match k {
        ToolKind::Read => "read",
        ToolKind::Edit => "edit",
        ToolKind::Delete => "delete",
        ToolKind::Move => "move",
        ToolKind::Search => "search",
        ToolKind::Execute => "execute",
        ToolKind::Think => "think",
        ToolKind::Fetch => "fetch",
        ToolKind::Task => "task",
        ToolKind::Other => "other",
    }
}

/// The runs of finished tool calls in `entries` (whose views are `views`) that fold.
pub fn steps_views(entries: &[Entry], views: &[EntryView]) -> Vec<StepsView> {
    mothr_core::fold_steps(entries)
        .into_iter()
        .filter_map(|f| match f {
            mothr_core::Fold::Steps(s) => Some(s),
            mothr_core::Fold::Entry(_) => None,
        })
        .map(|s| {
            let (mut added, mut removed) = (0, 0);
            for v in &views[s.entries.clone()] {
                if let EntryView::Tool { added: a, removed: r, .. } = v {
                    added += a;
                    removed += r;
                }
            }
            StepsView { id: s.id, first: s.entries.start as u32, count: s.entries.len() as u32, label: s.counts.label(), added, removed }
        })
        .collect()
}

/// The views of a transcript. A permission request says what its tool call would do, so that
/// call is `covered` (the phone doesn't show it) until the request is answered.
pub fn entry_views(entries: &[Entry]) -> Vec<EntryView> {
    let waiting: std::collections::HashSet<&str> = entries
        .iter()
        .filter_map(|e| match e {
            Entry::Permission(p) if p.resolved.is_none() => p.tool_call_id.as_deref(),
            _ => None,
        })
        .collect();
    entries
        .iter()
        .map(|e| {
            let mut view = entry_view(e);
            if let EntryView::Tool { id, covered, .. } = &mut view {
                *covered = waiting.contains(id.as_str());
            }
            view
        })
        .collect()
}

pub fn entry_view(e: &Entry) -> EntryView {
    match e {
        Entry::User { id, text, attachments, at, .. } => EntryView::User {
            id: id.clone(),
            text: text.clone(),
            images: attachments.iter().filter_map(|a| stored_image(&a.path)).collect(),
            at_ms: at.timestamp_millis(),
        },
        Entry::Assistant { id, text, streaming } => EntryView::Assistant { id: id.clone(), text: text.clone(), streaming: *streaming },
        Entry::Thinking { id, text, streaming } => EntryView::Thinking { id: id.clone(), text: text.clone(), streaming: *streaming },
        Entry::Tool(t) => {
            let (mut added, mut removed) = (0u32, 0u32);
            let mut diff = String::new();
            for d in &t.diffs {
                let old = d.old_text.as_deref().unwrap_or("");
                let td = similar::TextDiff::from_lines(old, &d.new_text);
                if t.diffs.len() > 1 {
                    diff.push_str(&format!("── {}\n", d.path.display()));
                }
                for change in td.iter_all_changes() {
                    let sign = match change.tag() {
                        similar::ChangeTag::Insert => {
                            added += 1;
                            '+'
                        }
                        similar::ChangeTag::Delete => {
                            removed += 1;
                            '-'
                        }
                        similar::ChangeTag::Equal => continue,
                    };
                    if diff.len() < MAX_OUTPUT {
                        diff.push(sign);
                        diff.push_str(change.value().trim_end_matches('\n'));
                        diff.push('\n');
                    }
                }
            }
            EntryView::Tool {
                id: t.id.clone(),
                title: t.title.clone(),
                kind: tool_kind(t.kind).into(),
                status: match t.status {
                    ToolStatus::Pending => ToolState::Pending,
                    ToolStatus::Running => ToolState::Running,
                    ToolStatus::Completed => ToolState::Done,
                    ToolStatus::Failed if t.declined => ToolState::Declined,
                    ToolStatus::Failed => ToolState::Failed,
                },
                input: t.input.clone(),
                output: t.output.as_deref().filter(|o| !o.trim().is_empty()).map(|o| clip(o, MAX_OUTPUT)),
                added,
                removed,
                diff: (!diff.is_empty()).then_some(diff),
                covered: false,
            }
        }
        Entry::Plan { id, items } => EntryView::Plan {
            id: id.clone(),
            items: items
                .iter()
                .map(|i| PlanItemView {
                    content: i.content.clone(),
                    status: match i.status {
                        PlanStatus::Pending => "pending",
                        PlanStatus::InProgress => "in_progress",
                        PlanStatus::Completed => "completed",
                    }
                    .into(),
                })
                .collect(),
        },
        Entry::Permission(p) => EntryView::Permission {
            id: p.id.clone(),
            title: p.title.clone(),
            detail: p.detail.clone(),
            options: p
                .options
                .iter()
                .map(|o| PermissionChoice {
                    id: o.id.clone(),
                    label: o.label.clone(),
                    allow: matches!(o.kind, PermissionOptionKind::AllowOnce | PermissionOptionKind::AllowAlways),
                    always: matches!(o.kind, PermissionOptionKind::AllowAlways | PermissionOptionKind::RejectAlways),
                })
                .collect(),
            resolved: p.resolved.as_ref().map(|r| {
                p.options.iter().find(|o| &o.id == r).map(|o| o.label.clone()).unwrap_or_else(|| r.clone())
            }),
        },
        Entry::Question(q) => EntryView::Question {
            id: q.id.clone(),
            questions: q
                .questions
                .iter()
                .map(|x| QuestionView {
                    header: x.header.clone(),
                    question: x.question.clone(),
                    options: x
                        .options
                        .iter()
                        .map(|o| QuestionChoice { label: o.label.clone(), description: o.description.clone() })
                        .collect(),
                    multi_select: x.multi_select,
                })
                .collect(),
            answers: q.answers.clone(),
        },
        Entry::Notice { id, level, text } => EntryView::Notice { id: id.clone(), level: level_name(*level).into(), text: text.clone() },
        Entry::Image { id, path, .. } => EntryView::Image {
            id: id.clone(),
            name: stored_image(path),
            label: format!("Image: {}", file_name(path)),
        },
        Entry::Artifact { id, title, kind, versions, url, .. } => EntryView::Artifact {
            id: id.clone(),
            title: title.clone(),
            kind: serde_json::to_value(kind).ok().and_then(|v| v.as_str().map(str::to_string)).unwrap_or_else(|| "other".into()),
            versions: versions.len() as u32,
            formats: kind.formats().iter().map(|f| ArtifactFormatView { id: f.id().into(), label: f.label(*kind).into() }).collect(),
            url: url.clone(),
        },
        Entry::TurnEnd { id, stop_reason, duration_ms, cost_usd } => {
            let mut parts = Vec::new();
            if let Some(ms) = duration_ms {
                let s = *ms as f64 / 1000.0;
                parts.push(if s >= 60.0 { format!("{}m {}s", (s / 60.0) as u64, (s % 60.0) as u64) } else { format!("{s:.1}s") });
            }
            if let Some(c) = cost_usd {
                parts.push(format!("${c:.3}"));
            }
            parts.extend(mothr_core::session::stop_reason_label(stop_reason));
            EntryView::TurnEnd { id: id.clone(), summary: parts.join(" · ") }
        }
    }
}

/// The last part of a desktop path, split on either separator: the desktop may be Windows,
/// and the phone's `Path` only knows `/`.
fn file_name(path: &std::path::Path) -> String {
    let s = path.to_string_lossy();
    s.rsplit(['/', '\\']).next().unwrap_or_default().to_string()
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

/// The settings a new chat on `model` can pick (see [`mothr_core::model_settings`]).
pub fn settings_view(models: &[ModelInfo], model: Option<&str>) -> ModelSettings {
    let (efforts, contexts) = model_settings(models, model);
    ModelSettings { efforts: effort_options(&efforts), contexts: context_options(&contexts) }
}

fn effort_options(efforts: &[String]) -> Vec<ChoiceOption> {
    efforts.iter().map(|e| ChoiceOption { id: e.clone(), label: mothr_core::effort_label(e) }).collect()
}

fn context_options(contexts: &[ChoiceInfo]) -> Vec<ChoiceOption> {
    contexts.iter().map(|c| ChoiceOption { id: c.id.clone(), label: c.label.clone() }).collect()
}

fn model_options(models: &[ModelInfo]) -> Vec<ModelOption> {
    models
        .iter()
        .map(|m| ModelOption {
            id: m.id.clone(),
            name: m.name.clone(),
            description: m.description.clone(),
            efforts: effort_options(&m.efforts),
            contexts: context_options(&m.contexts),
            unsupported_modes: m.unsupported_modes.iter().map(|p| p.id().to_string()).collect(),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use mothr_core::{SessionEvent, SessionMeta};

    #[test]
    fn images_are_named_by_their_stored_file() {
        use std::path::Path;
        assert_eq!(stored_image(Path::new("/home/u/.local/share/mothr/data/images/ab12.png")).as_deref(), Some("ab12.png"));
        // A Windows desktop sends backslashes.
        assert_eq!(stored_image(Path::new(r"C:\Users\u\AppData\mothr\images\shot.JPG")).as_deref(), Some("shot.JPG"));
        assert_eq!(stored_image(Path::new("/home/u/project/out.png")), None);
        assert_eq!(stored_image(Path::new("/x/images/notes.txt")), None);
        assert_eq!(stored_image(Path::new("/x/images/.hidden.png")), None);
        let art = Entry::Artifact { id: "a".into(), title: "Deck".into(), kind: mothr_core::ArtifactKind::Slides, path: "/p/deck.md".into(), versions: vec![], at: chrono::Utc::now(), url: None };
        let EntryView::Artifact { kind, formats, .. } = entry_view(&art) else { panic!("not an artifact") };
        assert_eq!(kind, "slides");
        assert_eq!(formats.iter().map(|f| f.id.as_str()).collect::<Vec<_>>(), ["pdf", "pptx", "html", "source"]);
        let link = mothr_core::link_entry(&mothr_core::ClaudeLink { url: "https://claude.ai/artifact/x".into(), title: Some("Card".into()) });
        let EntryView::Artifact { kind, formats, url, .. } = entry_view(&link) else { panic!("not an artifact") };
        assert_eq!((kind.as_str(), formats.len(), url.as_deref()), ("link", 0, Some("https://claude.ai/artifact/x")));
        let e = entry_view(&Entry::Image { id: "i".into(), path: "/home/u/project/plot.png".into(), mime: None });
        assert_eq!(e, EntryView::Image { id: "i".into(), name: None, label: "Image: plot.png".into() });
    }

    #[test]
    fn each_agent_lists_its_own_modes_and_where_a_new_chat_starts() {
        let mut st = store(vec![]);
        let agents = st.agents();
        let modes = |st: &Store, k: AgentKind| {
            let a = st.agents().into_iter().find(|a| a.agent.id == k.id()).unwrap();
            (a.modes.iter().map(|m| m.label.clone()).collect::<Vec<_>>(), a.default_mode)
        };
        assert_eq!(agents.len(), AgentKind::ALL.len());
        assert_eq!(modes(&st, AgentKind::ClaudeCode).0, ["Manual", "Accept edits", "Plan", "Auto", "Bypass Permissions"]);
        assert_eq!(modes(&st, AgentKind::Copilot).0, ["Agent", "Plan", "Assisted", "Allow All", "Autopilot"]);
        assert_eq!(modes(&st, AgentKind::Copilot).1, "ask");
        // The desktop says where each agent's next chat starts; a mode the agent lacks maps to its nearest.
        st.apply_event(HubEvent::NewChatModes {
            modes: [(AgentKind::Copilot, PermissionMode::Plan), (AgentKind::OpenCode, PermissionMode::AllowAll)].into(),
        });
        assert_eq!(modes(&st, AgentKind::Copilot).1, "plan");
        assert_eq!(modes(&st, AgentKind::OpenCode).1, "ask");
        let danger: Vec<_> = st.agents().into_iter().flat_map(|a| a.modes).filter(|m| m.dangerous).map(|m| m.label).collect();
        assert!(danger.contains(&"Bypass Permissions".to_string()) && danger.contains(&"Autopilot".to_string()));
    }

    #[test]
    fn two_accounts_keep_their_own_limits_and_models() {
        use mothr_core::{AgentAccount, MAIN_ACCOUNT, Provider, ProviderUsage, Workspace};
        const CLAUDE: AgentKind = AgentKind::ClaudeCode;
        let model = |id: &str| ModelInfo { id: id.into(), name: id.into(), ..Default::default() };
        let main = AgentAccount { email: Some("me@home.org".into()), ..AgentAccount::new(MAIN_ACCOUNT, CLAUDE, "") };
        let work = AgentAccount { models: vec![model("work-model")], signed_in: Some(true), ..AgentAccount::new("a1", CLAUDE, "Work") };
        let usage = |account: Option<&str>| ProviderUsage { account: account.map(Into::into), ..ProviderUsage::new(Provider::Anthropic, "test") };
        let mut chat = session("Ship it", SessionStatus::Idle);
        chat.meta.account = Some("a1".into());
        let mut st = Store::default();
        st.load(HubSnapshot {
            sessions: vec![chat],
            accounts: vec![main.clone()],
            agent_models: [(CLAUDE, vec![model("main-model")])].into(),
            usage: vec![usage(None)],
            workspaces: vec![Workspace { account: Some("a1".into()), ..Workspace::new("Work") }],
            ..Default::default()
        });
        let claude = |st: &Store| st.agents().into_iter().find(|a| a.agent.id == CLAUDE.id()).unwrap();
        let names = |st: &Store| st.usage().into_iter().map(|u| u.provider_name).collect::<Vec<_>>();
        // With one there is nothing to choose, and nothing says which it is.
        assert!(claude(&st).accounts.is_empty());
        assert_eq!((names(&st), claude(&st).default_account.as_str()), (vec!["Claude".to_string()], MAIN_ACCOUNT));

        st.apply_event(HubEvent::Accounts { accounts: vec![main.clone(), work] });
        st.apply_event(HubEvent::Usage { usage: usage(Some("a1")) });
        assert_eq!(names(&st), ["Claude · Work", "Claude · me@home.org"]);
        let view = claude(&st);
        assert_eq!(view.default_account, "a1");
        assert_eq!(view.accounts.iter().map(|a| (a.label.as_str(), a.models[0].id.as_str())).collect::<Vec<_>>(), [("me@home.org", "main-model"), ("Work", "work-model")]);

        // Removed: its limits go with it, and its chat says so.
        st.apply_event(HubEvent::Accounts { accounts: vec![main] });
        assert_eq!(names(&st), ["Claude"]);
        let label = st.groups("").into_iter().flat_map(|g| g.chats).map(|c| c.account).collect::<Vec<_>>();
        assert_eq!(label, [Some("Removed account".to_string())]);
    }

    fn session(title: &str, status: SessionStatus) -> SessionState {
        let mut m = SessionMeta::new(AgentKind::ClaudeCode, SessionKind::Chat, "/home/u/proj".into(), PermissionMode::Ask);
        m.title = title.into();
        m.status = status;
        SessionState::new(m)
    }

    fn store(sessions: Vec<SessionState>) -> Store {
        let mut st = Store::default();
        st.load(HubSnapshot { sessions, ..Default::default() });
        st
    }

    #[test]
    fn server_messages_parse_and_stream_through_the_shared_reducer() {
        let s = session("Fix bug", SessionStatus::Working);
        let id = s.meta.id;
        let mut st = Store::default();
        let snap = serde_json::json!({ "type": "snapshot", "data": HubSnapshot { sessions: vec![s], ..Default::default() } });
        st.apply_msg(serde_json::from_value(snap).unwrap());
        for d in ["Hel", "lo **there**"] {
            let ev = HubEvent::Session { id, event: SessionEvent::AppendText { entry_id: "a1".into(), thinking: false, delta: d.into() } };
            let msg = serde_json::json!({ "type": "event", "data": ev });
            assert_eq!(st.apply_msg(serde_json::from_value(msg).unwrap()), Some(id));
        }
        let d = st.detail(id).unwrap();
        assert!(matches!(&d.entries[0], EntryView::Assistant { text, streaming: true, .. } if text == "Hello **there**"));
        assert_eq!(d.summary.preview, "Hello there");
        let ack: ServerMsg = serde_json::from_str(r#"{"type":"ack","id":3,"ok":true}"#).unwrap();
        assert_eq!(st.apply_msg(ack), None);
    }

    #[test]
    fn transcripts_are_asked_for_once_and_survive_reconnects() {
        let mut full = session("Long", SessionStatus::Idle);
        let id = full.meta.id;
        let say = |s: &mut SessionState, id: &str| {
            s.apply(&SessionEvent::Upsert { entry: Entry::Assistant { id: id.into(), text: id.into(), streaming: false } });
        };
        say(&mut full, "a1");
        say(&mut full, "a2");
        let outline = |s: &SessionState| ServerMsg::Snapshot { data: Box::new(HubSnapshot { sessions: vec![s.outline()], ..Default::default() }), computer: None, on_demand: true };
        let ids = |st: &Store| st.detail(id).map(|d| (d.loading, d.entries.len())).unwrap();

        let mut st = Store::default();
        st.apply_msg(outline(&full));
        assert_eq!(st.next_request(), None, "nothing is open");
        st.open(id);
        let newest = Some(PageRequest { session_id: id, before: None });
        assert_eq!((st.next_request(), st.next_request()), (newest.clone(), None));
        assert_eq!(ids(&st), (true, 0));
        // The newest page, then the one above it when it's asked for.
        let page = |s: &SessionState, from: usize, to: usize, newest: bool| ServerMsg::Transcript {
            session_id: id,
            state: newest.then(|| Box::new(SessionState { entries: vec![], ..s.clone() })),
            entries: s.entries[from..to].to_vec(),
            unloaded: s.unloaded_before(from),
        };
        let earlier = |st: &Store| st.detail(id).unwrap().has_earlier;
        st.apply_msg(page(&full, 1, 2, true));
        assert!(earlier(&st));
        // An older page nobody waits for is dropped.
        st.apply_msg(page(&full, 0, 1, false));
        assert_eq!(ids(&st), (false, 1));
        let request = Some(PageRequest { session_id: id, before: Some("a2".into()) });
        assert_eq!((st.earlier_request(id), st.earlier_request(id)), (request, None));
        st.apply_msg(page(&full, 0, 1, false));
        assert_eq!(st.sessions[&id].entries, full.entries);
        assert!(!earlier(&st));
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
                kind: ToolKind::Execute,
                options: vec![],
                resolved: None,
                diffs: vec![],
            }),
        });
        for _ in 0..2 {
            st.apply_msg(outline(&full));
            assert_eq!(ids(&st), (false, 2));
            assert_eq!(st.attention().len(), 1);
        }
        assert_eq!(st.next_request(), newest);
        // The newest page overlaps what was read before, which stays.
        st.apply_msg(page(&full, 1, 3, true));
        assert_eq!(st.sessions[&id].entries, full.entries);
        assert!(!earlier(&st));

        // A cut above what's held means fetching again.
        st.disconnected();
        st.apply_msg(outline(&full));
        st.pages.drop_previous();
        assert!(st.next_request().is_some());
        st.apply_msg(page(&full, 1, 3, true));
        st.apply_event(HubEvent::Session { id, event: SessionEvent::Truncate { from_entry_id: "a1".into() } });
        assert_eq!(ids(&st), (true, 0));
        assert!(st.next_request().is_some());
    }

    #[test]
    fn smart_groups_order_and_hide_subagents() {
        let pinned = {
            let mut s = session("Pinned one", SessionStatus::Idle);
            s.meta.pinned = true;
            s
        };
        let waiting = session("Needs approval", SessionStatus::NeedsInput);
        let working = session("Busy", SessionStatus::Working);
        let idle = session("Done", SessionStatus::Idle);
        let mut child = session("Sub", SessionStatus::Working);
        child.meta.parent = Some(working.meta.id);
        let st = store(vec![idle, child, working, waiting, pinned]);
        let groups = st.groups("");
        let titles: Vec<_> = groups.iter().map(|g| g.title.as_str()).collect();
        assert_eq!(titles, ["Pinned", "Needs you", "Working", "Today"]);
        let busy = &groups[2].chats[0];
        assert_eq!((busy.subagents_running, busy.subagents_total), (1, 1));
        assert_eq!(st.groups("approv").len(), 1);
        assert_eq!(st.needs_you_count(), 1);
    }

    #[test]
    fn a_chat_lists_its_running_subagents_most_urgent_first() {
        let parent = session("Orchestrator", SessionStatus::Working);
        let pid = parent.meta.id;
        let mut sessions = vec![parent];
        let start = chrono::Utc::now();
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
        let titles: Vec<_> = st.detail(pid).unwrap().subagents.into_iter().map(|s| s.title).collect();
        assert_eq!(titles, ["asking", "new working", "old working", "idle"]);
    }

    #[test]
    fn attention_lists_open_requests_with_quick_replies() {
        use mothr_core::{PermissionOption, PermissionRequest, Question, QuestionOption, QuestionRequest};
        let mut parent = session("Orchestrator", SessionStatus::Working);
        parent.meta.agent = AgentKind::Codex;
        let mut child = session("Sub", SessionStatus::NeedsInput);
        child.meta.parent = Some(parent.meta.id);
        child.entries.push(Entry::Permission(PermissionRequest {
            id: "p1".into(),
            tool_call_id: None,
            title: "Run cargo test".into(),
            detail: Some("cargo test --workspace".into()),
            kind: ToolKind::Execute,
            options: vec![
                PermissionOption { id: "always".into(), label: "Always allow".into(), kind: PermissionOptionKind::AllowAlways },
                PermissionOption { id: "y".into(), label: "Allow".into(), kind: PermissionOptionKind::AllowOnce },
                PermissionOption { id: "n".into(), label: "Deny".into(), kind: PermissionOptionKind::RejectOnce },
            ],
            resolved: None,
            diffs: vec![],
        }));
        let mut asking = session("Pick a db", SessionStatus::NeedsInput);
        let option = |l: &str| QuestionOption { label: l.into(), description: None };
        asking.entries.push(Entry::Question(QuestionRequest {
            id: "q1".into(),
            questions: vec![Question { header: None, question: "Which database?".into(), options: vec![option("Postgres"), option("SQLite")], multi_select: false }],
            answers: None,
        }));
        let mut answered = session("Answered", SessionStatus::NeedsInput);
        answered.entries.push(Entry::Question(QuestionRequest {
            id: "q2".into(),
            questions: vec![Question { header: None, question: "Done?".into(), options: vec![option("Yes")], multi_select: false }],
            answers: Some(vec![vec!["Yes".into()]]),
        }));
        let (pid, cid, aid) = (parent.meta.id, child.meta.id, asking.meta.id);
        let st = store(vec![parent, child, asking, answered]);
        let mut items = st.attention();
        items.sort_by(|a, b| a.entry_id.cmp(&b.entry_id));
        assert_eq!(items.len(), 2);
        let perm = &items[0];
        assert_eq!(perm.kind, AttentionKind::Permission);
        assert_eq!(perm.key, format!("{cid}/p1"));
        assert_eq!(perm.open_path, vec![pid.to_string(), cid.to_string()]);
        assert_eq!(perm.title, "Claude Code needs permission");
        assert_eq!(perm.body, "Run cargo test\ncargo test --workspace");
        let ids: Vec<_> = perm.quick_replies.iter().map(|r| (r.id.as_str(), r.allow)).collect();
        assert_eq!(ids, [("y", true), ("n", false)]);
        let q = &items[1];
        assert_eq!((q.kind, q.chat_id.clone()), (AttentionKind::Question, aid.to_string()));
        assert_eq!(q.body, "Which database?");
        assert_eq!(q.quick_replies.iter().map(|r| r.id.as_str()).collect::<Vec<_>>(), ["Postgres", "SQLite"]);
    }

    #[test]
    fn tool_diffs_count_lines_and_permissions_expose_choices() {
        use mothr_core::{FileDiff, PermissionOption, PermissionRequest, ToolCall};
        let tool = Entry::Tool(ToolCall {
            id: "t".into(),
            name: "Edit".into(),
            title: "Edit lib.rs".into(),
            kind: ToolKind::Edit,
            status: ToolStatus::Completed,
            input: None,
            output: None,
            diffs: vec![FileDiff { path: "lib.rs".into(), old_text: Some("a\nb\n".into()), new_text: "a\nc\nd\n".into(), start_line: None }],
            locations: vec![],
            declined: false,
        });
        match entry_view(&tool) {
            EntryView::Tool { added, removed, diff, .. } => {
                assert_eq!((added, removed), (2, 1));
                assert_eq!(diff.unwrap(), "-b\n+c\n+d\n");
            }
            other => panic!("{other:?}"),
        }
        let perm = Entry::Permission(PermissionRequest {
            id: "p".into(),
            tool_call_id: None,
            title: "Run ls".into(),
            detail: Some("ls -la".into()),
            kind: ToolKind::Execute,
            options: vec![
                PermissionOption { id: "y".into(), label: "Allow".into(), kind: PermissionOptionKind::AllowOnce },
                PermissionOption { id: "n".into(), label: "Deny".into(), kind: PermissionOptionKind::RejectOnce },
            ],
            resolved: Some("y".into()),
            diffs: vec![],
        });
        match entry_view(&perm) {
            EntryView::Permission { options, resolved, .. } => {
                assert!(options[0].allow && !options[1].allow);
                assert_eq!(resolved.as_deref(), Some("Allow"));
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn a_tool_call_is_covered_while_its_permission_waits() {
        use mothr_core::{PermissionOption, PermissionRequest, ToolCall};
        let tool = |id: &str| {
            Entry::Tool(ToolCall {
                id: id.into(),
                name: "Write".into(),
                title: "Write TWO.md".into(),
                kind: ToolKind::Edit,
                status: ToolStatus::Pending,
                input: None,
                output: None,
                diffs: vec![],
                locations: vec![],
                declined: false,
            })
        };
        let perm = |resolved: Option<&str>| {
            Entry::Permission(PermissionRequest {
                id: "p".into(),
                tool_call_id: Some("t1".into()),
                title: "Write TWO.md".into(),
                detail: None,
                kind: ToolKind::Edit,
                options: vec![PermissionOption { id: "y".into(), label: "Allow".into(), kind: PermissionOptionKind::AllowOnce }],
                resolved: resolved.map(Into::into),
                diffs: vec![],
            })
        };
        let covered = |entries: &[Entry]| -> Vec<bool> {
            entry_views(entries).iter().filter_map(|v| if let EntryView::Tool { covered, .. } = v { Some(*covered) } else { None }).collect()
        };
        // Only the call the request is for hides, and only until it is answered.
        assert_eq!(covered(&[tool("t0"), tool("t1"), perm(None)]), [false, true]);
        assert_eq!(covered(&[tool("t0"), tool("t1"), perm(Some("y"))]), [false, false]);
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

