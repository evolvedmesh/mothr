//! The hub contract: the single API both the desktop UI and the remote-control server use.

use crate::agent::{AgentInstall, AgentKind, PermissionMode};
use crate::session::{ModelInfo, SessionCommand, SessionEvent, SessionId, SessionKind, SessionMeta, SessionState};
use crate::usage::ProviderUsage;
use crate::workspace::{Workspace, WorkspaceId};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::PathBuf;
use tokio::sync::broadcast;

/// A development project as presented to UIs.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct ProjectRef {
    pub path: PathBuf,
    pub name: String,
    /// Detected stack tags: "rust", "node", "python", "git" …
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default)]
    pub pinned: bool,
    #[serde(default)]
    pub git_branch: Option<String>,
}

impl ProjectRef {
    pub fn from_path(path: PathBuf) -> Self {
        let name = path
            .file_name()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_else(|| path.display().to_string());
        Self { path, name, tags: vec![], pinned: false, git_branch: None }
    }
}

/// A conversation an agent keeps on its own (started in its CLI, another app, or a Mothr chat
/// since deleted) that Mothr can pick up and resume.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PastChat {
    pub agent: AgentKind,
    /// The agent's own session id.
    pub id: String,
    /// The folder the conversation ran in.
    pub cwd: PathBuf,
    pub title: String,
    #[serde(default)]
    pub updated_at: Option<chrono::DateTime<chrono::Utc>>,
    /// The Mothr chat that already carries this conversation, if any.
    #[serde(default)]
    pub chat: Option<SessionId>,
}

