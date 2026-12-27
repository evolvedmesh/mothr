//! Sessions, transcript entries, the events agents emit and the reducer that applies them.
//!
//! The same reducer ([`SessionState::apply`]) runs in the hub, in the GPUI app and (ported
//! to JS) in the remote web client, so every view of a session converges on the same state.

use crate::agent::{AgentKind, PermissionMode};
use crate::usage::ContextUsage;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use uuid::Uuid;

pub type SessionId = Uuid;
pub type EntryId = String;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum SessionKind {
    #[default]
    Chat,
    /// Design-system / UI mockup session rendered on the Mothr canvas.
    Design,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(tag = "state", content = "message", rename_all = "snake_case")]
pub enum SessionStatus {
    #[default]
    Starting,
    Idle,
    Working,
    /// Waiting on a permission decision or question answer from the user.
    NeedsInput,
    Error(String),
    /// Process exited; can be resumed.
    Ended,
}

impl SessionStatus {
    pub fn label(&self) -> &str {
        match self {
            SessionStatus::Starting => "Starting",
            SessionStatus::Idle => "Ready",
            SessionStatus::Working => "Working",
            SessionStatus::NeedsInput => "Needs you",
            SessionStatus::Error(_) => "Error",
            SessionStatus::Ended => "Ended",
        }
    }
    pub fn is_live(&self) -> bool {
        matches!(
            self,
            SessionStatus::Starting | SessionStatus::Idle | SessionStatus::Working | SessionStatus::NeedsInput
        )
    }

    /// Doing something, or waiting for an answer: what a background hub stays alive for. A chat
    /// that is only ready for the next message isn't.
    pub fn is_busy(&self) -> bool {
        matches!(self, SessionStatus::Starting | SessionStatus::Working | SessionStatus::NeedsInput)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct RemoteControlState {
    pub enabled: bool,
    /// URL to continue the session from another device, if the agent reports one.
    pub url: Option<String>,
    pub pending: bool,
    pub error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ModeInfo {
    pub id: String,
    pub name: String,
    pub description: Option<String>,
}

/// One selectable value of a model setting (a context window size, say).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ChoiceInfo {
    pub id: String,
    /// Short label for menus: "200k", "1M".
    pub label: String,
}

impl ChoiceInfo {
    pub fn new(id: impl Into<String>, label: impl Into<String>) -> Self {
        Self { id: id.into(), label: label.into() }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct ModelInfo {
    pub id: String,
    pub name: String,
    pub description: Option<String>,
    /// Reasoning-effort levels this model accepts ("low" … "max"); empty = no such setting.
    #[serde(default)]
    pub efforts: Vec<String>,
    /// Context window sizes this model can run with; empty = a single fixed size.
    #[serde(default)]
    pub contexts: Vec<ChoiceInfo>,
    /// Permission modes the agent offers that this model can't run (Claude's auto mode needs
    /// a model that supports it).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unsupported_modes: Vec<PermissionMode>,
}

impl ModelInfo {
    pub fn new(id: impl Into<String>, name: impl Into<String>, description: Option<String>) -> Self {
        Self { id: id.into(), name: name.into(), description, ..Default::default() }
    }
}

/// The permission modes `agent` offers with `model` (`None`: the agent's default), given the
/// models it reported. A model missing from the list counts as the agent's "default" entry.
pub fn permission_modes(agent: AgentKind, models: &[ModelInfo], model: Option<&str>) -> Vec<PermissionMode> {
    let info = model.and_then(|m| models.iter().find(|x| x.id == m)).or_else(|| models.iter().find(|x| x.id == "default"));
    let unsupported = info.map(|i| i.unsupported_modes.as_slice()).unwrap_or_default();
    agent.supported_modes().into_iter().filter(|m| !unsupported.contains(m)).collect()
}

/// The reasoning levels and context sizes a chat on `model` (`None`: the agent's default) can
/// pick from. A model missing from the list (an id the agent reported but didn't offer) counts
/// as the agent's "default" entry; with no model chosen, the first model that has the setting.
pub fn model_settings(models: &[ModelInfo], model: Option<&str>) -> (Vec<String>, Vec<ChoiceInfo>) {
    let chosen = model.and_then(|m| models.iter().find(|x| x.id == m)).or_else(|| models.iter().find(|x| x.id == "default"));
    let pick = |has: fn(&ModelInfo) -> bool| {
        chosen.filter(|m| has(m)).or_else(|| if model.is_none() { models.iter().find(|m| has(m)) } else { None })
    };
    let efforts = pick(|m| !m.efforts.is_empty()).map(|m| m.efforts.clone()).unwrap_or_default();
    let contexts = pick(|m| !m.contexts.is_empty()).map(|m| m.contexts.clone()).unwrap_or_default();
    (efforts, contexts)
}

/// "xhigh" → "Extra high", for menus.
pub fn effort_label(effort: &str) -> String {
    match effort {
        "xhigh" => "Extra high".into(),
        "none" => "Off".into(),
        other => {
            let mut c = other.chars();
            c.next().map(|f| f.to_uppercase().chain(c).collect()).unwrap_or_default()
        }
    }
}

/// What to call `model` in menus: the name the agent listed it under, else a clean version of
/// its id. Agents often report the full id of the model a chat runs on ("claude-sonnet-5-5")
/// although they list it under an alias ("sonnet").
pub fn model_name(models: &[ModelInfo], model: &str) -> String {
    let bare = model.split_once('[').map_or(model, |(m, _)| m);
    match models.iter().find(|m| m.id == model).or_else(|| models.iter().find(|m| m.id == bare)) {
        // Some agents list a model with no name, under its id.
        Some(m) if m.name != m.id && !m.name.trim().is_empty() => m.name.clone(),
        _ => pretty_model_id(model),
    }
}

/// "claude-sonnet-5-5" → "Sonnet 5.5", "gpt-5.1-codex" → "GPT-5.1-Codex",
/// "google/gemini-2.5-pro" → "Gemini 2.5 Pro".
pub fn pretty_model_id(id: &str) -> String {
    const EFFORTS: [&str; 7] = ["minimal", "low", "medium", "high", "xhigh", "max", "none"];
    // A context suffix ("[1m]") is shown with the context setting.
    let mut id = id.split_once('[').map_or(id, |(m, _)| m).trim();
    // "provider/model", and Codex's "model/effort".
    let mut parts: Vec<&str> = id.split('/').filter(|p| !p.is_empty()).collect();
    if parts.len() > 1 && parts.last().is_some_and(|p| EFFORTS.contains(p)) {
        parts.pop();
    }
    id = parts.last().copied().unwrap_or(id);
    // Bedrock's "us.anthropic.claude-…-v1:0" and Vertex's "claude-…@20250514".
    if let Some(i) = id.find("anthropic.") {
        id = &id[i + "anthropic.".len()..];
    }
    id = id.split_once(['@', ':']).map_or(id, |(m, _)| m);
    let mut tokens: Vec<&str> = id.split(['-', '_', ' ']).filter(|t| !t.is_empty()).collect();
    let digits = |t: &str, n: usize| t.len() == n && t.bytes().all(|b| b.is_ascii_digit());
    // Release dates and tags: "-20250514", "-2025-05-14", "-latest", "-v1".
    loop {
        let n = tokens.len();
        if n > 1 && (digits(tokens[n - 1], 8) || tokens[n - 1] == "latest" || (tokens[n - 1].starts_with('v') && tokens[n - 1].len() > 1 && tokens[n - 1][1..].bytes().all(|b| b.is_ascii_digit()))) {
            tokens.pop();
        } else if n > 3 && digits(tokens[n - 3], 4) && digits(tokens[n - 2], 2) && digits(tokens[n - 1], 2) {
            tokens.truncate(n - 3);
        } else {
            break;
        }
    }
    if tokens.is_empty() {
        return id.to_string();
    }
    let version = |t: &str| !t.is_empty() && t.len() <= 4 && t.bytes().all(|b| b.is_ascii_digit() || b == b'.');
    let capital = |t: &str| {
        let mut c = t.chars();
        c.next().map(|f| f.to_uppercase().chain(c).collect::<String>()).unwrap_or_default()
    };
    let lower: Vec<String> = tokens.iter().map(|t| t.to_ascii_lowercase()).collect();
    match lower[0].as_str() {
        // "claude-opus-4-1" and the older "claude-3-5-sonnet": the family, then its version.
        "claude" => {
            let numbers: Vec<&str> = tokens[1..].iter().copied().filter(|t| version(t)).collect();
            let words: Vec<String> = tokens[1..].iter().filter(|t| !version(t)).map(|t| capital(t)).collect();
            let mut out = if words.is_empty() { "Claude".to_string() } else { words.join(" ") };
            if !numbers.is_empty() {
                out.push(' ');
                out.push_str(&numbers.join("."));
            }
            out
        }
        // OpenAI spells its models with hyphens: "GPT-5.1-Codex-Max".
        "gpt" => std::iter::once("GPT".to_string()).chain(tokens[1..].iter().map(|t| capital(t))).collect::<Vec<_>>().join("-"),
        _ => {
            let mut out: Vec<String> = vec![];
            let mut prev_number = false;
            for t in &tokens {
                let lower = t.to_ascii_lowercase();
                // "o3", "o4-mini": OpenAI keeps these lowercase.
                let reasoning = lower.len() > 1 && lower.starts_with('o') && lower[1..].bytes().all(|b| b.is_ascii_digit());
                // "glm-4-6" → "GLM 4.6"
                if version(t) && !t.contains('.') && t.len() <= 2 && prev_number
                    && let Some(last) = out.last_mut()
                {
                    last.push('.');
                    last.push_str(t);
                    continue;
                }
                prev_number = version(t) && !t.contains('.');
                out.push(match lower.as_str() {
                    "glm" | "gpt" | "llm" => lower.to_uppercase(),
                    _ if reasoning => lower,
                    _ => capital(t),
                });
            }
            out.join(" ")
        }
    }
}

/// Details of a subagent session spawned by an orchestrator chat.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct SubagentInfo {
    /// The orchestrator's tool call that spawned this subagent.
    pub tool_use_id: String,
    /// Agent-side task id (used to stop it).
    pub task_id: Option<String>,
    /// e.g. "general-purpose", "Explore".
    pub agent_type: Option<String>,
    pub prompt: Option<String>,
    #[serde(default)]
    pub tokens: u64,
    #[serde(default)]
    pub tool_uses: u64,
    pub last_tool: Option<String>,
    #[serde(default)]
    pub background: bool,
}

/// Metadata about a session (cheap to clone, used for lists and grouping).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SessionMeta {
    pub id: SessionId,
    pub title: String,
    pub agent: AgentKind,
    pub kind: SessionKind,
    pub project: PathBuf,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    pub status: SessionStatus,
    pub permission_mode: PermissionMode,
    pub model: Option<String>,
    /// Reasoning effort (None = the agent's default).
    #[serde(default)]
    pub effort: Option<String>,
    /// Context window choice, a [`ChoiceInfo::id`] (None = the agent's default).
    #[serde(default)]
    pub context_limit: Option<String>,
    /// The chat has a title of its own (the agent's, Mothr's generated one or the user's), so
    /// Mothr doesn't generate one.
    #[serde(default)]
    pub titled: bool,
    /// The user named the chat: nothing retitles it. Otherwise the agent's own title replaces
    /// whatever the chat was called.
    #[serde(default)]
    pub renamed: bool,
    /// The agent's own session id (for resume / load).
    pub agent_session_id: Option<String>,
    pub pinned: bool,
    /// User-assigned group label; overrides smart grouping when set.
    pub group: Option<String>,
    #[serde(default)]
    pub archived: bool,
    #[serde(default)]
    pub remote_control: RemoteControlState,
    #[serde(default)]
    pub context: ContextUsage,
    #[serde(default)]
    pub unread: bool,
    /// Set on subagent sessions: the orchestrator chat that spawned them.
    #[serde(default)]
    pub parent: Option<SessionId>,
    #[serde(default)]
    pub subagent: Option<SubagentInfo>,
    /// A general chat that isn't tied to a project (runs from the home directory).
    #[serde(default)]
    pub general: bool,
    /// Messages waiting to be sent when the agent finishes its current turn.
    #[serde(default)]
    pub queue: Vec<QueuedPrompt>,
    /// The workspace the chat belongs to (the hub fills it in for chats from older versions).
    #[serde(default)]
    pub workspace: Option<crate::workspace::WorkspaceId>,
    /// More projects the chat works across, besides its primary `project` (the agent's working
    /// directory). The agent may read and edit files in them too.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub extra_projects: Vec<PathBuf>,
    /// The chat's own git worktree of `project`, where the agent runs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worktree: Option<crate::worktree::Worktree>,
    /// The pull request the chat opened (or that Mothr found for its branch).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pr: Option<crate::pr::PullRequest>,
    /// What a design chat makes the design in; unset on chats and on designs from before Claude
    /// Design (those are Mothr design files).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub design_engine: Option<crate::DesignEngine>,
    /// Which of the agent's accounts the chat runs on; None = its main one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account: Option<crate::AccountId>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct QueuedPrompt {
    pub id: String,
    pub text: String,
    #[serde(default)]
    pub attachments: Vec<Attachment>,
}

/// A slash command an agent offers.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct CommandInfo {
    pub name: String,
    #[serde(default)]
    pub description: Option<String>,
    /// Argument hint, e.g. "<file>".
    #[serde(default)]
    pub hint: Option<String>,
    /// A skill from Mothr's library rather than the agent's own command; Mothr expands it
    /// into the prompt, so it works with every agent.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub skill: bool,
}

/// How a prompt sent while the agent is busy should be delivered.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum Delivery {
    /// Send now if idle, otherwise queue until the turn ends.
    #[default]
    Normal,
    /// Redirect the running turn: Claude Code takes the message at its next step; ACP agents are
    /// cut short once no tool call is mid-run, then answer it with their context intact.
    Steer,
    /// Stop the current turn and send immediately.
    Interrupt,
}

