//! The user's own GitHub notifications (github.com/notifications) through the `gh` CLI: the unread
//! ones that are about them.
//!
//! Everything here blocks (it starts `gh`); call it off the UI thread.

use crate::{explain, gh, gh_path, run};
use serde_json::Value;

/// An unread notification.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Thread {
    pub id: String,
    /// GitHub's word for why the user gets it ("mention", "review_requested").
    pub reason: String,
    /// The issue's or pull request's title.
    pub title: String,
    /// "owner/name"
    pub repo: String,
    /// The page to open.
    pub url: String,
    /// When something last happened in it, as GitHub writes it.
    pub updated_at: String,
}

impl Thread {
    pub fn says(&self) -> &'static str {
        match self.reason.as_str() {
            "mention" => "You were mentioned",
            "team_mention" => "Your team was mentioned",
            "review_requested" => "Your review was requested",
            "assign" => "You were assigned",
            "author" => "News on something you opened",
            "comment" => "News in a thread you're in",
            "invitation" => "You were invited",
            "security_alert" => "Security alert",
            "approval_requested" => "A deployment waits for you",
            _ => "GitHub notification",
        }
    }
}

/// The unread notifications the user takes part in or is mentioned in, newest first.
pub fn unread() -> Result<Vec<Thread>, String> {
    let program = gh_path().ok_or("GitHub CLI isn't installed")?;
    let mut cmd = gh(&program);
    cmd.args(["api", "--hostname", crate::HOST, "notifications?participating=true&per_page=50"]);
    let out = run(cmd).ok_or("GitHub didn't answer")?;
    if !out.ok {
        return Err(explain(&out.stderr));
    }
    parse(&out.stdout).ok_or_else(|| "GitHub sent something Mothr didn't understand".to_string())
}

fn parse(json: &str) -> Option<Vec<Thread>> {
    let v: Value = serde_json::from_str(json).ok()?;
    let s = |t: &Value, path: &str| t.pointer(path).and_then(Value::as_str).unwrap_or_default().to_string();
    Some(
        v.as_array()?
            .iter()
            .filter(|t| t.get("unread").and_then(Value::as_bool) != Some(false))
            .filter_map(|t| {
                let repo = s(t, "/repository/full_name");
                Some(Thread {
                    id: t.get("id")?.as_str()?.to_string(),
                    // What the user did themselves is no news.
                    reason: Some(s(t, "/reason")).filter(|r| r != "state_change")?,
                    title: s(t, "/subject/title"),
                    url: page(&s(t, "/subject/url"), &repo),
                    repo,
                    updated_at: s(t, "/updated_at"),
                })
            })
            .collect(),
    )
}

/// The page for what the API names by its own address.
fn page(api: &str, repo: &str) -> String {
    let home = format!("https://github.com/{repo}");
    let Some(rest) = api.strip_prefix(&format!("https://api.github.com/repos/{repo}/")) else { return home };
    match rest.split_once('/') {
        Some(("issues", n)) if n.parse::<u64>().is_ok() => format!("{home}/issues/{n}"),
        Some(("pulls", n)) if n.parse::<u64>().is_ok() => format!("{home}/pull/{n}"),
        Some(("commits", sha)) if sha.bytes().all(|b| b.is_ascii_hexdigit()) => format!("{home}/commit/{sha}"),
        _ => home,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_what_github_sends() {
        let json = r#"[
            {"id":"11","unread":true,"reason":"review_requested","updated_at":"2026-01-02T03:04:05Z",
             "subject":{"title":"Faster cache","url":"https://api.github.com/repos/acme/widgets/pulls/7","type":"PullRequest"},
             "repository":{"full_name":"acme/widgets"}},
            {"id":"12","unread":false,"reason":"mention","updated_at":"x","subject":{"title":"Read","url":null},"repository":{"full_name":"acme/widgets"}},
            {"id":"13","unread":true,"reason":"state_change","updated_at":"x","subject":{"title":"Mine","url":null},"repository":{"full_name":"acme/widgets"}},
            {"id":"14","unread":true,"reason":"new_reason","updated_at":"x","subject":{"title":"v2","url":"https://api.github.com/repos/acme/widgets/releases/9"},"repository":{"full_name":"acme/widgets"}}
        ]"#;
        let all = parse(json).unwrap();
        let said: Vec<_> = all.iter().map(|t| (t.id.as_str(), t.says(), t.url.as_str())).collect();
        assert_eq!(
            said,
            [
                ("11", "Your review was requested", "https://github.com/acme/widgets/pull/7"),
                ("14", "GitHub notification", "https://github.com/acme/widgets"),
            ]
        );
        assert_eq!(parse("{}"), None);
    }
}