/// A fuzzy search hit with the matched character indices into `project.name`/path for highlighting.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ProjectHit {
    pub project: ProjectRef,
    pub score: u32,
    /// Char indices matched in `project.name`.
    #[serde(default)]
    pub name_indices: Vec<u32>,
    /// Char indices matched in `display_path`.
    #[serde(default)]
    pub path_indices: Vec<u32>,
    /// The path as displayed and matched (`~/…`).
    #[serde(default)]
    pub display_path: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum AppCommand {
    NewSession {
        agent: AgentKind,
        kind: SessionKind,
        project: PathBuf,
        mode: PermissionMode,
        #[serde(default)]
        model: Option<String>,
        #[serde(default)]
        effort: Option<String>,
        /// A [`crate::ChoiceInfo::id`] from the model's `contexts`.
        #[serde(default)]
        context: Option<String>,
        #[serde(default)]
        prompt: Option<String>,
        /// Where the chat goes; None = the workspace open on the desktop.
        #[serde(default)]
        workspace: Option<WorkspaceId>,
        /// More projects the chat works across besides `project`, its primary one.
        #[serde(default)]
        extra_projects: Vec<PathBuf>,
        /// Run the chat in a git worktree of its own, on a new branch of `project` (which must
        /// be a git repo). None = in `project` itself.
        #[serde(default)]
        worktree: Option<crate::WorktreeRequest>,
        /// Which of the agent's accounts to run on ([`crate::MAIN_ACCOUNT`] for its own login);
        /// None = the workspace's.
        #[serde(default)]
        account: Option<crate::AccountId>,
    },
    Session {
        id: SessionId,
        command: SessionCommand,
    },
    /// Rewind the conversation to before `entry_id` (a user message) and send `text` instead.
    EditMessage { id: SessionId, entry_id: String, text: String },
    /// Remove a queued message.
    Dequeue { id: SessionId, queue_id: String },
    /// Re-spawn an ended session, resuming the agent's conversation if possible.
    Resume { id: SessionId },
    /// Pick up a conversation the agent keeps on its own (see [`HubApi::past_chats`]) as a Mothr
    /// chat and resume it. A chat that already carries it is resumed instead. Returns the chat.
    ResumePast {
        agent: AgentKind,
        /// The agent's own session id.
        agent_session_id: String,
        project: PathBuf,
        #[serde(default)]
        title: Option<String>,
        /// Where the chat goes; None = the workspace open on the desktop.
        #[serde(default)]
        workspace: Option<WorkspaceId>,
    },
    Rename { id: SessionId, title: String },
    /// Replace the projects a chat works across besides its primary one. A running chat picks
    /// them up from its next message (Claude Code restarts, resuming the conversation).
    SetExtraProjects { id: SessionId, projects: Vec<PathBuf> },
    PinSession { id: SessionId, pinned: bool },
    Archive { id: SessionId, archived: bool },
    SetGroup { id: SessionId, group: Option<String> },
    MarkRead { id: SessionId },
    Delete { id: SessionId },
    /// Remove a chat's worktree folder, and its branch when `delete_branch`. Stops at changes that
    /// aren't committed (and, with `delete_branch`, commits that are nowhere else) unless `force`;
    /// see [`HubApi::worktree_status`]. The chat stays, read-only. Never done by `Delete`.
    RemoveWorktree {
        id: SessionId,
        #[serde(default)]
        delete_branch: bool,
        #[serde(default)]
        force: bool,
    },
    /// Commit changes in a chat's checkout with `message`: everything (`git add -A`) or, with
    /// `paths` (relative to the checkout; a rename names both its paths), only those files.
    GitCommit {
        id: SessionId,
        message: String,
        #[serde(default)]
        paths: Option<Vec<String>>,
    },
    /// Make `name` a new branch from what the chat's checkout has now and switch to it. For a
    /// chat on the repo's main branch, before it commits.
    GitStartBranch { id: SessionId, name: String },
    /// Publish the chat's branch (`git push -u origin <branch>`). Needs `gh` signed in.
    GitPush { id: SessionId },
    /// Open a pull request for the chat's pushed branch with `gh pr create`; the chat keeps it.
    /// `base` None = where the branch started (a worktree's base, else the repo's main branch).
    PrCreate {
        id: SessionId,
        title: String,
        #[serde(default)]
        body: String,
        #[serde(default)]
        base: Option<String>,
        #[serde(default)]
        draft: bool,
    },
    /// Merge the chat's pull request. `method` must be one the repo allows.
    PrMerge { id: SessionId, method: crate::MergeMethod },
    /// After a merge, switch the chat's own checkout (no worktree) to the pull request's base
    /// branch and pull it.
    PrSwitchToBase { id: SessionId },
    /// Look at the chat's pull request (and its git state) now, and keep watching it while the
    /// chat is on screen. Without a pull request yet, looks for one on the chat's branch.
    PrRefresh { id: SessionId },
    /// Draft a commit message or a pull request title and description. Comes back as
    /// [`HubEvent::PrDraft`]. `generate` asks the chat's agent family's small model to write it
    /// from the changes; without it the hub answers at once with what it can fill in itself
    /// (the repo's template, the commit subjects).
    PrDraft {
        id: SessionId,
        what: crate::PrDraftKind,
        #[serde(default)]
        generate: bool,
    },
    /// Send the agent the failing checks and the end of their logs, as a message from the user
    /// (queued while it works). Only ever sent by an explicit action.
    PrFixChecks { id: SessionId },
    /// Send the agent these review threads (ids from [`crate::PrDetails::threads`]), as a
    /// message from the user (queued while it works). Only ever sent by an explicit action.
    PrSendComments { id: SessionId, threads: Vec<String> },
    PinProject { path: PathBuf, pinned: bool },
    /// Add a workspace (the caller picks its id). At most [`crate::MAX_WORKSPACES`].
    CreateWorkspace { workspace: Workspace },
    /// Rename a workspace or change its icon.
    UpdateWorkspace { workspace: Workspace },
    /// Remove a workspace; its chats move to the first one left. The last one can't go.
    DeleteWorkspace { id: WorkspaceId },
    /// Move a workspace to `index` in the order.
    MoveWorkspace { id: WorkspaceId, index: usize },
    /// Move a chat (and its subagents) to another workspace.
    SetWorkspace { id: SessionId, workspace: WorkspaceId },
    /// Remember which workspace the desktop shows; new chats without one go there.
    SelectWorkspace { id: WorkspaceId },
    /// The Claude account new chats in a workspace run on (None = the main one).
    SetWorkspaceAccount {
        id: WorkspaceId,
        #[serde(default)]
        account: Option<crate::AccountId>,
    },
    /// Add an account of `agent` and start signing in to it.
    AddAccount {
        agent: AgentKind,
        #[serde(default)]
        name: String,
    },
    RenameAccount { agent: AgentKind, id: crate::AccountId, name: String },
    /// Sign an account out and forget it. Its chats stay and need another account to go on;
    /// workspaces that used it go back to the main one. The main account can't go.
    RemoveAccount { agent: AgentKind, id: crate::AccountId },
    /// Sign in to an account (again). How it goes comes as [`HubEvent::Accounts`].
    AccountSignIn { agent: AgentKind, id: crate::AccountId },
    /// The code the sign-in page showed.
    AccountSignInCode { agent: AgentKind, id: crate::AccountId, code: String },
    AccountSignInCancel { agent: AgentKind, id: crate::AccountId },
    /// Move a chat to another account of its agent, which goes on with the same conversation.
    /// Only ever done by the user; refused while the chat works.
    SetAccount {
        id: SessionId,
        #[serde(default)]
        account: Option<crate::AccountId>,
    },
    RefreshUsage,
    RescanAgents,
    RescanProjects,
    /// Add skills to Mothr's library (all the skills `source` holds, or the one it names).
    /// Runs in the background; the library comes back as [`HubEvent::Skills`].
    InstallSkills { source: crate::SkillSource },
    /// Fetch a skill again from where it was installed from.
    UpdateSkill { name: String },
    RemoveSkill { name: String },
    /// Offer a skill to agents or not, without removing it.
    SetSkillEnabled { name: String, enabled: bool },
    /// Re-read the library folder (after editing skills by hand).
    RescanSkills,
    /// Start the terminal of a chat (`id` is the chat), in `cwd` or else the chat's primary repo.
    /// A terminal already running is left as it is. Its screen comes as [`HubEvent::Terminal`].
    TerminalOpen {
        id: crate::TerminalId,
        #[serde(default)]
        cwd: Option<PathBuf>,
    },
    /// Type into a terminal: text and the escape sequences keys send.
    TerminalInput { id: crate::TerminalId, data: String },
    /// The size the viewer has room for; the shell follows the last one who typed or resized.
    TerminalResize { id: crate::TerminalId, cols: u16, rows: u16 },
    /// Start the shell again (after it exited, or to start over).
    TerminalRestart { id: crate::TerminalId },
    /// End the shell and forget the terminal.
    TerminalClose { id: crate::TerminalId },
    /// Look at GitHub Actions now instead of at the next poll (and re-check the `gh` sign-in).
    /// With `project`, also start watching that repo, as a view showing it does.
    GithubRefresh {
        #[serde(default)]
        project: Option<PathBuf>,
    },
    /// Sign in to GitHub with `gh auth login --web`. The one-time code comes as
    /// [`HubEvent::GithubAuth`].
    GithubSignIn,
    /// Ask GitHub for the access Mothr is missing (`gh auth refresh`); same flow as sign-in.
    GithubGrantAccess,
    /// Stop waiting for a sign-in.
    GithubCancelAuth,
    /// A client shows what's new in the user's GitHub notifications, so the hub looks there from
    /// now on (until it stops). Sent on every connection of such a client.
    WatchGithubInbox,
    /// The user read these alerts ([`crate::Alert::id`]). Comes back as [`HubEvent::AlertsSeen`].
    SeeAlerts { ids: Vec<String> },
    /// A desktop app (`app` tells it from others) says whether the user is there. They are for the
    /// next `for_secs`, unless it says so again; 0: they left, and it was last used `idle_secs` ago.
    Desk {
        app: String,
        for_secs: u32,
        #[serde(default)]
        idle_secs: u32,
    },
    /// Keep an unsent new chat (create it, or replace the one with this id). An empty draft is
    /// deleted instead. Comes back to every view as [`HubEvent::Draft`].
    SaveDraft { draft: crate::Draft },
    /// Delete a draft. Comes back as [`HubEvent::DraftRemoved`]; saving it again undoes it.
    DeleteDraft { id: crate::DraftId },
    /// Give a file of a chat (see [`HubApi::chat_files`]) a public link to a copy of it as it is
    /// now. Shared already, the copy is made anew under the same link and nothing else changes.
    /// Comes back as [`HubEvent::Shares`].
    ShareFile {
        id: SessionId,
        entry: crate::EntryId,
        /// How long the link works; None = as the settings say.
        #[serde(default)]
        expiry: Option<crate::ShareExpiry>,
        /// Asked for before the file is shown.
        #[serde(default)]
        password: Option<String>,
        /// Offer the file to download, not just to look at.
        #[serde(default = "yes")]
        downloads: bool,
    },
    /// Change what a link allows. What isn't given stays.
    ChangeShare {
        share: String,
        /// Counted from now.
        #[serde(default)]
        expiry: Option<crate::ShareExpiry>,
        /// A new password; an empty one takes it away.
        #[serde(default)]
        password: Option<String>,
        #[serde(default)]
        downloads: Option<bool>,
    },
    /// End a link and delete its copy. The address never works again.
    StopShare { share: String },
    StopAllShares,
    /// Try to get the links online again.
    RetrySharing,
}

