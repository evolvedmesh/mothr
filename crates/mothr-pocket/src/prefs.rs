//! What the app remembers on this device: the paired computers and how the user likes it.

use crate::platform::platform;
use gpui_kit::{App, Global};
use mothr_core::{AgentKind, ChatDetail, NotifyPrefs, PermissionMode, ThemePreference};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// A paired computer. The link holds its token.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Computer {
    pub link: String,
    /// What the user calls it.
    pub name: Option<String>,
    /// What it calls itself, once it has said.
    pub host: Option<String>,
}

impl Computer {
    pub fn label(&self) -> String {
        self.name.clone().or_else(|| self.host.clone()).unwrap_or_else(|| "Computer".into())
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Prefs {
    pub computers: Vec<Computer>,
    /// The link of the computer on screen.
    pub current: Option<String>,
    pub theme: ThemePreference,
    /// The size of everything, on top of the device's own text size.
    pub scale: f32,
    pub compact_chats: bool,
    pub show_thinking: bool,
    pub run_in_background: bool,
    /// What this device notifies about, and how. The shells read it from what is saved.
    pub notifications: NotifyPrefs,
    /// A browser was offered notifications, and the user put the offer away.
    pub notifications_offered: bool,
    /// Seconds a request waits for an answer from elsewhere before the phone rings for it.
    pub ring_after: u32,
    /// Ring when the phone is silenced too, as an alarm does.
    pub ring_on_silent: bool,
    /// Download new versions of the app before they are asked for. Off, they are only offered.
    pub auto_update: bool,
    /// What the next new chat starts with.
    pub last_agent: Option<AgentKind>,
    pub last_mode: BTreeMap<String, PermissionMode>,
    pub last_project: Option<std::path::PathBuf>,
    /// Repos whose new chats get a worktree of their own, or don't.
    pub worktree: BTreeMap<String, bool>,
    /// What another version of the app keeps here.
    #[serde(flatten)]
    pub rest: serde_json::Map<String, serde_json::Value>,
}

impl Default for Prefs {
    fn default() -> Self {
        Self {
            computers: vec![],
            current: None,
            theme: ThemePreference::System,
            scale: 1.0,
            compact_chats: true,
            show_thinking: false,
            run_in_background: true,
            notifications: NotifyPrefs::default(),
            notifications_offered: false,
            ring_after: 0,
            ring_on_silent: false,
            auto_update: false,
            last_agent: None,
            last_mode: BTreeMap::new(),
            last_project: None,
            worktree: BTreeMap::new(),
            rest: serde_json::Map::new(),
        }
    }
}

impl Prefs {
    fn parse(saved: &str) -> Self {
        serde_json::from_str(saved).unwrap_or_else(|e| {
            tracing::warn!("couldn't read what was saved: {e}");
            // One bad setting must not unpair every computer.
            let value: serde_json::Value = serde_json::from_str(saved).unwrap_or_default();
            Self {
                computers: value.get("computers").cloned().and_then(|c| serde_json::from_value(c).ok()).unwrap_or_default(),
                current: value.get("current").and_then(|c| c.as_str()).map(str::to_string),
                ..Self::default()
            }
        })
    }

    pub fn detail(&self) -> ChatDetail {
        if self.compact_chats { ChatDetail::Compact } else { ChatDetail::Full }
    }
}

impl Global for Prefs {}

pub fn load(cx: &mut App) {
    let prefs = platform(cx).load().map(|s| Prefs::parse(&s)).unwrap_or_default();
    cx.set_global(prefs);
}

pub fn prefs(cx: &App) -> &Prefs {
    cx.global::<Prefs>()
}

/// Change what is remembered, and save it when it is different.
pub fn update<R>(cx: &mut App, f: impl FnOnce(&mut Prefs) -> R) -> R {
    let before = prefs(cx).clone();
    let r = f(cx.global_mut::<Prefs>());
    if *prefs(cx) != before {
        match serde_json::to_string(prefs(cx)) {
            Ok(json) => platform(cx).save(&json),
            Err(e) => tracing::warn!("couldn't save the settings: {e}"),
        }
    }
    r
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_the_kotlin_app_saved_still_pairs() {
        let p = Prefs::parse(r#"{"computers":[{"link":"http://a/?token=t","name":null,"host":"desk"}],"current":"http://a/?token=t","theme":"dark","last_agent":"claude_code","run_in_background":false}"#);
        assert_eq!(p.computers[0].label(), "desk");
        assert_eq!((p.theme, p.last_agent, p.run_in_background), (ThemePreference::Dark, Some(AgentKind::ClaudeCode), false));
    }

    #[test]
    fn a_bad_setting_keeps_the_computers() {
        let p = Prefs::parse(r#"{"computers":[{"link":"http://a/?token=t"}],"theme":"sepia"}"#);
        assert_eq!(p.computers.len(), 1);
        assert_eq!(p.theme, ThemePreference::System);
    }

    #[test]
    fn unknown_settings_are_kept() {
        let p = Prefs::parse(r#"{"computers":[],"later":{"a":1}}"#);
        assert!(serde_json::to_string(&p).unwrap().contains(r#""later":{"a":1}"#));
    }
}
