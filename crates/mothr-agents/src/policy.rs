//! What each permission mode means for an agent, and how an ACP agent is told to switch to it.

use mothr_core::{AgentKind, ModeInfo, PermissionMode, PermissionOptionKind, ToolKind};

/// What to do with a permission request under a mode, without asking the user.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AutoDecision {
    Allow,
    Reject,
    Ask,
}

/// Mothr's own policy for a mode. It applies where the agent doesn't enforce the mode itself:
/// Claude Code's requests, and an ACP agent that didn't report the mode.
pub fn decide(mode: PermissionMode, kind: ToolKind) -> AutoDecision {
    use AutoDecision::*;
    match mode {
        PermissionMode::AllowAll | PermissionMode::Autopilot => Allow,
        PermissionMode::Ask | PermissionMode::ReadOnly => Ask,
        PermissionMode::AcceptEdits | PermissionMode::DontAsk => match kind {
            ToolKind::Edit | ToolKind::Read | ToolKind::Search | ToolKind::Think => Allow,
            _ => Ask,
        },
        PermissionMode::Auto => match kind {
            ToolKind::Read | ToolKind::Search | ToolKind::Think | ToolKind::Fetch | ToolKind::Edit => Allow,
            _ => Ask,
        },
        PermissionMode::Plan => match kind {
            ToolKind::Read | ToolKind::Search | ToolKind::Think | ToolKind::Fetch => Allow,
            ToolKind::Edit | ToolKind::Delete | ToolKind::Move | ToolKind::Execute => Reject,
            _ => Ask,
        },
    }
}

/// Pick the option id matching a decision from an agent-provided option list.
pub fn pick_option(
    decision: AutoDecision,
    options: &[(String, PermissionOptionKind)],
) -> Option<&str> {
    let prefs: &[PermissionOptionKind] = match decision {
        AutoDecision::Allow => &[PermissionOptionKind::AllowOnce, PermissionOptionKind::AllowAlways],
        AutoDecision::Reject => &[PermissionOptionKind::RejectOnce, PermissionOptionKind::RejectAlways],
        AutoDecision::Ask => return None,
    };
    prefs
        .iter()
        .find_map(|p| options.iter().find(|(_, k)| k == p).map(|(id, _)| id.as_str()))
}

fn norm(id: &str) -> String {
    let tail = id.rsplit(['#', '/']).next().unwrap_or(id);
    tail.to_ascii_lowercase().replace(['-', '_', ' '], "")
}

/// What an ACP agent is told to switch to one of its modes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Wire {
    /// Its session mode (matched against the ids and names it reports).
    pub mode: &'static str,
    /// Its `permissions` option, for an agent that keeps approvals apart from the mode (Copilot).
    pub permissions: Option<&'static str>,
}

/// How `agent` calls `mode`; `None` for a mode it has no ACP counterpart for.
pub fn wire(agent: AgentKind, mode: PermissionMode) -> Option<Wire> {
    use PermissionMode::*;
    let w = |mode, permissions| Some(Wire { mode, permissions });
    match (agent, mode) {
        (AgentKind::Copilot, Ask) => w("agent", Some("off")),
        (AgentKind::Copilot, Plan) => w("plan", Some("off")),
        (AgentKind::Copilot, Auto) => w("agent", Some("auto")),
        (AgentKind::Copilot, AllowAll) => w("agent", Some("on")),
        (AgentKind::Copilot, Autopilot) => w("autopilot", None),
        (AgentKind::Codex, ReadOnly) => w("read-only", None),
        (AgentKind::Codex, Ask) => w("auto", None),
        (AgentKind::Codex, AllowAll) => w("full-access", None),
        (AgentKind::OpenCode, Ask) => w("build", None),
        (AgentKind::OpenCode, Plan) => w("plan", None),
        (AgentKind::Hermes, Ask) => w("default", None),
        (AgentKind::Hermes, AcceptEdits) => w("accept_edits", None),
        (AgentKind::Hermes, DontAsk) => w("dont_ask", None),
        _ => None,
    }
}

/// The id of the mode `agent` reports for `wire`.
pub fn match_mode(wire: &str, modes: &[ModeInfo]) -> Option<String> {
    let want = norm(wire);
    modes.iter().find(|m| norm(&m.id) == want || norm(&m.name) == want).map(|m| m.id.clone())
}

