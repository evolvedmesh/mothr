//! What a design is made in: Claude Design or Mothr's own design files.

use serde::{Deserialize, Serialize};

/// The two ways to design with an agent.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DesignEngine {
    /// Claude Code's own `/design`: the design is an artifact on claude.ai, shown in Mothr's
    /// web window.
    #[default]
    ClaudeDesign,
    /// JSON files in the project's `mothr-design/` folder that Mothr draws, exports and shows as
    /// a live Storybook. Works with every agent.
    MothrFiles,
}

impl DesignEngine {
    pub const ALL: [DesignEngine; 2] = [DesignEngine::ClaudeDesign, DesignEngine::MothrFiles];

    pub fn id(self) -> &'static str {
        match self {
            Self::ClaudeDesign => "claude_design",
            Self::MothrFiles => "mothr_files",
        }
    }

    pub fn from_id(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|e| e.id() == id)
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::ClaudeDesign => "Claude Design",
            Self::MothrFiles => "Mothr design files",
        }
    }

    /// One line for a settings row or a tooltip.
    pub fn detail(self) -> &'static str {
        match self {
            Self::ClaudeDesign => "Claude makes the design on claude.ai; Mothr shows it beside the chat.",
            Self::MothrFiles => "The agent writes a design system as files; Mothr draws them with a live Storybook.",
        }
    }
}

/// The first message of a design made in Claude Design: Claude Code's `/design` command with the
/// user's brief.
pub fn claude_design_prompt(brief: &str) -> String {
    let brief = brief.trim();
    if brief.starts_with('/') { brief.to_string() } else { format!("/design {brief}") }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn briefs_start_the_design_command() {
        assert_eq!(claude_design_prompt("  a login card "), "/design a login card");
        assert_eq!(claude_design_prompt("/design-sync"), "/design-sync");
    }

    #[test]
    fn engines_round_trip_and_default_to_claude_design() {
        for e in DesignEngine::ALL {
            assert_eq!(DesignEngine::from_id(e.id()), Some(e));
            assert_eq!(serde_json::to_string(&e).unwrap(), format!("\"{}\"", e.id()));
        }
        assert_eq!(DesignEngine::default(), DesignEngine::ClaudeDesign);
    }

    #[test]
    fn only_agents_with_claude_design_use_it() {
        let mut s = crate::Settings::default();
        assert_eq!(s.design_engine(crate::AgentKind::ClaudeCode), DesignEngine::ClaudeDesign);
        assert_eq!(s.design_engine(crate::AgentKind::Copilot), DesignEngine::MothrFiles);
        s.agents.entry(crate::AgentKind::ClaudeCode).or_default().design_engine = Some(DesignEngine::MothrFiles);
        s.agents.entry(crate::AgentKind::Copilot).or_default().design_engine = Some(DesignEngine::ClaudeDesign);
        assert_eq!(s.design_engine(crate::AgentKind::ClaudeCode), DesignEngine::MothrFiles);
        assert_eq!(s.design_engine(crate::AgentKind::Copilot), DesignEngine::MothrFiles);
        // Settings saved before the option existed still load.
        let old: crate::AgentOverride = toml::from_str("disabled = false").unwrap();
        assert_eq!(old.design_engine, None);
    }
}