impl SessionMeta {
    pub fn new(agent: AgentKind, kind: SessionKind, project: PathBuf, mode: PermissionMode) -> Self {
        let now = Utc::now();
        Self {
            id: Uuid::new_v4(),
            title: match kind {
                SessionKind::Chat => "New chat".into(),
                SessionKind::Design => "New design".into(),
            },
            agent,
            kind,
            project,
            created_at: now,
            updated_at: now,
            status: SessionStatus::Starting,
            permission_mode: mode,
            model: None,
            effort: None,
            context_limit: None,
            titled: false,
            renamed: false,
            agent_session_id: None,
            pinned: false,
            group: None,
            archived: false,
            remote_control: RemoteControlState::default(),
            context: ContextUsage::default(),
            unread: false,
            parent: None,
            subagent: None,
            general: false,
            queue: Vec::new(),
            workspace: None,
            extra_projects: Vec::new(),
            worktree: None,
            pr: None,
            design_engine: None,
            account: None,
        }
    }

    pub fn is_subagent(&self) -> bool {
        self.parent.is_some()
    }

    /// Mid-turn, starting, or waiting on the user.
    pub fn is_busy(&self) -> bool {
        matches!(self.status, SessionStatus::Starting | SessionStatus::Working | SessionStatus::NeedsInput)
    }

    /// The order chat lists show chats in: busy chats first, newest chat first; then the rest by
    /// last activity, most recent first.
    ///
    /// Every event a chat applies bumps `updated_at`, so ordering busy chats by it makes two
    /// streaming chats trade the top spot on each reply. Their creation time holds still until
    /// the turn ends.
    pub fn list_order(a: &SessionMeta, b: &SessionMeta) -> std::cmp::Ordering {
        match (a.is_busy(), b.is_busy()) {
            (true, false) => std::cmp::Ordering::Less,
            (false, true) => std::cmp::Ordering::Greater,
            (true, true) => b.created_at.cmp(&a.created_at).then_with(|| a.id.cmp(&b.id)),
            (false, false) => b.updated_at.cmp(&a.updated_at).then_with(|| a.id.cmp(&b.id)),
        }
    }

    pub fn project_name(&self) -> String {
        if self.general {
            return "General".into();
        }
        folder_name(&self.project)
    }