/// Reverse mapping: the mode an agent switched itself to, as one of its Mothr modes. Where
/// several share an agent mode (Copilot's permissions sit beside it), `current` wins.
pub fn mode_from_agent(agent: AgentKind, id: &str, current: PermissionMode) -> Option<PermissionMode> {
    let id = norm(id);
    let of_it: Vec<PermissionMode> =
        agent.supported_modes().into_iter().filter(|m| wire(agent, *m).is_some_and(|w| norm(w.mode) == id)).collect();
    if of_it.contains(&current) { Some(current) } else { of_it.first().copied() }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn modes(ids: &[&str]) -> Vec<ModeInfo> {
        ids.iter().map(|i| ModeInfo { id: i.to_string(), name: i.to_string(), description: None }).collect()
    }

    #[test]
    fn copilot_modes() {
        let m = modes(&[
            "https://agentclientprotocol.com/protocol/session-modes#agent",
            "https://agentclientprotocol.com/protocol/session-modes#plan",
            "https://agentclientprotocol.com/protocol/session-modes#autopilot",
        ]);
        let id = |mode| match_mode(wire(AgentKind::Copilot, mode).unwrap().mode, &m).unwrap();
        assert!(id(PermissionMode::Plan).ends_with("#plan"));
        assert!(id(PermissionMode::Autopilot).ends_with("#autopilot"));
        assert!(id(PermissionMode::Ask).ends_with("#agent"));
        // Allow all and assisted are Copilot's permissions option on its agent mode.
        assert!(id(PermissionMode::AllowAll).ends_with("#agent"));
        assert_eq!(wire(AgentKind::Copilot, PermissionMode::AllowAll).unwrap().permissions, Some("on"));
        assert_eq!(wire(AgentKind::Copilot, PermissionMode::Auto).unwrap().permissions, Some("auto"));
        let current = |mode| mode_from_agent(AgentKind::Copilot, &m[0].id, mode);
        assert_eq!(current(PermissionMode::AllowAll), Some(PermissionMode::AllowAll));
        assert_eq!(current(PermissionMode::Plan), Some(PermissionMode::Ask));
        assert_eq!(mode_from_agent(AgentKind::Copilot, &m[2].id, PermissionMode::Ask), Some(PermissionMode::Autopilot));
    }

    #[test]
    fn hermes_modes() {
        let m = modes(&["default", "accept_edits", "dont_ask"]);
        let id = |mode| match_mode(wire(AgentKind::Hermes, mode).unwrap().mode, &m);
        assert_eq!(id(PermissionMode::AcceptEdits).as_deref(), Some("accept_edits"));
        assert_eq!(id(PermissionMode::DontAsk).as_deref(), Some("dont_ask"));
        assert_eq!(wire(AgentKind::Hermes, PermissionMode::Plan), None);
    }

    #[test]
    fn every_offered_mode_of_an_acp_agent_has_a_wire_name() {
        for agent in AgentKind::ALL.into_iter().filter(|a| *a != AgentKind::ClaudeCode) {
            for mode in agent.supported_modes() {
                assert!(wire(agent, mode).is_some(), "{agent:?} {mode:?}");
            }
        }
    }

    #[test]
    fn codex_and_opencode_modes() {
        let codex = modes(&["read-only", "auto", "full-access"]);
        assert_eq!(match_mode(wire(AgentKind::Codex, PermissionMode::AllowAll).unwrap().mode, &codex).as_deref(), Some("full-access"));
        assert_eq!(match_mode(wire(AgentKind::Codex, PermissionMode::Ask).unwrap().mode, &codex).as_deref(), Some("auto"));
        assert_eq!(mode_from_agent(AgentKind::OpenCode, "build", PermissionMode::Plan), Some(PermissionMode::Ask));
        assert_eq!(match_mode("plan", &modes(&["build", "plan"])).as_deref(), Some("plan"));
    }

    #[test]
    fn plan_rejects_edits() {
        assert_eq!(decide(PermissionMode::Plan, ToolKind::Edit), AutoDecision::Reject);
        assert_eq!(decide(PermissionMode::AllowAll, ToolKind::Execute), AutoDecision::Allow);
        assert_eq!(decide(PermissionMode::Autopilot, ToolKind::Execute), AutoDecision::Allow);
        assert_eq!(decide(PermissionMode::ReadOnly, ToolKind::Edit), AutoDecision::Ask);
        let opts = vec![("a".to_string(), PermissionOptionKind::AllowAlways), ("r".to_string(), PermissionOptionKind::RejectOnce)];
        assert_eq!(pick_option(AutoDecision::Allow, &opts), Some("a"));
        assert_eq!(pick_option(AutoDecision::Reject, &opts), Some("r"));
    }
}
