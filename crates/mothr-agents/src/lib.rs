//! Agent detection and session drivers.
//!
//! A driver owns one agent process and translates between its wire protocol and Mothr's
//! [`SessionEvent`]/[`SessionCommand`] model. Two protocols cover every first-party agent:
//! - [`claude`]: Claude Code's native stream-json control protocol (no Node needed, exposes
//!   rate limits, permission modes and Remote Control).
//! - [`acp`]: the Agent Client Protocol (Copilot, Codex via codex-acp, OpenCode, Hermes).

pub mod accounts;
pub mod acp;
mod ask_mcp;
pub mod claude;
mod edits;
mod links;
pub mod detect;
pub mod history;
mod policy;

use mothr_core::{
    AgentKind, PermissionMode, ProviderUsage, SessionCommand, SessionEvent, SessionId, SessionKind, ToolCall, ToolStatus, Transport,
};
use std::path::PathBuf;
use tokio::sync::mpsc;

pub use detect::{detect, detect_all};

/// Everything needed to start (or resume) an agent session.
#[derive(Debug, Clone)]
pub struct SessionSpec {
    pub id: SessionId,
    pub agent: AgentKind,
    pub kind: SessionKind,
    pub cwd: PathBuf,
    pub mode: PermissionMode,
    pub model: Option<String>,
    /// Reasoning effort ("low" … "max"); None = the agent's default.
    pub effort: Option<String>,
    /// Context window choice (a `ChoiceInfo::id`); None = the agent's default.
    pub context: Option<String>,
    /// Agent-side session id to resume, if any.
    pub resume: Option<String>,
    /// Resume only up to this agent message (truncating resume, used by edit & resend).
    pub resume_at: Option<String>,
    /// The chat has no transcript of the resumed conversation yet (it was started outside
    /// Mothr): show the history the agent replays instead of skipping it.
    pub replay: bool,
    /// Extra instructions (used by Design mode).
    pub system_prompt: Option<String>,
    /// More project folders the agent may work in besides `cwd`.
    pub extra_dirs: Vec<PathBuf>,
    pub title: String,
    /// Mothr's skill library: `/name` for one of these (that the agent doesn't have itself)
    /// sends the skill's instructions.
    pub skills: Vec<mothr_core::Skill>,
    /// The enabled skills, listed for the agent to pick from on its own (None: don't).
    pub skills_note: Option<String>,
    /// Offer the agent Mothr's `present_artifact` tool (and tell it how to use it).
    pub artifacts: bool,
    /// A chat that isn't tied to a project: deliverables go in Mothr's own folder.
    pub general: bool,
    /// The account made in Mothr to run on; None = the agent's own login.
    pub account: Option<AccountRef>,
}

/// An account of an agent and the folder with its login.
#[derive(Debug, Clone, PartialEq)]
pub struct AccountRef {
    pub id: mothr_core::AccountId,
    pub dir: PathBuf,
}

/// Output of a driver.
#[derive(Debug, Clone)]
pub enum DriverOutput {
    Event(SessionId, SessionEvent),
    /// An event for a subagent of `SessionId`, keyed by the spawning tool call id.
    SubEvent(SessionId, String, SessionEvent),
    Usage(ProviderUsage),
    Exited(SessionId, Option<String>),
}

pub type OutputTx = mpsc::UnboundedSender<DriverOutput>;
pub type CommandTx = mpsc::UnboundedSender<SessionCommand>;

/// Spawn a driver task on the current tokio runtime. Returns the command channel.
pub fn spawn(transport: &Transport, spec: SessionSpec, out: OutputTx) -> anyhow::Result<CommandTx> {
    let (tx, rx) = mpsc::unbounded_channel();
    match transport.clone() {
        Transport::ClaudeStreamJson { program } => {
            tokio::spawn(claude::run(program, spec, rx, out));
        }
        Transport::Acp { program, args, env } => {
            tokio::spawn(acp::run(program, args, env, spec, rx, out));
        }
    }
    Ok(tx)
}

/// Helper owned by drivers for emitting events.
#[derive(Clone)]
pub(crate) struct Emitter {
    id: SessionId,
    out: OutputTx,
}

impl Emitter {
    pub fn new(id: SessionId, out: OutputTx) -> Self {
        Self { id, out }
    }
    pub fn emit(&self, e: SessionEvent) {
        let _ = self.out.send(DriverOutput::Event(self.id, e));
    }
    pub fn sub(&self, tool_use_id: String, e: SessionEvent) {
        let _ = self.out.send(DriverOutput::SubEvent(self.id, tool_use_id, e));
    }
    pub fn usage(&self, u: ProviderUsage) {
        let _ = self.out.send(DriverOutput::Usage(u));
    }
    pub fn exited(&self, err: Option<String>) {
        let _ = self.out.send(DriverOutput::Exited(self.id, err));
    }
    pub fn notice(&self, level: mothr_core::NoticeLevel, text: impl Into<String>) {
        self.emit(SessionEvent::Upsert {
            entry: mothr_core::Entry::Notice {
                id: mothr_core::new_entry_id(),
                level,
                text: text.into(),
            },
        });
    }
}

/// Why a tool call never ran.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Decline {
    /// The user stopped the turn (Stop, or Send now) while it waited or was about to run.
    Stopped,
    /// The user turned the request down.
    Denied,
}