    /// The primary project's name, and how many more the chat covers: "mothr +2".
    pub fn projects_label(&self) -> String {
        match self.extra_projects.len() {
            0 => self.project_name(),
            n => format!("{} +{n}", self.project_name()),
        }
    }

    /// Every project the chat works in: the primary one first, then the others.
    pub fn projects(&self) -> impl Iterator<Item = &PathBuf> {
        std::iter::once(&self.project).chain(self.extra_projects.iter())
    }

    /// Where the agent, the terminal and the changes panel run: the chat's worktree, else its
    /// primary project.
    pub fn cwd(&self) -> &std::path::Path {
        self.worktree.as_ref().map_or(self.project.as_path(), |w| w.path.as_path())
    }

    /// Whether `path` is one of the chat's projects (or its worktree).
    pub fn has_project(&self, path: &std::path::Path) -> bool {
        self.projects().any(|p| p == path) || self.worktree.as_ref().is_some_and(|w| w.path == path)
    }
}

/// A folder's own name ("mothr" for `~/dev/mothr`).
pub fn folder_name(path: &std::path::Path) -> String {
    path.file_name().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| path.display().to_string())
}

/// Clean up the extra projects of a chat: no duplicates, not the primary, only real folders.
pub fn normalize_extra_projects(primary: &std::path::Path, extra: Vec<PathBuf>) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = vec![];
    for p in extra {
        if p.as_os_str().is_empty() || p == primary || out.contains(&p) || !p.is_dir() {
            continue;
        }
        out.push(p);
    }
    out
}

