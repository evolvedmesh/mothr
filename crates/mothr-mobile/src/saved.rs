//! What the app saves on the phone, as far as the background work reads it. `mothr-pocket` writes
//! it (`Platform::save`) and owns the rest of the format.

use crate::bridge::{Ring, shell};
use mothr_core::NotifyPrefs;
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::HashMap;

const STATE: &str = "state";
const BACKGROUND: &str = "background";

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct Saved {
    pub computers: Vec<Computer>,
    pub notifications: NotifyPrefs,
    /// Seconds before a request rings.
    pub ring_after: u32,
    pub ring_on_silent: bool,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Computer {
    pub link: String,
    /// What the user called it.
    #[serde(default)]
    pub name: Option<String>,
    /// What it calls itself.
    #[serde(default)]
    pub host: Option<String>,
}

impl Computer {
    /// Its address: names it where the link's token has no business (a notification's intent).
    pub fn id(&self) -> &str {
        self.link.split('?').next().unwrap_or_default().trim_end_matches('/')
    }

    fn address(&self) -> &str {
        self.id().split("//").last().unwrap_or_default()
    }

    pub fn name(&self) -> &str {
        self.name.as_deref().or(self.host.as_deref()).filter(|n| !n.is_empty()).unwrap_or(self.address())
    }
}

impl Saved {
    pub const fn new() -> Self {
        Self { computers: Vec::new(), notifications: NotifyPrefs::new(), ring_after: 0, ring_on_silent: false }
    }

    pub fn ring(&self) -> Ring {
        Ring { after_secs: self.ring_after, on_silent: self.ring_on_silent }
    }

    pub fn link_of(&self, id: &str) -> Option<String> {
        self.computers.iter().find(|c| c.id() == id).map(|c| c.link.clone())
    }

    /// Its name, after its address when another has the same name.
    pub fn label(&self, computer: &Computer) -> String {
        let shared = self.computers.iter().any(|c| c.id() != computer.id() && c.name().eq_ignore_ascii_case(computer.name()));
        if shared { format!("{} · {}", computer.address(), computer.name()) } else { computer.name().to_string() }
    }
}

fn parse(state: &str) -> Saved {
    serde_json::from_str(state).unwrap_or_else(|e| {
        log::warn!("saved state: {e}");
        Saved::default()
    })
}

/// The saved state, or on the first run after the update what the Compose app knew.
pub fn read() -> Option<String> {
    let device = &shell().device;
    let old = device.legacy();
    let Some(state) = device.read(STATE.into()) else {
        return (!old.is_empty()).then(|| from_compose(&old).to_string());
    };
    // Taken over and saved in the new shape: the old copy of the tokens can go.
    if !old.is_empty() && !parse(&state).computers.is_empty() {
        set_in_background(in_background());
        device.forget_legacy();
    }
    Some(state)
}

pub fn write(state: &str) {
    shell().device.write(STATE.into(), state.to_string());
}

pub fn load() -> Saved {
    read().map(|s| parse(&s)).unwrap_or_default()
}

/// Whether to stay connected while the app is off the screen.
pub fn in_background() -> bool {
    let device = &shell().device;
    match device.read(BACKGROUND.into()) {
        Some(on) => on == "true",
        None => device.legacy().get("run_in_background").is_none_or(|on| on != "false"),
    }
}

pub fn set_in_background(on: bool) {
    shell().device.write(BACKGROUND.into(), on.to_string());
}

/// The settings of the Compose app (`computers` is a list of ids, `computer.<id>.link` …).
fn from_compose(old: &HashMap<String, String>) -> Value {
    let get = |key: &str| old.get(key).filter(|v| !v.is_empty());
    let flag = |key: &str| get(key).map(|v| v == "true");
    let ids = get("computers").map(|s| s.split(',').filter(|i| !i.is_empty()).collect::<Vec<_>>()).unwrap_or_default();
    let mut computers: Vec<Value> = ids
        .iter()
        .filter_map(|id| {
            let field = |name: &str| get(&format!("computer.{id}.{name}"));
            Some(json!({ "link": field("link")?, "name": field("name"), "host": field("host") }))
        })
        .collect();
    // Before several computers could be paired there was one link.
    if let Some(link) = get("pairing_link") {
        computers.push(json!({ "link": link, "name": null, "host": null }));
    }
    let current = get("current_computer").and_then(|id| get(&format!("computer.{id}.link")));
    let mut out = json!({ "computers": computers });
    for (key, value) in [
        ("current", current.map(|v| json!(v))),
        ("theme", get("theme_mode").map(|v| json!(v))),
        ("last_agent", get("last_agent").map(|v| json!(v))),
        ("run_in_background", flag("run_in_background").map(|v| json!(v))),
        ("auto_update", flag("auto_update").map(|v| json!(v))),
        ("compact_chats", flag("compact_chats").map(|v| json!(v))),
    ] {
        if let Some(value) = value {
            out[key] = value;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pairings_of_the_compose_app_carry_over() {
        let old = [
            ("computers", "a1,b2,gone"),
            ("computer.a1.link", "http://10.0.0.2:7979/?token=secret-a"),
            ("computer.a1.host", "workstation"),
            ("computer.b2.link", "https://b.example/?token=secret-b"),
            ("computer.b2.name", "Laptop"),
            ("current_computer", "b2"),
            ("run_in_background", "false"),
            ("theme_mode", "dark"),
        ];
        let state = from_compose(&old.map(|(k, v)| (k.to_string(), v.to_string())).into());
        let saved = parse(&state.to_string());
        assert_eq!(saved.computers.iter().map(Computer::name).collect::<Vec<_>>(), ["workstation", "Laptop"]);
        assert_eq!(state["current"], "https://b.example/?token=secret-b");
        assert_eq!(saved.link_of("http://10.0.0.2:7979").as_deref(), Some("http://10.0.0.2:7979/?token=secret-a"));
        assert_eq!((&state["run_in_background"], &state["theme"]), (&json!(false), &json!("dark")));
    }

    #[test]
    fn a_single_link_from_before_carries_over() {
        let state = from_compose(&HashMap::from([("pairing_link".to_string(), "http://h:1/?token=t".to_string())]));
        assert_eq!(parse(&state.to_string()).computers[0].name(), "h:1");
    }

    #[test]
    fn a_choice_this_version_does_not_know_keeps_the_rest() {
        let saved = parse(r#"{"computers":[{"link":"http://a:1/?token=x"}],"notifications":{"finished":"notify","tea_ready":"ring","question":"sing"},"ring_after":30}"#);
        assert_eq!((saved.computers.len(), saved.ring().after_secs), (1, 30));
        assert!(saved.notifications.is_on(mothr_core::NotifyKind::Finished));
        assert!(saved.notifications.is_on(mothr_core::NotifyKind::Question));
    }

    #[test]
    fn computers_with_one_name_show_their_address() {
        let saved = parse(r#"{"computers":[{"link":"http://a:1/?token=x","host":"pc"},{"link":"http://b:1/?token=y","name":"PC"}],"future":1}"#);
        assert_eq!(saved.label(&saved.computers[0]), "a:1 · pc");
    }
}
