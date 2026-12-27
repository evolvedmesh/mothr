//! Several logins of one agent: a work and a personal Claude subscription side by side.
//!
//! The first account of an agent is the login its CLI has anyway ([`MAIN_ACCOUNT`]); a chat,
//! draft or workspace on it carries no account at all. The others are made in Mothr and keep a
//! login of their own, while everything else (instructions, settings, skills, past chats) is
//! shared with the first. Only agents that [`AgentKind::supports_accounts`] have any.

use crate::agent::AgentKind;
use crate::config::data_dir;
use crate::session::ModelInfo;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

pub type AccountId = String;

/// The id of the login an agent's CLI has on its own.
pub const MAIN_ACCOUNT: &str = "main";

/// The longest name an account can have.
const MAX_NAME: usize = 40;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AgentAccount {
    /// [`MAIN_ACCOUNT`], or a generated id. Unique per agent.
    pub id: AccountId,
    pub agent: AgentKind,
    /// What the user calls it; empty shows the email.
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub email: Option<String>,
    /// The organization it is signed in to, and its id (one email can be in several).
    #[serde(default)]
    pub org: Option<String>,
    #[serde(default)]
    pub org_id: Option<String>,
    /// "Max 5x", "Team".
    #[serde(default)]
    pub plan: Option<String>,
    /// Whether it has a login; None until the agent was asked.
    #[serde(default)]
    pub signed_in: Option<bool>,
    /// The models it offers. Empty: the ones the agent is known for.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub models: Vec<ModelInfo>,
    /// A sign-in waiting for the user.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sign_in: Option<AccountSignIn>,
}

/// A sign-in under way. The agent opens the browser itself; the link is for signing in from
/// another browser or profile, which then shows a code to enter.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct AccountSignIn {
    /// None until the agent says where to go.
    #[serde(default)]
    pub url: Option<String>,
    /// A code was entered and is being checked.
    #[serde(default)]
    pub checking: bool,
}

impl AgentAccount {
    pub fn new(id: impl Into<AccountId>, agent: AgentKind, name: impl Into<String>) -> Self {
        Self { id: id.into(), agent, name: name.into(), email: None, org: None, org_id: None, plan: None, signed_in: None, models: vec![], sign_in: None }
    }

    pub fn is_main(&self) -> bool {
        self.id == MAIN_ACCOUNT
    }

    /// The id as chats, drafts and workspaces keep it: none for the main account.
    pub fn key(&self) -> Option<AccountId> {
        (!self.is_main()).then(|| self.id.clone())
    }

    /// What to call it: its name, else its email.
    pub fn label(&self) -> String {
        match (self.name.trim(), &self.email) {
            ("", Some(email)) => email.clone(),
            ("", None) if self.is_main() => "Default".into(),
            ("", None) => "New account".into(),
            (name, _) => name.into(),
        }
    }

    /// What tells it apart from the others besides its label: "me@work.com · Team".
    pub fn detail(&self) -> String {
        if self.signed_in == Some(false) {
            return "Not signed in".into();
        }
        let email = self.email.clone().filter(|e| *e != self.label());
        [email, self.plan.clone()].into_iter().flatten().collect::<Vec<_>>().join(" · ")
    }

    /// Signed in to the same subscription as `other`.
    pub fn same_login(&self, other: &AgentAccount) -> bool {
        self.agent == other.agent && self.email.is_some() && self.email == other.email && self.org_id == other.org_id
    }
}

/// `id` as chats keep it (see [`AgentAccount::key`]).
pub fn account_key(id: Option<AccountId>) -> Option<AccountId> {
    id.filter(|i| !i.is_empty() && i != MAIN_ACCOUNT)
}

/// The account `key` names, among those of `agent`.
pub fn find_account<'a>(accounts: &'a [AgentAccount], agent: AgentKind, key: Option<&str>) -> Option<&'a AgentAccount> {
    let id = key.unwrap_or(MAIN_ACCOUNT);
    accounts.iter().find(|a| a.agent == agent && a.id == id)
}

/// The accounts to choose from for `agent`; empty when there is no choice to make.
pub fn account_choices(accounts: &[AgentAccount], agent: AgentKind) -> Vec<&AgentAccount> {
    let all: Vec<_> = accounts.iter().filter(|a| a.agent == agent).collect();
    if all.len() > 1 { all } else { vec![] }
}

/// What to call the account `key` names where the user has several; None when there is no need
/// to say. One that is gone is named as such.
pub fn account_label(accounts: &[AgentAccount], agent: AgentKind, key: Option<&str>) -> Option<String> {
    match find_account(accounts, agent, key) {
        Some(a) => (!account_choices(accounts, agent).is_empty()).then(|| a.label()),
        None => key.map(|_| "Removed account".into()),
    }
}

/// Clean up a name typed by the user (empty: go by the email).
pub fn clean_account_name(name: &str) -> String {
    name.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(MAX_NAME).collect()
}

/// Where the logins of the accounts made in Mothr are kept: a folder per account.
pub fn accounts_dir() -> PathBuf {
    data_dir().join("accounts")
}

pub fn account_dir(agent: AgentKind, id: &str) -> PathBuf {
    accounts_dir().join(agent.id()).join(id)
}

#[cfg(test)]
mod tests {
    use super::*;

    const CLAUDE: AgentKind = AgentKind::ClaudeCode;

    #[test]
    fn an_account_is_named_only_when_there_is_a_choice() {
        let main = AgentAccount { email: Some("me@home.org".into()), plan: Some("Max 5x".into()), ..AgentAccount::new(MAIN_ACCOUNT, CLAUDE, "") };
        let work = AgentAccount { email: Some("me@work.com".into()), plan: Some("Team".into()), ..AgentAccount::new("a1", CLAUDE, "Work") };
        assert_eq!(account_label(std::slice::from_ref(&main), CLAUDE, None), None);
        let both = [main, work];
        assert_eq!(account_label(&both, CLAUDE, None).as_deref(), Some("me@home.org"));
        assert_eq!(account_label(&both, CLAUDE, Some("a1")).as_deref(), Some("Work"));
        assert_eq!(account_label(&both, CLAUDE, Some("gone")).as_deref(), Some("Removed account"));
        assert_eq!(account_label(&both, AgentKind::Codex, None), None);
        assert_eq!((both[0].detail(), both[1].detail()), ("Max 5x".into(), "me@work.com · Team".into()));
    }

    #[test]
    fn the_main_account_is_kept_as_none() {
        assert_eq!(account_key(Some(MAIN_ACCOUNT.into())), None);
        assert_eq!(account_key(Some(String::new())), None);
        assert_eq!(account_key(Some("a1".into())).as_deref(), Some("a1"));
        assert_eq!(AgentAccount::new(MAIN_ACCOUNT, CLAUDE, "").key(), None);
    }

    #[test]
    fn one_email_in_two_organizations_is_two_logins() {
        let of = |org: &str| AgentAccount { email: Some("me@x.com".into()), org_id: Some(org.into()), ..AgentAccount::new(org, CLAUDE, "") };
        assert!(of("a").same_login(&AgentAccount { id: "b".into(), ..of("a") }));
        assert!(!of("a").same_login(&of("b")));
        assert!(!AgentAccount::new("a", CLAUDE, "").same_login(&AgentAccount::new("b", CLAUDE, "")), "unknown logins aren't the same one");
    }

    #[test]
    fn names_are_trimmed_and_capped() {
        assert_eq!(clean_account_name("  My \n work  "), "My work");
        assert_eq!(clean_account_name(&"x".repeat(99)).len(), MAX_NAME);
    }
}