fn yes() -> bool {
    true
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[allow(clippy::large_enum_variant)] // Events are moved through channels, never stored in bulk.
pub enum HubEvent {
    SessionCreated { state: Box<SessionState> },
    Session { id: SessionId, event: SessionEvent },
    SessionMeta { meta: SessionMeta },
    SessionRemoved { id: SessionId },
    Usage { usage: ProviderUsage },
    Agents { agents: Vec<AgentInstall> },
    /// The models an agent offers (learned from a session or a startup probe).
    AgentModels { agent: AgentKind, models: Vec<ModelInfo> },
    /// The slash commands an agent offers of its own (learned like its models), so a new chat's
    /// `/` menu has them before the agent has run.
    AgentCommands { agent: AgentKind, commands: Vec<crate::CommandInfo> },
    /// The agents' accounts changed (added, renamed, removed, signed in), or a sign-in moved on.
    Accounts { accounts: Vec<crate::AgentAccount> },
    Projects { pinned: Vec<ProjectRef>, recent: Vec<ProjectRef> },
    /// Project index finished (re)scanning.
    ProjectsIndexed { count: usize },
    Toast { level: crate::session::NoticeLevel, text: String },
    /// The workspaces changed (added, renamed, removed, reordered or selected).
    Workspaces { workspaces: Vec<Workspace>, active: Option<WorkspaceId> },
    /// Mothr's skill library changed, or installs started or finished.
    Skills { skills: Vec<crate::Skill>, installing: Vec<crate::SkillSource> },
    /// A terminal's screen changed (sent at most a few times a second per terminal).
    Terminal { screen: Box<crate::TerminalScreen> },
    /// A terminal was closed.
    TerminalClosed { id: crate::TerminalId },
    /// The `gh` CLI's state changed. Anything but ready also empties the runs of every repo.
    GithubStatus { status: crate::GithubStatus },
    /// The workflow runs of a repo (replaces what was shown for `repo.project`).
    Github { repo: crate::RepoRuns },
    /// A sign-in is waiting for the user in the browser, or finished (`None`).
    GithubAuth { flow: Option<crate::GithubAuthFlow> },
    /// What a chat's pull request and git checkout look like now.
    PrStatus { status: crate::PrStatus },
    /// A commit message or pull request text the hub drafted (see [`AppCommand::PrDraft`]).
    /// `generated`: the agent's small model wrote it; else it is what the hub filled in itself.
    /// `error` says why writing failed (the text is then the fallback, possibly empty).
    PrDraft {
        id: SessionId,
        what: crate::PrDraftKind,
        title: String,
        body: String,
        #[serde(default)]
        generated: bool,
        #[serde(default)]
        error: Option<String>,
    },
    /// A draft was created or changed (by any view).
    Draft { draft: crate::Draft },
    /// A draft was sent or deleted.
    DraftRemoved { id: crate::DraftId },
    /// The permission mode a new chat starts in changed for some agent (a setting, or the mode
    /// last chosen with "remember" on).
    NewChatModes { modes: BTreeMap<AgentKind, PermissionMode> },
    /// The hub changed the settings itself (not for a view that asked for it): the mode last
    /// chosen, remembered. Only the desktop's own connection gets it (the settings hold the
    /// remote token), so remote clients ignore it.
    Settings { settings: Box<crate::Settings> },
    /// Files got or lost a public link, one was opened, or the links went on or off the internet.
    Shares { shares: crate::Shares },
    /// Something happened outside the chats that a device may notify about.
    Alert { alert: crate::Alert },
    /// The user read these, on some device.
    AlertsSeen { ids: Vec<String> },
    /// The user came to a desktop app, or left it.
    Desk { desk: crate::Desk },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct HubSnapshot {
    pub sessions: Vec<SessionState>,
    pub agents: Vec<AgentInstall>,
    pub usage: Vec<ProviderUsage>,
    pub pinned_projects: Vec<ProjectRef>,
    pub recent_projects: Vec<ProjectRef>,
    /// Last known model list per agent, so pickers work before the first chat.
    #[serde(default)]
    pub agent_models: BTreeMap<AgentKind, Vec<ModelInfo>>,
    /// Last known slash commands per agent (its own, not Mothr's skills).
    #[serde(default)]
    pub agent_commands: BTreeMap<AgentKind, Vec<crate::CommandInfo>>,
    /// The accounts of the agents that can have several; the main one of each comes first.
    #[serde(default)]
    pub accounts: Vec<crate::AgentAccount>,
    /// In order; never empty once the hub has started.
    #[serde(default)]
    pub workspaces: Vec<Workspace>,
    /// The workspace the desktop shows.
    #[serde(default)]
    pub active_workspace: Option<WorkspaceId>,
    /// Mothr's skill library, offered to every agent.
    #[serde(default)]
    pub skills: Vec<crate::Skill>,
    /// Skill installs running now.
    #[serde(default)]
    pub skills_installing: Vec<crate::SkillSource>,
    /// The terminals open now.
    #[serde(default)]
    pub terminals: Vec<crate::TerminalScreen>,
    /// `gh` state and the workflow runs of the repos Mothr watches.
    #[serde(default)]
    pub github: crate::GithubSnapshot,
    /// What the hub knows of the chats' pull requests and checkouts.
    #[serde(default)]
    pub pull_requests: Vec<crate::PrStatus>,
    /// Unsent new chats, most recently edited first.
    #[serde(default)]
    pub drafts: Vec<crate::Draft>,
    /// The permission mode a new chat starts in, per agent, so every client's picker begins there.
    #[serde(default)]
    pub new_chat_modes: BTreeMap<AgentKind, PermissionMode>,
    /// The files with a public link.
    #[serde(default)]
    pub shares: crate::Shares,
    /// The latest alerts, oldest first, for a device that was away.
    #[serde(default, deserialize_with = "crate::notify::lenient_alerts")]
    pub alerts: Vec<crate::Alert>,
    #[serde(default)]
    pub desk: crate::Desk,
}

/// Everything queued on `rx` now, or `None` if it fell behind and lost events.
pub fn take_queued(rx: &mut broadcast::Receiver<HubEvent>) -> Option<Vec<HubEvent>> {
    (0..rx.len()).map(|_| rx.try_recv().ok()).collect()
}

/// Implemented by the hub; consumed by the GPUI app and the remote server.
pub trait HubApi: Send + Sync + 'static {
    fn snapshot(&self) -> HubSnapshot;
    fn session(&self, id: SessionId) -> Option<SessionState>;
    /// Everything there is to notify about now: what the chats want, then the alerts.
    fn news(&self) -> Vec<crate::News> {
        let s = self.snapshot();
        s.sessions.iter().flat_map(|s| s.attention()).map(|a| (&a).into()).chain(s.alerts.iter().filter(|a| !a.seen).map(Into::into)).collect()
    }
    /// Whether the user is at a desktop app of this hub.
    fn desk(&self) -> crate::Desk {
        Default::default()
    }
    fn subscribe(&self) -> broadcast::Receiver<HubEvent>;
    /// Subscribe and snapshot atomically, so no event is both in the snapshot and replayed.
    fn snapshot_and_subscribe(&self) -> (HubSnapshot, broadcast::Receiver<HubEvent>) {
        let rx = self.subscribe();
        (self.snapshot(), rx)
    }
    /// A chat as it is now, with the events still queued on `rx` that led up to it (`None`:
    /// `rx` fell behind and lost some). A remote client that is sent those events and then the
    /// chat has an exact copy; implementors must not let a session event slip in between.
    fn session_in_step(&self, id: SessionId, rx: &mut broadcast::Receiver<HubEvent>) -> (Option<Vec<HubEvent>>, Option<SessionState>) {
        (take_queued(rx), self.session(id))
    }
    /// Execute a command. `NewSession` returns the new id.
    fn dispatch(&self, command: AppCommand) -> anyhow::Result<Option<SessionId>>;
    fn search_projects(&self, query: &str, limit: usize) -> Vec<ProjectHit>;
    /// The conversations `agent` keeps on its own, newest first. Blocking: it may start the
    /// agent to ask it, so call it off the UI thread.
    fn past_chats(&self, agent: AgentKind) -> anyhow::Result<Vec<PastChat>> {
        let _ = agent;
        anyhow::bail!("resuming agent chats isn't available here")
    }
    /// What removing a chat's worktree would lose. Blocking: it starts `git`.
    fn worktree_status(&self, id: SessionId) -> anyhow::Result<crate::WorktreeStatus> {
        let _ = id;
        anyhow::bail!("worktrees aren't available here")
    }
    /// The files that changed in a chat's checkout, read from git: a worktree against where its
    /// branch started, else the checkout against its last commit (untracked files included).
    /// The query says whether to include patches, to read one file only, or to list just what
    /// isn't committed. Blocking: it starts `git`.
    fn chat_changes(&self, id: SessionId, query: crate::ChangesQuery<'_>) -> anyhow::Result<crate::GitChanges> {
        let _ = (id, query);
        anyhow::bail!("a checkout's changes aren't available here")
    }
    /// Every file a chat and its subagents made for the user, as they are on disk now. Blocking:
    /// it looks at each file.
    fn chat_files(&self, id: SessionId) -> anyhow::Result<Vec<crate::ChatFile>> {
        let session = self.session(id).ok_or_else(|| anyhow::anyhow!("no such session"))?;
        Ok(crate::read_chat_files([&session]))
    }
    /// List a folder of a known project (`dir` is relative, `""` for the root).
    fn list_dir(&self, project: &std::path::Path, dir: &str) -> anyhow::Result<crate::DirListing> {
        let _ = (project, dir);
        anyhow::bail!("browsing repos isn't available here")
    }
    /// Read a file of a known project (`file` is relative).
    fn read_file(&self, project: &std::path::Path, file: &str) -> anyhow::Result<crate::FileContent> {
        let _ = (project, file);
        anyhow::bail!("browsing repos isn't available here")
    }
    /// Fuzzy-find files of a known project by path.
    fn find_files(&self, project: &std::path::Path, query: &str, limit: usize) -> anyhow::Result<Vec<crate::FileHit>> {
        let _ = (project, query, limit);
        anyhow::bail!("browsing repos isn't available here")
    }
}
