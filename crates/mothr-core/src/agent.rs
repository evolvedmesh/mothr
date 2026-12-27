//! Agent kinds, installations and the transports Mothr uses to talk to them.

use serde::{Deserialize, Serialize};
use std::path::PathBuf;

/// The first-party agents Mothr knows how to drive.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, PartialOrd, Ord)]
#[serde(rename_all = "snake_case")]
pub enum AgentKind {
    ClaudeCode,
    Codex,
    Copilot,
    OpenCode,
    Hermes,
}

impl AgentKind {
    pub const ALL: [AgentKind; 5] = [
        AgentKind::ClaudeCode,
        AgentKind::Codex,
        AgentKind::Copilot,
        AgentKind::OpenCode,
        AgentKind::Hermes,
    ];

    pub fn display_name(self) -> &'static str {
        match self {
            AgentKind::ClaudeCode => "Claude Code",
            AgentKind::Codex => "Codex",
            AgentKind::Copilot => "GitHub Copilot",
            AgentKind::OpenCode => "OpenCode",
            AgentKind::Hermes => "Hermes",
        }
    }

    pub fn short_name(self) -> &'static str {
        match self {
            AgentKind::ClaudeCode => "Claude",
            AgentKind::Codex => "Codex",
            AgentKind::Copilot => "Copilot",
            AgentKind::OpenCode => "OpenCode",
            AgentKind::Hermes => "Hermes",
        }
    }

    /// Stable id used in config files, URLs and the remote API.
    pub fn id(self) -> &'static str {
        match self {
            AgentKind::ClaudeCode => "claude_code",
            AgentKind::Codex => "codex",
            AgentKind::Copilot => "copilot",
            AgentKind::OpenCode => "open_code",
            AgentKind::Hermes => "hermes",
        }
    }

    pub fn from_id(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|k| k.id() == id)
    }

    /// Brand accent as 0xRRGGBB.
    pub fn accent(self) -> u32 {
        match self {
            AgentKind::ClaudeCode => 0xD97757,
            AgentKind::Codex => 0x10A37F,
            AgentKind::Copilot => 0x8B5CF6,
            AgentKind::OpenCode => 0x3B82F6,
            AgentKind::Hermes => 0xF59E0B,
        }
    }

    /// One-glyph monogram for avatars.
    pub fn monogram(self) -> &'static str {
        match self {
            AgentKind::ClaudeCode => "C",
            AgentKind::Codex => "X",
            AgentKind::Copilot => "G",
            AgentKind::OpenCode => "O",
            AgentKind::Hermes => "H",
        }
    }

    /// Which usage provider this agent's limits come from by default.
    pub fn provider(self) -> Provider {
        match self {
            AgentKind::ClaudeCode => Provider::Anthropic,
            AgentKind::Codex => Provider::OpenAi,
            AgentKind::Copilot => Provider::GitHubCopilot,
            AgentKind::OpenCode => Provider::OpenCode,
            AgentKind::Hermes => Provider::Hermes,
        }
    }

    /// The permission modes this agent has, under its own names, in the order it lists them.
    /// Mothr offers exactly these and nothing else. [`PermissionMode::Ask`] is always among them
    /// and stands for the agent's default.
    pub fn modes(self) -> &'static [ModeSpec] {
        use PermissionMode::*;
        const fn m(mode: PermissionMode, label: &'static str, description: &'static str) -> ModeSpec {
            ModeSpec { mode, label, description }
        }
        match self {
            // Claude Code's own modes (Shift+Tab, `--permission-mode`). Its "Don't Ask" mode only
            // refuses what rules don't allow, which a chat can't use, so it isn't offered.
            AgentKind::ClaudeCode => const { &[
                m(Ask, "Manual", "Ask before editing files or running commands"),
                m(AcceptEdits, "Accept edits", "Edit files without asking; ask before commands"),
                m(Plan, "Plan", "Research and plan; no changes until you approve"),
                m(Auto, "Auto", "A classifier approves safe actions and asks when unsure"),
                m(AllowAll, "Bypass Permissions", "Skip every permission check"),
            ] },
            // Copilot's session modes (agent, plan, autopilot) and its permissions option
            // (manual, assisted, allow all).
            AgentKind::Copilot => const { &[
                m(Ask, "Agent", "Ask before using tools, paths and URLs"),
                m(Plan, "Plan", "Plan multi-step work before changing anything"),
                m(Auto, "Assisted", "Copilot approves what it judges safe and asks otherwise"),
                m(AllowAll, "Allow All", "Approve every tool, path and URL request"),
                m(Autopilot, "Autopilot", "Works until the task is done without asking (experimental)"),
            ] },
            // Codex's approval presets.
            AgentKind::Codex => const { &[
                m(ReadOnly, "Read Only", "Read files; ask before editing or using the internet"),
                m(Ask, "Default", "Edit files and run commands in the workspace; ask for the rest"),
                m(AllowAll, "Full Access", "Edit anywhere and use the internet without asking"),
            ] },
            AgentKind::OpenCode => const { &[
                m(Ask, "Build", "The default agent; tools follow your OpenCode permissions"),
                m(Plan, "Plan", "Read-only agent that plans before building"),
            ] },
            AgentKind::Hermes => const { &[
                m(Ask, "Default", "Ask before edits"),
                m(AcceptEdits, "Accept Edits", "Allow workspace edits; ask for sensitive paths"),
                m(DontAsk, "Don't Ask", "Allow file edits for the session except sensitive paths"),
            ] },
        }
    }

    /// The permission modes this agent has.
    pub fn supported_modes(self) -> Vec<PermissionMode> {
        self.modes().iter().map(|s| s.mode).collect()
    }

    /// How this agent presents `mode`: its own entry for it, else for its nearest mode.
    pub fn mode_spec(self, mode: PermissionMode) -> &'static ModeSpec {
        let modes = self.modes();
        let near = mode.for_agent(self);
        modes.iter().find(|s| s.mode == near).unwrap_or(&modes[0])
    }

    /// What this agent calls `mode`.
    pub fn mode_label(self, mode: PermissionMode) -> &'static str {
        self.mode_spec(mode).label
    }

    /// Messages can be sent into a running turn. Claude Code takes them at its next step; the ACP
    /// agents have no mid-turn input (a second `session/prompt` aborts the first), so their driver
    /// pauses the turn at the next safe point and sends the message seamlessly.
    pub fn supports_steering(self) -> bool {
        true
    }

    /// The agent titles its chats itself, so Mothr doesn't generate a title. (Every agent's own
    /// title replaces Mothr's; this only saves generating one that would be replaced.)
    pub fn titles_chats(self) -> bool {
        matches!(self, AgentKind::ClaudeCode)
    }

    /// Sent messages can be edited: the conversation (and files) rewind and the edit is resent.
    pub fn supports_edit(self) -> bool {
        matches!(self, AgentKind::ClaudeCode)
    }

    /// The user can have several logins of the agent and choose one per chat (see
    /// [`crate::AgentAccount`]).
    pub fn supports_accounts(self) -> bool {
        matches!(self, AgentKind::ClaudeCode)
    }

    /// The agent can make designs in Claude Design (Claude Code's `/design`), besides Mothr's
    /// design files that every agent can write.
    pub fn supports_claude_design(self) -> bool {
        matches!(self, AgentKind::ClaudeCode)
    }

    /// Whether the agent supports Anthropic-style Remote Control of a session.
    pub fn supports_remote_control(self) -> bool {
        matches!(self, AgentKind::ClaudeCode)
    }
}

