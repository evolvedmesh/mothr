//! The claude.ai pages a Claude Code chat publishes (artifacts and designs), found in what it
//! says and in the results of the tools that publish them, so Mothr can show them as cards that
//! open in its web window.

use mothr_core::{claude_links, ClaudeLink};
use serde_json::Value;

/// Tools that publish a page: the built-in one and the artifacts connector's.
fn publishes(tool: &str) -> bool {
    tool == "Artifact" || ["publish_files", "publish_version", "edit_version", "create_from_type"].iter().any(|t| tool.ends_with(t))
}

/// The page a publishing tool made, from its result. The connector answers with JSON whose own
/// `url` and `title` are the page's (a `type` inside it describes the template, not the page).
pub(crate) fn published_page(tool: &str, output: &str) -> Option<ClaudeLink> {
    if !publishes(tool) {
        return None;
    }
    if let Ok(v) = serde_json::from_str::<Value>(output.trim())
        && let Some(url) = v["url"].as_str()
    {
        let mut link = claude_links(url).into_iter().next()?;
        link.title = v["title"].as_str().map(str::trim).filter(|t| !t.is_empty()).map(str::to_string);
        return Some(link);
    }
    claude_links(output).into_iter().next()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn publishing_tools_give_their_own_page() {
        let out = r#"{"authorship_notice":"x","url":"https://claude.ai/artifact/R6H","title":"Login Card","type":{"url":"https://claude.ai/artifact/QKN"}}"#;
        let link = published_page("mcp__claude-artifacts__publish_files", out).unwrap();
        assert_eq!((link.url.as_str(), link.title.as_deref()), ("https://claude.ai/artifact/R6H", Some("Login Card")));
        assert!(published_page("mcp__claude-artifacts__list_types", out).is_none());
        let plain = published_page("Artifact", "Published: https://claude.ai/code/artifact/abc-1.").unwrap();
        assert_eq!(plain.url, "https://claude.ai/code/artifact/abc-1");
        assert!(published_page("Bash", "see https://claude.ai/artifact/x").is_none());
    }
}