impl Decline {
    /// What the tool card says instead of the agent's own rejection text.
    pub(crate) fn note(self) -> &'static str {
        match self {
            Decline::Stopped => "Not run: stopped",
            Decline::Denied => "Not run: denied",
        }
    }

    /// The reason behind a rejection message an agent CLI wrote into a tool result (Claude
    /// Code's own, or the ones Mothr answered a permission with).
    fn from_message(text: &str) -> Option<Self> {
        let t = text.trim_start();
        if t.starts_with("The user doesn't want to proceed with this tool use") || t.starts_with("[Request interrupted by user") || t.starts_with("The user interrupted") {
            Some(Decline::Stopped)
        } else if t.starts_with("The user denied ") || t.starts_with("The user wants to keep planning") {
            Some(Decline::Denied)
        } else {
            None
        }
    }
}

/// Record a tool's result on its call. A call the user turned down (known to the driver, or
/// recognized by the agent's rejection text) is `Failed` and marked `declined`, with a short
/// note; anything else that errored is `Failed` with its own output.
pub(crate) fn settle_tool(call: &mut ToolCall, is_error: bool, text: &str, declined: Option<Decline>) {
    let declined = declined.or_else(|| is_error.then(|| Decline::from_message(text)).flatten());
    match declined.filter(|_| is_error) {
        Some(why) => {
            call.status = ToolStatus::Failed;
            call.declined = true;
            call.output = Some(why.note().to_string());
        }
        None => {
            call.status = if is_error { ToolStatus::Failed } else { ToolStatus::Completed };
            call.output = Some(claude::truncate(text, 20_000));
        }
    }
}

/// Short single-line preview of a JSON tool input.
pub(crate) fn summarize_input(name: &str, input: &serde_json::Value) -> (String, Option<String>) {
    let s = |k: &str| input.get(k).and_then(|v| v.as_str()).map(str::to_string);
    let n = name.to_ascii_lowercase();
    let is_agent = matches!(n.as_str(), "task" | "agent");
    let detail = if is_agent { s("subagent_type") } else { None }
        .or_else(|| s("command"))
        .or_else(|| s("file_path"))
        .or_else(|| s("path"))
        .or_else(|| s("notebook_path"))
        .or_else(|| s("pattern").map(|p| match s("path") { Some(d) => format!("{p}  in {d}"), None => p }))
        .or_else(|| s("url"))
        .or_else(|| s("query"))
        .or_else(|| s("description"))
        .or_else(|| s("prompt").map(|p| p.chars().take(200).collect()));
    let title = match (n.as_str(), &detail) {
        ("bash", Some(_)) => "Run command".to_string(),
        ("read", Some(d)) => format!("Read {}", short_path(d)),
        ("write", Some(d)) => format!("Write {}", short_path(d)),
        ("edit" | "multiedit", Some(d)) => format!("Edit {}", short_path(d)),
        ("grep", Some(_)) => "Search files".to_string(),
        ("glob", Some(_)) => "Find files".to_string(),
        ("webfetch", Some(_)) => "Fetch".to_string(),
        ("websearch", Some(_)) => "Web search".to_string(),
        ("task" | "agent", _) => match s("description") {
            Some(d) => format!("Subagent · {d}"),
            None => "Subagent".to_string(),
        },
        ("todowrite", _) => "Update plan".to_string(),
        _ => name.to_string(),
    };
    (title, detail)
}

fn short_path(p: &str) -> String {
    let path = std::path::Path::new(p);
    path.file_name().map(|f| f.to_string_lossy().into_owned()).unwrap_or_else(|| p.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use mothr_core::ToolKind;

    fn call() -> ToolCall {
        ToolCall {
            id: "t".into(),
            name: "Write".into(),
            title: "Write NOTES.md".into(),
            kind: ToolKind::Edit,
            status: ToolStatus::Running,
            input: None,
            output: None,
            diffs: vec![],
            locations: vec![],
            declined: false,
        }
    }

    const REJECTED: &str = "The user doesn't want to proceed with this tool use. The tool use was rejected (eg. if it was a file edit, the new_string was NOT written to the file). STOP what you are doing and wait for the user to tell you how to proceed.";

    #[test]
    fn a_tool_the_driver_declined_shows_a_short_note_not_the_agents_text() {
        let mut c = call();
        settle_tool(&mut c, true, REJECTED, Some(Decline::Stopped));
        assert_eq!((c.declined, c.output.as_deref()), (true, Some("Not run: stopped")));
        let mut c = call();
        settle_tool(&mut c, true, "The user denied Write.", Some(Decline::Denied));
        assert_eq!((c.declined, c.output.as_deref()), (true, Some("Not run: denied")));
    }

    #[test]
    fn the_agents_own_rejection_text_is_recognized_without_a_record() {
        let mut c = call();
        settle_tool(&mut c, true, REJECTED, None);
        assert_eq!((c.declined, c.output.as_deref()), (true, Some("Not run: stopped")));
        let mut c = call();
        settle_tool(&mut c, true, "[Request interrupted by user for tool use]", None);
        assert!(c.declined);
        let mut c = call();
        settle_tool(&mut c, true, "The user denied Bash.", None);
        assert_eq!((c.declined, c.output.as_deref()), (true, Some("Not run: denied")));
    }

    #[test]
    fn real_errors_and_results_are_untouched() {
        let mut c = call();
        settle_tool(&mut c, true, "EACCES: permission denied", None);
        assert_eq!((c.status, c.declined, c.output.as_deref()), (ToolStatus::Failed, false, Some("EACCES: permission denied")));
        let mut c = call();
        settle_tool(&mut c, false, "wrote 3 lines", None);
        assert_eq!((c.status, c.output.as_deref()), (ToolStatus::Completed, Some("wrote 3 lines")));
        // A call the user stopped after it already finished stays finished.
        let mut c = call();
        settle_tool(&mut c, false, "ok", Some(Decline::Stopped));
        assert_eq!((c.status, c.declined), (ToolStatus::Completed, false));
    }
}