/// Usage/billing providers whose limits Mothr tracks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, PartialOrd, Ord)]
#[serde(rename_all = "snake_case")]
pub enum Provider {
    Anthropic,
    OpenAi,
    GitHubCopilot,
    OpenCode,
    Hermes,
}

impl Provider {
    pub fn display_name(self) -> &'static str {
        match self {
            Provider::Anthropic => "Claude",
            Provider::OpenAi => "OpenAI Codex",
            Provider::GitHubCopilot => "GitHub Copilot",
            Provider::OpenCode => "OpenCode",
            Provider::Hermes => "Hermes",
        }
    }

    pub fn agent(self) -> AgentKind {
        match self {
            Provider::Anthropic => AgentKind::ClaudeCode,
            Provider::OpenAi => AgentKind::Codex,
            Provider::GitHubCopilot => AgentKind::Copilot,
            Provider::OpenCode => AgentKind::OpenCode,
            Provider::Hermes => AgentKind::Hermes,
        }
    }
}

/// How Mothr speaks to an installed agent.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Transport {
    /// Claude Code's native `--input-format stream-json` control protocol.
    ClaudeStreamJson { program: PathBuf },
    /// Any Agent Client Protocol server over stdio.
    Acp {
        program: PathBuf,
        args: Vec<String>,
        #[serde(default)]
        env: Vec<(String, String)>,
    },
}