impl SessionMeta {
    /// A note telling an agent which projects besides its working directory a chat covers.
    pub fn extra_projects_note(extra: &[PathBuf]) -> Option<String> {
        if extra.is_empty() {
            return None;
        }
        let list: Vec<String> = extra.iter().map(|p| format!("- {}", p.display())).collect();
        Some(format!(
            "[Mothr] Besides the working directory, this chat also covers these repos; read and edit files in them as needed:\n{}",
            list.join("\n")
        ))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ToolKind {
    Read,
    Edit,
    Delete,
    Move,
    Search,
    Execute,
    Think,
    Fetch,
    Task,
    Other,
}

impl ToolKind {
    pub fn from_tool_name(name: &str) -> Self {
        let n = name.to_ascii_lowercase();
        if n.contains("read") || n == "ls" || n.contains("view") || n.contains("notebookread") {
            ToolKind::Read
        } else if n.contains("edit") || n.contains("write") || n.contains("patch") || n.contains("multiedit") {
            ToolKind::Edit
        } else if n.contains("grep") || n.contains("glob") || n.contains("search") || n.contains("find") {
            ToolKind::Search
        } else if n.contains("bash") || n.contains("shell") || n.contains("exec") || n.contains("terminal") || n.contains("command") {
            ToolKind::Execute
        } else if n.contains("fetch") || n.contains("web") {
            ToolKind::Fetch
        } else if n.contains("task") || n.contains("agent") {
            ToolKind::Task
        } else if n.contains("delete") || n.contains("remove") {
            ToolKind::Delete
        } else {
            ToolKind::Other
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ToolStatus {
    Pending,
    Running,
    Completed,
    Failed,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct FileDiff {
    pub path: PathBuf,
    /// The text being replaced; `None` when the file is new.
    pub old_text: Option<String>,
    pub new_text: String,
    /// 1-based line of `old_text` in the file, when `old_text` is only part of it.
    #[serde(default)]
    pub start_line: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ToolCall {
    pub id: EntryId,
    pub name: String,
    pub title: String,
    pub kind: ToolKind,
    pub status: ToolStatus,
    /// Pretty input (command line, path, pattern …).
    pub input: Option<String>,
    pub output: Option<String>,
    pub diffs: Vec<FileDiff>,
    pub locations: Vec<PathBuf>,
    /// Never ran: the user stopped the turn or turned the request down. The status stays
    /// `Failed` so older apps still read the message, and the output is a short note ("Not run:
    /// stopped"), not the agent's own rejection text.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub declined: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PlanStatus {
    Pending,
    InProgress,
    Completed,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PlanItem {
    pub content: String,
    pub status: PlanStatus,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PermissionOptionKind {
    AllowOnce,
    AllowAlways,
    RejectOnce,
    RejectAlways,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PermissionOption {
    pub id: String,
    pub label: String,
    pub kind: PermissionOptionKind,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PermissionRequest {
    pub id: EntryId,
    pub tool_call_id: Option<EntryId>,
    pub title: String,
    pub detail: Option<String>,
    pub kind: ToolKind,
    pub options: Vec<PermissionOption>,
    /// Option id chosen, once resolved.
    pub resolved: Option<String>,
    /// The file changes this request would make, for review before they happen.
    #[serde(default)]
    pub diffs: Vec<FileDiff>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct QuestionOption {
    pub label: String,
    pub description: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Question {
    pub header: Option<String>,
    pub question: String,
    pub options: Vec<QuestionOption>,
    pub multi_select: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct QuestionRequest {
    pub id: EntryId,
    pub questions: Vec<Question>,
    /// One answer list per question once answered (labels or free text).
    pub answers: Option<Vec<Vec<String>>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NoticeLevel {
    Info,
    Warning,
    Error,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Attachment {
    pub path: PathBuf,
    pub mime: Option<String>,
}

/// One item in a chat transcript.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Entry {
    User {
        id: EntryId,
        text: String,
        #[serde(default)]
        attachments: Vec<Attachment>,
        at: DateTime<Utc>,
        /// The agent's id for this message (Claude message uuid) — enables edit & rewind.
        #[serde(default)]
        agent_ref: Option<String>,
        /// The agent's id of the last message before this one (resume point when editing).
        #[serde(default)]
        prev_ref: Option<String>,
    },
    Assistant {
        id: EntryId,
        text: String,
        #[serde(default)]
        streaming: bool,
    },
    Thinking {
        id: EntryId,
        text: String,
        #[serde(default)]
        streaming: bool,
    },
    Tool(ToolCall),
    /// An image produced by the agent (or one of its tools), stored under [`images_dir`].
    Image {
        id: EntryId,
        path: PathBuf,
        #[serde(default)]
        mime: Option<String>,
    },
    /// Something the agent made for the user (a document, slides, a page, a picture): the chat
    /// shows a card for it and the side panel opens it. Showing the same file again updates the
    /// entry in place; `versions` lists the copies kept of its earlier states.
    Artifact {
        id: EntryId,
        title: String,
        kind: crate::ArtifactKind,
        /// The file; empty for a link.
        #[serde(default)]
        path: PathBuf,
        #[serde(default)]
        versions: Vec<crate::ArtifactVersion>,
        at: DateTime<Utc>,
        /// A page on the web (kind `link`): a Claude artifact or design the agent published.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        url: Option<String>,
    },
    Plan {
        id: EntryId,
        items: Vec<PlanItem>,
    },
    Permission(PermissionRequest),
    Question(QuestionRequest),
    Notice {
        id: EntryId,
        level: NoticeLevel,
        text: String,
    },
    /// Agent finished a turn.
    TurnEnd {
        id: EntryId,
        stop_reason: String,
        duration_ms: Option<u64>,
        cost_usd: Option<f64>,
    },
}

/// `title` only repeats the start of `prompt`'s first line.
fn echoes(prompt: &str, title: &str) -> bool {
    let t = title.trim().trim_end_matches('…').trim();
    let first = prompt.lines().find(|l| !l.trim().is_empty()).unwrap_or("").trim();
    !t.is_empty() && first.starts_with(t)
}

/// What a remote client knows of the part of a transcript above what it has loaded (see
/// [`SessionState::apply_partial`]).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Unloaded {
    /// The chat's first message, if it is up there: titles are checked against it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub first_prompt: Option<String>,
    /// Entries up there that events can still change.
    #[serde(default)]
    pub changing: Vec<EntryId>,
}

/// Longest line of text an [`SessionState::outline`] keeps, in characters.
const OUTLINE_CHARS: usize = 500;

/// The first line with something on it, newline included, so streamed text added later starts
/// on a line of its own.
fn first_line(text: &str) -> String {
    clip_chars(text.trim_start().split_inclusive('\n').next().unwrap_or(""), OUTLINE_CHARS)
}

fn clip_chars(text: &str, max: usize) -> String {
    text.char_indices().nth(max).map_or(text, |(end, _)| &text[..end]).to_string()
}

impl Entry {
    /// Later events can change it: unanswered, still running or still streaming.
    fn may_change(&self) -> bool {
        match self {
            Entry::Assistant { streaming, .. } | Entry::Thinking { streaming, .. } => *streaming,
            Entry::Tool(t) => matches!(t.status, ToolStatus::Pending | ToolStatus::Running),
            _ => self.is_pending_input(),
        }
    }

    /// Something a chat list can show under the chat's title.
    fn has_headline(&self) -> bool {
        match self {
            Entry::User { text, .. } | Entry::Assistant { text, .. } => !text.trim().is_empty(),
            Entry::Tool(_) => true,
            _ => self.is_pending_input(),
        }
    }

    /// This entry cut down to what [`SessionState::outline`] needs of it.
    fn outline(&self) -> Entry {
        match self {
            Entry::User { id, text, at, .. } => Entry::User { id: id.clone(), text: first_line(text), attachments: vec![], at: *at, agent_ref: None, prev_ref: None },
            Entry::Assistant { id, text, streaming } => Entry::Assistant { id: id.clone(), text: first_line(text), streaming: *streaming },
            Entry::Tool(t) => Entry::Tool(ToolCall {
                id: t.id.clone(),
                name: t.name.clone(),
                title: t.title.clone(),
                kind: t.kind,
                status: t.status,
                input: None,
                output: None,
                diffs: vec![],
                locations: vec![],
                declined: t.declined,
            }),
            Entry::Permission(p) => Entry::Permission(PermissionRequest {
                id: p.id.clone(),
                tool_call_id: p.tool_call_id.clone(),
                title: p.title.clone(),
                detail: p.detail.as_deref().map(|d| clip_chars(d, OUTLINE_CHARS)),
                kind: p.kind,
                options: p.options.clone(),
                resolved: p.resolved.clone(),
                diffs: vec![],
            }),
            other => other.clone(),
        }
    }

    pub fn id(&self) -> &str {
        match self {
            Entry::User { id, .. }
            | Entry::Assistant { id, .. }
            | Entry::Thinking { id, .. }
            | Entry::Plan { id, .. }
            | Entry::Notice { id, .. }
            | Entry::Image { id, .. }
            | Entry::Artifact { id, .. }
            | Entry::TurnEnd { id, .. } => id,
            Entry::Tool(t) => &t.id,
            Entry::Permission(p) => &p.id,
            Entry::Question(q) => &q.id,
        }
    }

    pub fn is_pending_input(&self) -> bool {
        match self {
            Entry::Permission(p) => p.resolved.is_none(),
            Entry::Question(q) => q.answers.is_none(),
            _ => false,
        }
    }
}

/// What a turn end says about how the turn ended: nothing for a normal finish, "Stopped" when
/// the user stopped it, the agent's own reason otherwise.
pub fn stop_reason_label(stop_reason: &str) -> Option<String> {
    match stop_reason {
        "" | "end_turn" | "success" => None,
        "cancelled" => Some("Stopped".into()),
        other => Some(other.replace('_', " ")),
    }
}

pub fn new_entry_id() -> EntryId {
    Uuid::new_v4().simple().to_string()
}

/// Events flowing from an agent driver to every view of a session.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "event", rename_all = "snake_case")]
pub enum SessionEvent {
    /// Agent connected and reported its capabilities.
    Ready {
        agent_session_id: Option<String>,
        model: Option<String>,
        models: Vec<ModelInfo>,
        modes: Vec<ModeInfo>,
    },
    /// Insert or replace an entry with the same id.
    Upsert { entry: Entry },
    /// Append streamed text to an Assistant/Thinking entry (created if missing).
    AppendText {
        entry_id: EntryId,
        thinking: bool,
        delta: String,
    },
    /// Mark streaming entries as done.
    StreamEnd { entry_id: EntryId },
    Status { status: SessionStatus },
    Context { usage: ContextUsage },
    Mode { mode: PermissionMode },
    Model { model: String },
    /// Reasoning effort / context window the session now runs with.
    Options { effort: Option<String>, context: Option<String> },
    Title { title: String },
    RemoteControl { state: RemoteControlState },
    /// The agent acknowledged a user message and told us its ids.
    UserRef { entry_id: EntryId, agent_ref: String, prev_ref: Option<String> },
    /// Drop this entry and everything after it (edit & resend).
    Truncate { from_entry_id: EntryId },
    /// The agent's available slash commands.
    Commands { commands: Vec<CommandInfo> },
    /// Result of reverting file changes for an edit.
    FilesRewound { ok: bool, detail: Option<String> },
    /// The orchestrator spawned a subagent (emitted on the parent session).
    SubagentStarted {
        tool_use_id: String,
        task_id: Option<String>,
        title: String,
        agent_type: Option<String>,
        prompt: Option<String>,
        background: bool,
    },
    SubagentProgress {
        tool_use_id: String,
        tokens: u64,
        tool_uses: u64,
        last_tool: Option<String>,
    },
    /// `status`: "completed", "failed", "killed" or "stopped".
    SubagentFinished { tool_use_id: String, status: String },
    /// Resolution of a permission/question entry (by entry id).
    Resolved {
        entry_id: EntryId,
        choice: Option<String>,
        answers: Option<Vec<Vec<String>>>,
    },
}

/// Full state of one session.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SessionState {
    pub meta: SessionMeta,
    pub entries: Vec<Entry>,
    #[serde(default)]
    pub models: Vec<ModelInfo>,
    #[serde(default)]
    pub modes: Vec<ModeInfo>,
    #[serde(default)]
    pub commands: Vec<CommandInfo>,
}

impl SessionState {
    pub fn new(meta: SessionMeta) -> Self {
        Self {
            meta,
            entries: Vec::new(),
            models: Vec::new(),
            modes: Vec::new(),
            commands: Vec::new(),
        }
    }

    fn first_prompt(&self) -> Option<&str> {
        self.entries.iter().find_map(|e| match e {
            Entry::User { text, .. } => Some(text.as_str()),
            _ => None,
        })
    }

    /// An agent "title" that is just the first message again.
    fn echoes_first_prompt(&self, title: &str) -> bool {
        self.first_prompt().is_some_and(|prompt| echoes(prompt, title))
    }

    fn position(&self, id: &str) -> Option<usize> {
        // Recent entries are touched most; search from the back.
        self.entries.iter().rposition(|e| e.id() == id)
    }

    /// The permission modes this chat can switch to with its current model.
    pub fn permission_modes(&self) -> Vec<PermissionMode> {
        permission_modes(self.meta.agent, &self.models, self.meta.model.as_deref())
    }

    pub fn pending_inputs(&self) -> impl Iterator<Item = &Entry> {
        self.entries.iter().filter(|e| e.is_pending_input())
    }

    /// The chat without its transcript, for a remote client that fetches transcripts as chats
    /// are opened. It stays small however long the chat is, and keeps only what a chat list
    /// shows and what later events depend on: the first message (see [`Self::apply`]'s titles),
    /// unanswered requests (the status) and the latest line.
    pub fn outline(&self) -> SessionState {
        let first = self.entries.iter().position(|e| matches!(e, Entry::User { .. }));
        let latest = self.entries.iter().rposition(Entry::has_headline);
        let entries = self
            .entries
            .iter()
            .enumerate()
            .filter(|(i, e)| e.is_pending_input() || Some(*i) == first || Some(*i) == latest)
            .map(|(_, e)| e.outline())
            .collect();
        SessionState { meta: self.meta.clone(), entries, models: vec![], modes: vec![], commands: vec![] }
    }

    /// What a copy holding only the entries from `start` on has to know about those before
    /// them. `None`: there are none, it has the whole transcript.
    pub fn unloaded_before(&self, start: usize) -> Option<Unloaded> {
        let above = &self.entries[..start.min(self.entries.len())];
        (!above.is_empty()).then(|| Unloaded {
            first_prompt: above.iter().find_map(|e| match e {
                Entry::User { text, .. } => Some(first_line(text)),
                _ => None,
            }),
            changing: above.iter().filter(|e| e.may_change()).map(|e| e.id().to_string()).collect(),
        })
    }

    /// [`Self::apply`] for a remote client's copy that holds only the newer part of the
    /// transcript, with every unanswered request in it. Returns `false` when the event rewrote
    /// history above that part: the entries are dropped, to be fetched again.
    pub fn apply_partial(&mut self, event: &SessionEvent, unloaded: &Unloaded) -> bool {
        match event {
            // News of an entry up there, not a new one.
            SessionEvent::Upsert { entry } if unloaded.changing.iter().any(|id| id == entry.id()) => {}
            SessionEvent::AppendText { entry_id, .. } if unloaded.changing.contains(entry_id) => {}
            // The first message is up there too.
            SessionEvent::Title { title } if unloaded.first_prompt.is_some() => {
                self.meta.updated_at = Utc::now();
                if !self.meta.renamed && !unloaded.first_prompt.as_deref().is_some_and(|p| echoes(p, title)) {
                    self.meta.title = title.clone();
                    self.meta.titled = true;
                }
            }
            // Cut at or above the oldest entry held: nothing to continue from is left.
            SessionEvent::Truncate { from_entry_id } if self.position(from_entry_id).is_none_or(|i| i == 0) => {
                self.entries.clear();
                return false;
            }
            event => {
                self.apply(event);
            }
        }
        true
    }

    /// `self` holds the newest page of a transcript; `before` is an older copy of the same
    /// chat. Puts the entries `before` had above that page back in front of it, if the two
    /// overlap and none of those entries could have changed since. Returns whether it did.
    pub fn keep_earlier(&mut self, mut before: SessionState) -> bool {
        let Some(at) = self.entries.first().and_then(|first| before.position(first.id())) else { return false };
        if before.entries[..at].iter().any(Entry::may_change) {
            return false;
        }
        before.entries.truncate(at);
        before.entries.append(&mut self.entries);
        self.entries = before.entries;
        true
    }

    /// Apply an event. Returns `true` when the transcript (not just metadata) changed.
    pub fn apply(&mut self, event: &SessionEvent) -> bool {
        self.meta.updated_at = Utc::now();
        match event {
            SessionEvent::Ready {
                agent_session_id,
                model,
                models,
                modes,
            } => {
                if agent_session_id.is_some() {
                    self.meta.agent_session_id = agent_session_id.clone();
                }
                if model.is_some() {
                    self.meta.model = model.clone();
                }
                if !models.is_empty() {
                    self.models = models.clone();
                }
                if !modes.is_empty() {
                    self.modes = modes.clone();
                }
                if self.meta.status == SessionStatus::Starting {
                    self.meta.status = SessionStatus::Idle;
                }
                false
            }
            SessionEvent::Upsert { entry } => {
                if let Some(i) = self.position(entry.id()) {
                    self.entries[i] = entry.clone();
                } else {
                    if let Entry::User { text, .. } = entry
                        && self.meta.title.starts_with("New ") {
                            self.meta.title = derive_title(text);
                        }
                    self.entries.push(entry.clone());
                }
                if entry.is_pending_input() {
                    self.meta.status = SessionStatus::NeedsInput;
                }
                true
            }
            SessionEvent::AppendText {
                entry_id,
                thinking,
                delta,
            } => {
                match self.position(entry_id).map(|i| &mut self.entries[i]) {
                    Some(Entry::Assistant { text, streaming, .. })
                    | Some(Entry::Thinking { text, streaming, .. }) => {
                        text.push_str(delta);
                        *streaming = true;
                    }
                    _ => {
                        let entry = if *thinking {
                            Entry::Thinking {
                                id: entry_id.clone(),
                                text: delta.clone(),
                                streaming: true,
                            }
                        } else {
                            Entry::Assistant {
                                id: entry_id.clone(),
                                text: delta.clone(),
                                streaming: true,
                            }
                        };
                        self.entries.push(entry);
                    }
                }
                true
            }
            SessionEvent::StreamEnd { entry_id } => {
                if let Some(i) = self.position(entry_id) {
                    match &mut self.entries[i] {
                        Entry::Assistant { streaming, .. } | Entry::Thinking { streaming, .. } => {
                            *streaming = false
                        }
                        _ => {}
                    }
                }
                true
            }
            SessionEvent::Status { status } => {
                // Never drop "needs input" while something is still pending.
                if *status == SessionStatus::Working && self.pending_inputs().next().is_some() {
                    self.meta.status = SessionStatus::NeedsInput;
                } else {
                    self.meta.status = status.clone();
                }
                if matches!(status, SessionStatus::Idle | SessionStatus::Ended | SessionStatus::Error(_)) {
                    for e in &mut self.entries {
                        if let Entry::Assistant { streaming, .. } | Entry::Thinking { streaming, .. } = e {
                            *streaming = false;
                        }
                    }
                }
                false
            }
            SessionEvent::Context { usage } => {
                self.meta.context = *usage;
                false
            }
            SessionEvent::Mode { mode } => {
                self.meta.permission_mode = *mode;
                false
            }
            SessionEvent::Model { model } => {
                self.meta.model = Some(model.clone());
                false
            }
            SessionEvent::Options { effort, context } => {
                self.meta.effort = effort.clone();
                self.meta.context_limit = context.clone();
                false
            }
            SessionEvent::Title { title } => {
                // The agent's title wins over Mothr's, unless the user named the chat or the agent
                // only echoes the prompt.
                if !self.meta.renamed && !self.echoes_first_prompt(title) {
                    self.meta.title = title.clone();
                    self.meta.titled = true;
                }
                false
            }
            SessionEvent::RemoteControl { state } => {
                self.meta.remote_control = state.clone();
                false
            }
            SessionEvent::SubagentStarted { .. } | SessionEvent::SubagentProgress { .. } | SessionEvent::SubagentFinished { .. } => false,
            SessionEvent::UserRef { entry_id, agent_ref: r, prev_ref: pr } => {
                if let Some(i) = self.position(entry_id)
                    && let Entry::User { agent_ref, prev_ref, .. } = &mut self.entries[i] {
                        *agent_ref = Some(r.clone());
                        *prev_ref = pr.clone();
                    }
                false
            }
            SessionEvent::Truncate { from_entry_id } => {
                if let Some(i) = self.position(from_entry_id) {
                    self.entries.truncate(i);
                }
                true
            }
            SessionEvent::Commands { commands } => {
                self.commands = commands.clone();
                false
            }
            SessionEvent::FilesRewound { .. } => false,
            SessionEvent::Resolved {
                entry_id,
                choice,
                answers,
            } => {
                if let Some(i) = self.position(entry_id) {
                    match &mut self.entries[i] {
                        Entry::Permission(p) => p.resolved = choice.clone().or(Some("dismissed".into())),
                        Entry::Question(q) => q.answers = answers.clone().or(Some(vec![])),
                        _ => {}
                    }
                }
                if self.meta.status == SessionStatus::NeedsInput && self.pending_inputs().next().is_none() {
                    self.meta.status = SessionStatus::Working;
                }
                true
            }
        }
    }
}

/// A short title from the first user message.
pub fn derive_title(text: &str) -> String {
    let line = text.lines().find(|l| !l.trim().is_empty()).unwrap_or("").trim();
    let mut out: String = line.chars().take(60).collect();
    if line.chars().count() > 60 {
        out.push('…');
    }
    if out.is_empty() { "Untitled".into() } else { out }
}

/// Commands flowing from a view (GPUI or remote) to a session driver.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "command", rename_all = "snake_case")]
pub enum SessionCommand {
    Prompt {
        text: String,
        #[serde(default)]
        attachments: Vec<Attachment>,
        #[serde(default)]
        delivery: Delivery,
    },
    Cancel,
    SetMode { mode: PermissionMode },
    SetModel { model: String },
    SetEffort { effort: String },
    SetContext { context: String },
    RespondPermission { entry_id: EntryId, option_id: String },
    AnswerQuestion { entry_id: EntryId, answers: Vec<Vec<String>> },
    SetRemoteControl { enabled: bool },
    /// Revert file changes made since this agent message id (Claude file checkpoints).
    RewindFiles { user_message_id: String },
    /// Stop one subagent of an orchestrator chat.
    StopSubagent { tool_use_id: String },
    /// The projects the chat covers besides its working directory changed (sent by the hub to
    /// drivers that can take them without a restart).
    SetExtraProjects { projects: Vec<PathBuf> },
    /// Mothr's skill library changed (sent by the hub): `/name` expands with these from now on.
    SetSkills { skills: Vec<crate::Skill> },
    Shutdown,
}

#[cfg(test)]
mod tests {
    #[test]
    fn stop_reasons_read_plainly() {
        assert_eq!(stop_reason_label("end_turn"), None);
        assert_eq!(stop_reason_label("success"), None);
        assert_eq!(stop_reason_label("cancelled").as_deref(), Some("Stopped"));
        assert_eq!(stop_reason_label("max_tokens").as_deref(), Some("max tokens"));
    }

    use super::*;

    #[test]
    fn settings_fall_back_to_the_default_model() {
        let mut default = ModelInfo::new("default", "Default", None);
        default.efforts = vec!["low".into(), "high".into()];
        let mut opus = ModelInfo::new("opus", "Opus", None);
        opus.efforts = vec!["low".into(), "high".into(), "max".into()];
        opus.contexts = vec![ChoiceInfo::new("1m", "1M")];
        let haiku = ModelInfo::new("haiku", "Haiku", None);
        let models = vec![default, opus, haiku];
        // A listed model uses its own settings, even when it has none.
        assert_eq!(model_settings(&models, Some("opus")), (vec!["low".into(), "high".into(), "max".into()], vec![ChoiceInfo::new("1m", "1M")]));
        assert_eq!(model_settings(&models, Some("haiku")), (vec![], vec![]));
        // An id the agent reported but didn't list (a full model name) is its default entry.
        assert_eq!(model_settings(&models, Some("claude-opus-5-5")).0, vec!["low".to_string(), "high".into()]);
        // No model: the default entry, else the first model that has the setting.
        let (efforts, contexts) = model_settings(&models, None);
        assert_eq!(efforts, vec!["low".to_string(), "high".into()]);
        assert_eq!(contexts, vec![ChoiceInfo::new("1m", "1M")]);
    }

    #[test]
    fn busy_chats_keep_their_places_while_they_stream() {
        let chat = |status: SessionStatus, created: i64, updated: i64| {
            let mut m = SessionMeta::new(AgentKind::ClaudeCode, SessionKind::Chat, PathBuf::from("/p"), PermissionMode::Ask);
            m.status = status;
            m.created_at = DateTime::from_timestamp(created, 0).unwrap();
            m.updated_at = DateTime::from_timestamp(updated, 0).unwrap();
            m
        };
        let older = chat(SessionStatus::Working, 100, 900);
        let newer = chat(SessionStatus::Working, 200, 800);
        let idle = chat(SessionStatus::Idle, 300, 1000);
        let mut list = vec![idle.clone(), older.clone(), newer.clone()];
        list.sort_by(SessionMeta::list_order);
        assert_eq!(list.iter().map(|m| m.id).collect::<Vec<_>>(), vec![newer.id, older.id, idle.id]);
        // The older chat replies (its `updated_at` jumps ahead): nothing moves.
        list[1].updated_at = DateTime::from_timestamp(2000, 0).unwrap();
        list.sort_by(SessionMeta::list_order);
        assert_eq!(list.iter().map(|m| m.id).collect::<Vec<_>>(), vec![newer.id, older.id, idle.id]);
        // Idle chats go by last activity.
        let recent = chat(SessionStatus::Ended, 50, 1500);
        list.push(recent.clone());
        list.sort_by(SessionMeta::list_order);
        assert_eq!(list.iter().map(|m| m.id).collect::<Vec<_>>(), vec![newer.id, older.id, recent.id, idle.id]);
    }

    #[test]
    fn model_ids_get_clean_names() {
        for (id, name) in [
            ("claude-sonnet-5-5", "Sonnet 5.5"),
            ("claude-opus-4-1-20250805", "Opus 4.1"),
            ("claude-haiku-4-5[1m]", "Haiku 4.5"),
            ("claude-3-5-sonnet-latest", "Sonnet 3.5"),
            ("claude-sonnet-4.5", "Sonnet 4.5"),
            ("us.anthropic.claude-sonnet-4-20250514-v1:0", "Sonnet 4"),
            ("claude-opus-4@20250514", "Opus 4"),
            ("anthropic/claude-sonnet-4-5", "Sonnet 4.5"),
            ("gpt-5.1-codex-max", "GPT-5.1-Codex-Max"),
            ("gpt-5-codex/high", "GPT-5-Codex"),
            ("gpt-4o", "GPT-4o"),
            ("o4-mini", "o4 Mini"),
            ("google/gemini-2.5-pro", "Gemini 2.5 Pro"),
            ("glm-4-6", "GLM 4.6"),
            ("grok-code-fast-1", "Grok Code Fast 1"),
            ("opus", "Opus"),
        ] {
            assert_eq!(pretty_model_id(id), name, "{id}");
        }
    }

    #[test]
    fn listed_models_keep_their_names() {
        let models = vec![
            ModelInfo::new("default", "Default (recommended)", None),
            ModelInfo::new("opus", "Opus", None),
            ModelInfo::new("claude-sonnet-4.5", "claude-sonnet-4.5", None),
        ];
        assert_eq!(model_name(&models, "opus"), "Opus");
        assert_eq!(model_name(&models, "opus[1m]"), "Opus");
        // Listed without a name of its own.
        assert_eq!(model_name(&models, "claude-sonnet-4.5"), "Sonnet 4.5");
        // Reported by its full id, never listed.
        assert_eq!(model_name(&models, "claude-opus-5-5"), "Opus 5.5");
    }

    #[test]
    fn modes_follow_the_chosen_model() {
        let mut haiku = ModelInfo::new("claude-haiku-4-5", "Haiku 4.5", None);
        haiku.unsupported_modes = vec![PermissionMode::Auto];
        let models = vec![ModelInfo::new("default", "Default", None), haiku];
        let all = AgentKind::ClaudeCode.supported_modes();
        assert_eq!(permission_modes(AgentKind::ClaudeCode, &models, None), all);
        assert_eq!(permission_modes(AgentKind::ClaudeCode, &models, Some("claude-opus-5-5")), all);
        let modes = permission_modes(AgentKind::ClaudeCode, &models, Some("claude-haiku-4-5"));
        assert!(!modes.contains(&PermissionMode::Auto) && modes.contains(&PermissionMode::AllowAll));
        assert_eq!(PermissionMode::Auto.closest_in(&modes), PermissionMode::AcceptEdits);
        // Older transcripts have no such field; nothing is left out.
        let old: ModelInfo = serde_json::from_str(r#"{"id":"x","name":"X","description":null}"#).unwrap();
        assert!(old.unsupported_modes.is_empty());
    }

    #[test]
    fn extra_projects_are_deduplicated_and_labelled() {
        let base = std::env::temp_dir().join(format!("mothr-extra-{}", std::process::id()));
        let (a, b) = (base.join("a"), base.join("b"));
        std::fs::create_dir_all(&a).unwrap();
        std::fs::create_dir_all(&b).unwrap();
        let extra = normalize_extra_projects(&a, vec![b.clone(), a.clone(), b.clone(), base.join("missing"), PathBuf::new()]);
        assert_eq!(extra, vec![b.clone()], "no primary, no repeats, only real folders");
        let mut m = SessionMeta::new(AgentKind::ClaudeCode, SessionKind::Chat, a.clone(), PermissionMode::Ask);
        assert_eq!(m.projects_label(), "a");
        m.extra_projects = extra;
        assert_eq!(m.project_name(), "a");
        assert_eq!(m.projects_label(), "a +1");
        assert!(m.has_project(&b) && m.has_project(&a) && !m.has_project(&base));
        let note = SessionMeta::extra_projects_note(&m.extra_projects).unwrap();
        assert!(note.contains(&b.display().to_string()));
        assert!(SessionMeta::extra_projects_note(&[]).is_none());
        // Older transcripts have no list, and an empty one isn't written.
        let json = serde_json::to_string(&SessionMeta::new(AgentKind::ClaudeCode, SessionKind::Chat, a, PermissionMode::Ask)).unwrap();
        assert!(!json.contains("extra_projects"));
        let _ = std::fs::remove_dir_all(&base);
    }

    fn state() -> SessionState {
        SessionState::new(SessionMeta::new(AgentKind::ClaudeCode, SessionKind::Chat, "/tmp".into(), PermissionMode::Ask))
    }

    #[test]
    fn streaming_text_accumulates_and_finishes() {
        let mut s = state();
        for d in ["Hel", "lo"] {
            s.apply(&SessionEvent::AppendText { entry_id: "a".into(), thinking: false, delta: d.into() });
        }
        assert!(matches!(&s.entries[0], Entry::Assistant { text, streaming: true, .. } if text == "Hello"));
        s.apply(&SessionEvent::Status { status: SessionStatus::Idle });
        assert!(matches!(&s.entries[0], Entry::Assistant { streaming: false, .. }));
    }

    #[test]
    fn first_user_message_titles_the_session() {
        let mut s = state();
        s.apply(&SessionEvent::Upsert {
            entry: Entry::User { id: "u".into(), text: "\n  Fix the login bug\nmore".into(), attachments: vec![], at: chrono::Utc::now(), agent_ref: None, prev_ref: None },
        });
        assert_eq!(s.meta.title, "Fix the login bug");
    }

    #[test]
    fn agent_titles_that_echo_the_prompt_are_ignored() {
        let mut s = state();
        s.apply(&SessionEvent::Upsert {
            entry: Entry::User { id: "u".into(), text: "Fix the login bug please".into(), attachments: vec![], at: chrono::Utc::now(), agent_ref: None, prev_ref: None },
        });
        // Mothr's generated title stays when the agent only echoes the prompt…
        s.meta.title = "Login redirect loop".into();
        s.meta.titled = true;
        s.apply(&SessionEvent::Title { title: "Fix the login bug please".into() });
        s.apply(&SessionEvent::Title { title: "Fix the login…".into() });
        assert_eq!(s.meta.title, "Login redirect loop");
        // …and gives way to a title the agent chose.
        s.apply(&SessionEvent::Title { title: "Auth redirect fix".into() });
        assert_eq!(s.meta.title, "Auth redirect fix");
    }

    #[test]
    fn a_renamed_chat_keeps_its_name() {
        let mut s = state();
        s.meta.title = "My login work".into();
        s.meta.titled = true;
        s.meta.renamed = true;
        s.apply(&SessionEvent::Title { title: "Auth redirect fix".into() });
        assert_eq!(s.meta.title, "My login work");
    }

    #[test]
    fn an_agent_title_stops_mothr_titling_the_chat() {
        let mut s = state();
        s.apply(&SessionEvent::Title { title: "Auth redirect fix".into() });
        assert_eq!(s.meta.title, "Auth redirect fix");
        assert!(s.meta.titled && !s.meta.renamed);
    }

    #[test]
    fn options_event_sets_effort_and_context() {
        let mut s = state();
        s.apply(&SessionEvent::Options { effort: Some("high".into()), context: Some("1m".into()) });
        assert_eq!((s.meta.effort.as_deref(), s.meta.context_limit.as_deref()), (Some("high"), Some("1m")));
    }

    #[test]
    fn pending_permission_holds_needs_input_until_resolved() {
        let mut s = state();
        s.apply(&SessionEvent::Upsert {
            entry: Entry::Permission(PermissionRequest {
                id: "p".into(),
                tool_call_id: None,
                title: "Run".into(),
                detail: None,
                kind: ToolKind::Execute,
                options: vec![],
                resolved: None,
                diffs: vec![],
            }),
        });
        assert_eq!(s.meta.status, SessionStatus::NeedsInput);
        // A "working" status must not hide the outstanding request.
        s.apply(&SessionEvent::Status { status: SessionStatus::Working });
        assert_eq!(s.meta.status, SessionStatus::NeedsInput);
        s.apply(&SessionEvent::Resolved { entry_id: "p".into(), choice: Some("allow".into()), answers: None });
        assert_eq!(s.meta.status, SessionStatus::Working);
        assert!(s.pending_inputs().next().is_none());
    }

    #[test]
    fn events_roundtrip_through_json() {
        let e = SessionEvent::AppendText { entry_id: "x".into(), thinking: true, delta: "hm".into() };
        let back: SessionEvent = serde_json::from_str(&serde_json::to_string(&e).unwrap()).unwrap();
        assert_eq!(e, back);
    }

    fn user(id: &str, text: &str) -> Entry {
        Entry::User { id: id.into(), text: text.into(), attachments: vec![], at: chrono::Utc::now(), agent_ref: None, prev_ref: None }
    }

    #[test]
    fn an_outline_is_small_and_follows_events_like_the_chat() {
        let mut full = state();
        full.apply(&SessionEvent::Upsert { entry: user("u1", "Fix the build\nand the tests") });
        for i in 0..50 {
            full.apply(&SessionEvent::Upsert { entry: Entry::Assistant { id: format!("old{i}"), text: "x".repeat(10_000), streaming: false } });
        }
        full.apply(&SessionEvent::Upsert {
            entry: Entry::Permission(PermissionRequest {
                id: "p".into(),
                tool_call_id: None,
                title: "Run tests".into(),
                detail: Some("y".repeat(10_000)),
                kind: ToolKind::Execute,
                options: vec![],
                resolved: None,
                diffs: vec![],
            }),
        });
        full.apply(&SessionEvent::AppendText { entry_id: "a".into(), thinking: false, delta: "\n\nRunning them\n".into() });

        let mut outline = full.outline();
        assert_eq!(outline.entries.iter().map(Entry::id).collect::<Vec<_>>(), ["u1", "p", "a"]);
        assert!(serde_json::to_string(&outline).unwrap().len() < 4_000);

        for event in [
            SessionEvent::AppendText { entry_id: "a".into(), thinking: false, delta: "now".into() },
            SessionEvent::Status { status: SessionStatus::Working },
            SessionEvent::Title { title: "Fix the build".into() },
        ] {
            full.apply(&event);
            outline.apply(&event);
        }
        // Still waiting on the request, and the echoed title was ignored.
        assert_eq!((&outline.meta.status, &outline.meta.title), (&full.meta.status, &full.meta.title));
        assert_eq!(outline.meta.status, SessionStatus::NeedsInput);
        assert!(matches!(&outline.entries[2], Entry::Assistant { text, .. } if text == "Running them\nnow"));
        let resolved = SessionEvent::Resolved { entry_id: "p".into(), choice: Some("ok".into()), answers: None };
        full.apply(&resolved);
        outline.apply(&resolved);
        assert_eq!(outline.meta.status, full.meta.status);
    }

    fn say(id: &str) -> SessionEvent {
        SessionEvent::Upsert { entry: Entry::Assistant { id: id.into(), text: id.into(), streaming: false } }
    }

    fn tool(id: &str, status: ToolStatus) -> SessionEvent {
        SessionEvent::Upsert {
            entry: Entry::Tool(ToolCall { id: id.into(), name: "Bash".into(), title: "Run".into(), kind: ToolKind::Execute, status, input: None, output: None, diffs: vec![], locations: vec![], declined: false }),
        }
    }

    fn ids(s: &SessionState) -> Vec<&str> {
        s.entries.iter().map(Entry::id).collect()
    }

    #[test]
    fn a_partial_transcript_takes_events_like_the_whole_one() {
        let mut full = state();
        full.apply(&SessionEvent::Upsert { entry: user("u1", "Fix the build") });
        full.apply(&tool("slow", ToolStatus::Running));
        for id in ["a1", "u2", "a2"] {
            if id == "u2" {
                full.apply(&SessionEvent::Upsert { entry: user(id, "And the tests") });
            } else {
                full.apply(&say(id));
            }
        }
        let unloaded = full.unloaded_before(3).unwrap();
        assert_eq!(unloaded, Unloaded { first_prompt: Some("Fix the build".into()), changing: vec!["slow".into()] });
        assert_eq!(full.unloaded_before(0), None);
        let mut part = SessionState { entries: full.entries[3..].to_vec(), ..full.clone() };

        for event in [
            tool("slow", ToolStatus::Completed),
            // Echoes the real first message, so it is no title; the next one echoes nothing real.
            SessionEvent::Title { title: "Fix the build".into() },
            say("a3"),
        ] {
            full.apply(&event);
            assert!(part.apply_partial(&event, &unloaded));
        }
        assert_eq!(ids(&part), ["u2", "a2", "a3"]);
        assert_eq!(part.meta.title, full.meta.title);
        let title = SessionEvent::Title { title: "And the tests".into() };
        full.apply(&title);
        assert!(part.apply_partial(&title, &unloaded));
        assert_eq!((part.meta.title.as_str(), full.meta.title.as_str()), ("And the tests", "And the tests"));

        // Cutting inside what's loaded is an ordinary event; cutting above it isn't.
        assert!(part.apply_partial(&SessionEvent::Truncate { from_entry_id: "a3".into() }, &unloaded));
        assert_eq!(ids(&part), ["u2", "a2"]);
        for from in ["u2", "a1"] {
            let mut part = part.clone();
            assert!(!part.apply_partial(&SessionEvent::Truncate { from_entry_id: from.into() }, &unloaded));
            assert!(part.entries.is_empty());
        }
    }

    #[test]
    fn older_entries_are_kept_over_a_new_page_only_when_still_true() {
        let mut full = state();
        for event in [say("a1"), say("a2"), say("a3")] {
            full.apply(&event);
        }
        let had = full.clone();
        full.apply(&say("a4"));
        let page = |from: usize| SessionState { entries: full.entries[from..].to_vec(), ..full.clone() };
        let mut next = page(2);
        assert!(next.keep_earlier(had.clone()));
        assert_eq!(ids(&next), ["a1", "a2", "a3", "a4"]);
        // No overlap: something between the two copies is missing.
        let mut next = page(3);
        assert!(!next.keep_earlier(had.clone()));
        assert_eq!(ids(&next), ["a4"]);
        // An older entry was still running, so it may be out of date.
        let mut running = had.clone();
        running.apply(&tool("a1", ToolStatus::Running));
        assert!(!page(2).keep_earlier(running));
    }

    #[test]
    fn user_refs_and_truncate_support_edit() {
        let mut s = state();
        s.apply(&SessionEvent::Upsert { entry: user("u1", "one") });
        s.apply(&SessionEvent::AppendText { entry_id: "a1".into(), thinking: false, delta: "ok".into() });
        s.apply(&SessionEvent::Upsert { entry: user("u2", "two") });
        s.apply(&SessionEvent::AppendText { entry_id: "a2".into(), thinking: false, delta: "ok".into() });
        s.apply(&SessionEvent::UserRef { entry_id: "u2".into(), agent_ref: "uuid-2".into(), prev_ref: Some("uuid-a1".into()) });
        assert!(matches!(&s.entries[2], Entry::User { agent_ref: Some(r), prev_ref: Some(p), .. } if r == "uuid-2" && p == "uuid-a1"));
        s.apply(&SessionEvent::Truncate { from_entry_id: "u2".into() });
        assert_eq!(s.entries.len(), 2);
        assert_eq!(s.entries.last().map(|e| e.id()), Some("a1"));
    }

    #[test]
    fn image_entries_upsert_and_roundtrip() {
        let mut s = state();
        let img = Entry::Image { id: "i1".into(), path: "/tmp/x.png".into(), mime: Some("image/png".into()) };
        s.apply(&SessionEvent::Upsert { entry: img.clone() });
        s.apply(&SessionEvent::Upsert { entry: img.clone() });
        assert_eq!(s.entries, vec![img.clone()]);
        assert_eq!(img.id(), "i1");
        let back: Entry = serde_json::from_str(&serde_json::to_string(&img).unwrap()).unwrap();
        assert_eq!(back, img);
    }

    #[test]
    fn artifact_entries_update_in_place_and_roundtrip() {
        let mut s = state();
        let art = |title: &str, versions: usize| Entry::Artifact {
            id: "art-1".into(),
            title: title.into(),
            kind: crate::ArtifactKind::Slides,
            path: "/tmp/deck.md".into(),
            versions: (0..versions).map(|i| crate::ArtifactVersion { at: Utc::now(), file: format!("/tmp/{i}.md").into() }).collect(),
            at: Utc::now(),
            url: None,
        };
        assert!(s.apply(&SessionEvent::Upsert { entry: art("Deck", 1) }));
        s.apply(&SessionEvent::Upsert { entry: art("Deck v2", 2) });
        assert_eq!(s.entries.len(), 1);
        assert!(matches!(&s.entries[0], Entry::Artifact { title, versions, .. } if title == "Deck v2" && versions.len() == 2));
        let json = serde_json::to_string(&s.entries[0]).unwrap();
        assert!(json.contains(r#""type":"artifact""#) && json.contains(r#""kind":"slides""#));
        assert_eq!(serde_json::from_str::<Entry>(&json).unwrap(), s.entries[0]);
        // An artifact that was saved without versions still loads.
        let old = r#"{"type":"artifact","id":"a","title":"T","kind":"document","path":"/x.md","at":"2026-01-01T00:00:00Z"}"#;
        assert!(matches!(serde_json::from_str::<Entry>(old), Ok(Entry::Artifact { versions, .. }) if versions.is_empty()));
        // The outline of a long chat keeps it whole.
        assert_eq!(s.entries[0].outline(), s.entries[0]);
    }

    #[test]
    fn image_types_map_to_extensions() {
        assert_eq!(crate::image_ext("image/jpeg"), Some("jpg"));
        assert_eq!(crate::image_ext("image/png"), Some("png"));
        assert_eq!(crate::image_ext("application/pdf"), None);
    }

    #[test]
    fn commands_and_queue_roundtrip() {
        let mut s = state();
        s.apply(&SessionEvent::Commands { commands: vec![CommandInfo { name: "compact".into(), ..Default::default() }] });
        assert_eq!(s.commands.len(), 1);
        s.meta.queue.push(QueuedPrompt { id: "q".into(), text: "later".into(), attachments: vec![] });
        let back: SessionState = serde_json::from_str(&serde_json::to_string(&s).unwrap()).unwrap();
        assert_eq!(back.meta.queue.len(), 1);
        // Older transcripts without the new fields still load.
        let legacy = r#"{"type":"user","id":"x","text":"hi","at":"2026-01-01T00:00:00Z"}"#;
        assert!(serde_json::from_str::<Entry>(legacy).is_ok());
        let cmd: SessionCommand = serde_json::from_str(r#"{"command":"prompt","text":"hi"}"#).unwrap();
        assert!(matches!(cmd, SessionCommand::Prompt { delivery: Delivery::Normal, .. }));
    }

    #[test]
    fn a_declined_tool_is_a_failed_one_older_apps_can_read() {
        let mut s = state();
        s.apply(&tool("w", ToolStatus::Running));
        let SessionEvent::Upsert { entry: Entry::Tool(mut call) } = tool("w", ToolStatus::Failed) else { unreachable!() };
        call.declined = true;
        call.output = Some("Not run: stopped".into());
        s.apply(&SessionEvent::Upsert { entry: Entry::Tool(call.clone()) });
        assert_eq!(s.entries.len(), 1);
        assert!(matches!(&s.entries[0], Entry::Tool(t) if t.declined && t.status == ToolStatus::Failed));
        assert!(!s.entries[0].may_change());
        // On the wire it is one more field; a tool that wasn't declined doesn't carry it.
        let json = serde_json::to_value(&call).unwrap();
        assert_eq!(json["status"], "failed");
        assert_eq!(json["declined"], true);
        assert_eq!(serde_json::from_value::<ToolCall>(json).unwrap(), call);
        call.declined = false;
        let plain = serde_json::to_value(&call).unwrap();
        assert!(plain.get("declined").is_none());
        // A call saved (or sent) before the field existed still loads.
        assert!(!serde_json::from_value::<ToolCall>(plain).unwrap().declined);
    }
}
