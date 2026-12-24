//! A hub started after Claude Code was updated offers the new version's models without a chat
//! being run first, and shows the limits it last saw. Runs against a throwaway `MOTHR_HOME` and
//! a stand-in for the `claude` binary.
#![cfg(unix)]

use mothr_core::*;
use mothr_hub::Hub;
use std::path::Path;
use std::time::{Duration, Instant};

/// A `claude` of `version` that offers one model and answers nothing else.
fn install_claude(path: &Path, version: &str, model: &str) {
    use std::os::unix::fs::PermissionsExt;
    let init = serde_json::json!({"type": "control_response", "response": {"subtype": "success", "request_id": "mothr-1", "response": {
        "models": [{"value": "opus", "displayName": model}],
        "commands": [{"name": "compact", "description": "Compact"}],
    }}});
    let new = path.with_extension("new");
    std::fs::write(&new, format!("#!/bin/sh\nif [ \"$1\" = --version ]; then echo '{version} (Claude Code)'; exit; fi\nread -r line\necho '{init}'\ncat >/dev/null\n")).unwrap();
    std::fs::set_permissions(&new, std::fs::Permissions::from_mode(0o755)).unwrap();
    std::fs::rename(&new, path).unwrap();
}

#[test]
fn an_updated_agents_models_are_learned_at_start() {
    let home = std::env::temp_dir().join(format!("mothr-models-test-{}-{}", std::process::id(), chrono::Utc::now().timestamp_nanos_opt().unwrap_or(0)));
    std::fs::create_dir_all(&home).unwrap();
    // SAFETY: this test binary runs this one test, so nothing else reads the environment.
    unsafe { std::env::set_var("MOTHR_HOME", &home) };
    let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().unwrap();

    let claude = home.join("claude");
    let mut settings = Settings { project_roots: vec![home.clone()], usage_poll_secs: 0, ..Default::default() };
    for kind in AgentKind::ALL {
        settings.agents.insert(kind, AgentOverride { disabled: kind != AgentKind::ClaudeCode, ..Default::default() });
    }
    settings.agents.get_mut(&AgentKind::ClaudeCode).unwrap().program = Some(claude.clone());

    let offers = |hub: &Hub, model: &str| {
        let deadline = Instant::now() + Duration::from_secs(20);
        loop {
            let models: Vec<String> = hub.snapshot().agent_models.get(&AgentKind::ClaudeCode).into_iter().flatten().map(|m| m.name.clone()).collect();
            if models == [model] {
                return;
            }
            assert!(Instant::now() < deadline, "wanted {model}, still offering {models:?}");
            std::thread::sleep(Duration::from_millis(20));
        }
    };

    // A list cached by a Mothr that didn't note where it came from is learned again.
    let old = serde_json::json!({"claude_code": [ModelInfo { efforts: vec!["high".into()], ..ModelInfo::new("opus", "Opus 5", None) }]});
    std::fs::create_dir_all(data_dir()).unwrap();
    std::fs::write(data_dir().join("models.json"), old.to_string()).unwrap();
    install_claude(&claude, "2.1.0", "Opus 5.5");
    offers(&Hub::start(rt.handle().clone(), settings.clone()), "Opus 5.5");

    // Limits seen before a restart: still there after it, but for a window that has reset.
    let now = chrono::Utc::now();
    let window = |label: &str, hours| LimitWindow { kind: WindowKind::Other, label: label.into(), used_fraction: 0.4, resets_at: Some(now + chrono::Duration::hours(hours)), used: None, limit: None, detail: None };
    let usage = ProviderUsage { windows: vec![window("running", 2), window("reset", -2)], ..ProviderUsage::new(Provider::Anthropic, "test") };
    std::fs::write(data_dir().join("usage.json"), serde_json::json!({"claude": usage}).to_string()).unwrap();

    install_claude(&claude, "2.1.1", "Opus 5.6");
    let hub = Hub::start(rt.handle().clone(), settings);
    let shown: Vec<String> = hub.snapshot().usage.iter().flat_map(|u| u.windows.iter().map(|w| w.label.clone())).collect();
    assert_eq!(shown, ["running"]);
    offers(&hub, "Opus 5.6");
    let _ = std::fs::remove_dir_all(&home);
}