impl Transport {
    pub fn label(&self) -> &'static str {
        match self {
            Transport::ClaudeStreamJson { .. } => "Claude SDK protocol",
            Transport::Acp { .. } => "Agent Client Protocol",
        }
    }
}

/// A detected (or configured) agent installation.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AgentInstall {
    pub kind: AgentKind,
    /// The user-facing CLI that was found, if any.
    pub binary: Option<PathBuf>,
    pub version: Option<String>,
    /// Transport Mothr will use. `None` means the agent can't be started.
    pub transport: Option<Transport>,
    /// Human readable explanation when unavailable or degraded.
    pub note: Option<String>,
}

impl AgentInstall {
    pub fn available(&self) -> bool {
        self.transport.is_some()
    }
}


/// One permission mode as an agent presents it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ModeSpec {
    pub mode: PermissionMode,
    /// The agent's own name for it.
    pub label: &'static str,
    pub description: &'static str,
}

/// What a chat's permission mode means to Mothr, whatever an agent calls it. Each agent has a few
/// of these ([`AgentKind::modes`]) under its own names. Stored chats and settings keep the ids,
/// so a mode an agent lacks falls back to its nearest one ([`PermissionMode::for_agent`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum PermissionMode {
    /// The agent's default: ask before sensitive actions.
    #[default]
    Ask,
    /// Auto-approve file edits, ask for commands.
    AcceptEdits,
    /// The agent or a classifier approves what is safe and asks otherwise (Claude auto, Copilot
    /// assisted).
    Auto,
    /// Planning; no changes.
    Plan,
    /// Approve everything ("bypass permissions", "allow all", "full access").
    AllowAll,
    /// Copilot's autopilot: runs to completion without asking.
    Autopilot,
    /// Hermes' "don't ask": file edits are allowed for the session.
    DontAsk,
    /// Codex's read-only preset: reads freely, asks before anything else.
    ReadOnly,
}

impl PermissionMode {
    pub const ALL: [PermissionMode; 8] = [
        PermissionMode::Ask,
        PermissionMode::AcceptEdits,
        PermissionMode::Auto,
        PermissionMode::Plan,
        PermissionMode::AllowAll,
        PermissionMode::Autopilot,
        PermissionMode::DontAsk,
        PermissionMode::ReadOnly,
    ];

