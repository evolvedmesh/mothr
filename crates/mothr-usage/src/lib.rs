//! Account rate-limit / quota usage for every provider Mothr drives.
//!
//! * Claude Code — `GET api.anthropic.com/api/oauth/usage` with the CLI's OAuth
//!   login, plus live `rate_limit_event`s from stream-json ([`claude_rate_limit_event`]).
//! * Codex — no public API: the newest `token_count` event in the rollout logs,
//!   plus live events ([`codex_rate_limits`]).
//! * GitHub Copilot — `GET api.github.com/copilot_internal/user` quota snapshots.
//! * OpenCode — no account API; presence only.
//! * Hermes — `hermes usage --json` for its configured upstream provider.
//!
//! Every fetcher is defensive: failures end up in [`ProviderUsage::error`],
//! never in a panic, and secrets are never logged.

mod claude;
mod codex;
mod copilot;
mod local;
mod pace;
mod util;

pub use claude::{claude_rate_limit_event, plan_name as claude_plan_name};
pub use codex::codex_rate_limits;
pub use pace::Pace;
pub use mothr_core::{LimitWindow, Provider, ProviderUsage, WindowKind};

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

pub(crate) const USER_AGENT: &str = "mothr/0.1";

/// Every provider, in display order.
pub const ALL_PROVIDERS: [Provider; 5] = [
    Provider::Anthropic,
    Provider::OpenAi,
    Provider::GitHubCopilot,
    Provider::OpenCode,
    Provider::Hermes,
];

/// Fetches account-level usage for the providers configured on this machine.
#[derive(Debug, Clone)]
pub struct UsageFetcher {
    client: reqwest::Client,
    claude: Arc<Mutex<Pace>>,
    /// The same for each further Claude account, by id: the API counts requests per account.
    accounts: Arc<Mutex<BTreeMap<String, Arc<Mutex<Pace>>>>>,
}

impl Default for UsageFetcher {
    fn default() -> Self {
        Self::new()
    }
}

impl UsageFetcher {
    pub fn new() -> Self {
        let client = reqwest::Client::builder()
            .user_agent(USER_AGENT)
            .connect_timeout(Duration::from_secs(10))
            .timeout(Duration::from_secs(20))
            .build()
            .unwrap_or_else(|e| {
                tracing::warn!("usage http client: {e}; falling back to defaults");
                reqwest::Client::new()
            });
        Self::with_client(client)
    }

    /// Use a caller-provided HTTP client (shared pool, proxies …).
    pub fn with_client(client: reqwest::Client) -> Self {
        Self { client, claude: Arc::default(), accounts: Arc::default() }
    }

    /// When Claude's usage API was asked and may be asked again, to keep for the next run.
    pub fn claude_pace(&self) -> Pace {
        self.claude.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    pub fn set_claude_pace(&self, pace: Pace) {
        *self.claude.lock().unwrap_or_else(|e| e.into_inner()) = pace;
    }

    fn account(&self, id: &str) -> Arc<Mutex<Pace>> {
        self.accounts.lock().unwrap_or_else(|e| e.into_inner()).entry(id.to_string()).or_default().clone()
    }

    /// [`Self::claude_pace`] of a further Claude account.
    pub fn account_pace(&self, id: &str) -> Pace {
        self.account(id).lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    pub fn set_account_pace(&self, id: &str, pace: Pace) {
        *self.account(id).lock().unwrap_or_else(|e| e.into_inner()) = pace;
    }

    /// Current usage of the Claude account `id` whose login is in `dir`; None as in [`Self::fetch`].
    pub async fn fetch_claude_account(&self, id: &str, dir: &Path, min_age: Duration) -> Option<ProviderUsage> {
        let pace = self.account(id);
        let mut usage = claude::fetch(&self.client, &pace, min_age, Some(dir)).await?;
        usage.account = Some(id.to_string());
        Some(usage)
    }

    /// Current usage for one provider. `None` means the provider isn't
    /// configured on this machine, or that Claude's API was asked less than `min_age` ago or
    /// is refusing requests; failures come back as `Some` with `error` set.
    pub async fn fetch(&self, provider: Provider, min_age: Duration) -> Option<ProviderUsage> {
        let res = match provider {
            Provider::Anthropic => claude::fetch(&self.client, &self.claude, min_age, None).await,
            Provider::OpenAi => codex::fetch().await,
            Provider::GitHubCopilot => copilot::fetch(&self.client).await,
            Provider::OpenCode => local::fetch_opencode().await,
            Provider::Hermes => local::fetch_hermes().await,
        };
        if let Some(u) = &res
            && let Some(e) = &u.error
        {
            tracing::debug!("usage {}: {e}", provider.display_name());
        }
        res
    }

    /// All configured providers, fetched concurrently, in [`ALL_PROVIDERS`] order.
    pub async fn fetch_all(&self, min_age: Duration) -> Vec<ProviderUsage> {
        let (a, b, c, d, e) = tokio::join!(
            self.fetch(Provider::Anthropic, min_age),
            self.fetch(Provider::OpenAi, min_age),
            self.fetch(Provider::GitHubCopilot, min_age),
            self.fetch(Provider::OpenCode, min_age),
            self.fetch(Provider::Hermes, min_age),
        );
        [a, b, c, d, e].into_iter().flatten().collect()
    }
}

/// Human-readable reqwest error without URLs or headers.
pub(crate) fn describe_reqwest(e: reqwest::Error) -> String {
    if e.is_timeout() {
        "request timed out".into()
    } else if e.is_connect() {
        "connection failed (offline?)".into()
    } else {
        let s = e.without_url().to_string();
        util::one_line(&s, 160)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fetcher_builds() {
        let f = UsageFetcher::default();
        let _ = f.clone();
    }
}