    pub fn id(self) -> &'static str {
        match self {
            PermissionMode::Ask => "ask",
            PermissionMode::AcceptEdits => "accept_edits",
            PermissionMode::Auto => "auto",
            PermissionMode::Plan => "plan",
            PermissionMode::AllowAll => "allow_all",
            PermissionMode::Autopilot => "autopilot",
            PermissionMode::DontAsk => "dont_ask",
            PermissionMode::ReadOnly => "read_only",
        }
    }

    pub fn from_id(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|m| m.id() == id)
    }

    /// The closest mode `agent` has: this one when it's there. The app-wide default, an old chat
    /// or a remote client may name a mode the agent lacks.
    pub fn for_agent(self, agent: AgentKind) -> PermissionMode {
        self.closest_in(&agent.supported_modes())
    }

    /// The closest of `supported`: this mode when it's there, else the nearest one, safer first.
    pub fn closest_in(self, supported: &[PermissionMode]) -> PermissionMode {
        use PermissionMode::*;
        let chain: &[PermissionMode] = match self {
            Ask => &[Ask],
            AcceptEdits => &[AcceptEdits, DontAsk, Ask],
            DontAsk => &[DontAsk, AcceptEdits, Ask],
            Auto => &[Auto, AcceptEdits, Ask],
            Plan => &[Plan, ReadOnly, Ask],
            ReadOnly => &[ReadOnly, Plan, Ask],
            AllowAll => &[AllowAll, Autopilot, Auto, DontAsk, AcceptEdits, Ask],
            Autopilot => &[Autopilot, AllowAll, Auto, Ask],
        };
        chain.iter().copied().find(|m| supported.contains(m)).unwrap_or(Ask)
    }

    /// Runs commands without asking.
    pub fn is_dangerous(self) -> bool {
        matches!(self, PermissionMode::AllowAll | PermissionMode::Autopilot)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_agent_offers_only_its_own_modes() {
        for agent in AgentKind::ALL {
            let modes = agent.supported_modes();
            assert!(modes.contains(&PermissionMode::Ask), "{agent:?} has a default mode");
            let mut seen = modes.clone();
            seen.dedup();
            assert_eq!(seen.len(), modes.len(), "{agent:?} lists a mode twice");
            let mut labels: Vec<_> = agent.modes().iter().map(|s| s.label).collect();
            labels.sort();
            labels.dedup();
            assert_eq!(labels.len(), modes.len(), "{agent:?} reuses a label");
        }
        let labels = |a: AgentKind| a.modes().iter().map(|s| s.label).collect::<Vec<_>>();
        assert_eq!(labels(AgentKind::ClaudeCode), ["Manual", "Accept edits", "Plan", "Auto", "Bypass Permissions"]);
        assert_eq!(labels(AgentKind::Copilot), ["Agent", "Plan", "Assisted", "Allow All", "Autopilot"]);
        assert_eq!(labels(AgentKind::Codex), ["Read Only", "Default", "Full Access"]);
        assert_eq!(labels(AgentKind::OpenCode), ["Build", "Plan"]);
        assert_eq!(labels(AgentKind::Hermes), ["Default", "Accept Edits", "Don't Ask"]);
        // Nothing of one agent's vocabulary shows up for another.
        assert!(!AgentKind::ClaudeCode.supported_modes().contains(&PermissionMode::Autopilot));
        assert!(!AgentKind::Copilot.supported_modes().contains(&PermissionMode::AcceptEdits));
    }

    #[test]
    fn stored_modes_map_to_the_agents_nearest() {
        use PermissionMode::*;
        // Chats and settings saved before each agent had its own modes.
        assert_eq!(Auto.for_agent(AgentKind::ClaudeCode), Auto);
        assert_eq!(Auto.for_agent(AgentKind::Copilot), Auto);
        assert_eq!(Auto.for_agent(AgentKind::Hermes), AcceptEdits);
        assert_eq!(Auto.for_agent(AgentKind::OpenCode), Ask);
        assert_eq!(AcceptEdits.for_agent(AgentKind::Copilot), Ask);
        assert_eq!(AcceptEdits.for_agent(AgentKind::Codex), Ask);
        assert_eq!(Plan.for_agent(AgentKind::Codex), ReadOnly);
        assert_eq!(Plan.for_agent(AgentKind::Hermes), Ask);
        assert_eq!(AllowAll.for_agent(AgentKind::Hermes), DontAsk);
        assert_eq!(AllowAll.for_agent(AgentKind::OpenCode), Ask);
        assert_eq!(AllowAll.for_agent(AgentKind::Codex), AllowAll);
        assert_eq!(Autopilot.for_agent(AgentKind::ClaudeCode), AllowAll);
        // Each agent's name for what the nearest mode is.
        assert_eq!(AgentKind::ClaudeCode.mode_label(AllowAll), "Bypass Permissions");
        assert_eq!(AgentKind::Copilot.mode_label(AllowAll), "Allow All");
        assert_eq!(AgentKind::Copilot.mode_label(AcceptEdits), "Agent");
        assert_eq!(AgentKind::Codex.mode_label(AllowAll), "Full Access");
    }

    #[test]
    fn mode_ids_round_trip_and_old_ones_still_parse() {
        for m in PermissionMode::ALL {
            assert_eq!(PermissionMode::from_id(m.id()), Some(m));
            assert_eq!(serde_json::to_string(&m).unwrap(), format!("\"{}\"", m.id()));
        }
        let old: PermissionMode = serde_json::from_str("\"allow_all\"").unwrap();
        assert_eq!(old, PermissionMode::AllowAll);
        assert!(PermissionMode::AllowAll.is_dangerous() && PermissionMode::Autopilot.is_dangerous());
        assert!(!PermissionMode::DontAsk.is_dangerous());
    }
}
