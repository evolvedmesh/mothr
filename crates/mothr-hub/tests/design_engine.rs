//! What a new design is made in: Claude Design (its first message is Claude Code's `/design`, no
//! design files are written) when Claude Code has `/design` and the user hasn't chosen Mothr's
//! files, else Mothr design files, with a notice when Claude Design was wanted but isn't there.
//! Runs against a throwaway `MOTHR_HOME`, with a stand-in for Claude Code that records what it is
//! sent.
#![cfg(unix)]

use mothr_core::*;
use mothr_hub::Hub;
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

fn wait(what: &str, mut done: impl FnMut() -> bool) {
    let until = Instant::now() + Duration::from_secs(20);
    while !done() {
        assert!(Instant::now() < until, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn start(rt: &tokio::runtime::Runtime, home: &Path, agent: &Path, engine: Option<DesignEngine>) -> Arc<Hub> {
    let mut settings = Settings { project_roots: vec![home.to_path_buf()], usage_poll_secs: 0, ..Default::default() };
    settings.agents.insert(AgentKind::ClaudeCode, AgentOverride { program: Some(agent.to_path_buf()), design_engine: engine, ..Default::default() });
    let hub = Hub::start(rt.handle().clone(), settings);
    wait("the stand-in agent to be found", || hub.snapshot().agents.iter().any(|a| a.kind == AgentKind::ClaudeCode && a.transport.is_some()));
    hub
}

fn design(project: &Path, prompt: &str) -> AppCommand {
    new_session(SessionKind::Design, project, Some(prompt))
}

fn new_session(kind: SessionKind, project: &Path, prompt: Option<&str>) -> AppCommand {
    AppCommand::NewSession {
        agent: AgentKind::ClaudeCode,
        kind,
        project: project.to_path_buf(),
        mode: PermissionMode::Ask,
        model: None,
        effort: None,
        context: None,
        prompt: prompt.map(Into::into),
        workspace: None,
        extra_projects: vec![],
        worktree: None,
        account: None,
    }
}

fn learn_commands(names: &[&str]) {
    let commands: std::collections::BTreeMap<AgentKind, Vec<CommandInfo>> =
        [(AgentKind::ClaudeCode, names.iter().map(|n| CommandInfo { name: (*n).into(), ..Default::default() }).collect())].into();
    std::fs::create_dir_all(data_dir()).unwrap();
    std::fs::write(data_dir().join("commands.json"), serde_json::to_vec(&commands).unwrap()).unwrap();
}

#[test]
fn designs_use_claude_design_when_it_is_there() {
    let home = std::env::temp_dir().join(format!("mothr-design-engine-{}-{}", std::process::id(), chrono::Utc::now().timestamp_nanos_opt().unwrap_or(0)));
    std::fs::create_dir_all(&home).unwrap();
    // SAFETY: this test binary runs this one test, so nothing else reads the environment.
    unsafe { std::env::set_var("MOTHR_HOME", &home) };
    let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().unwrap();

    // The stand-in answers `--version`, otherwise writes what it is sent to a file.
    let sent = home.join("sent.txt");
    let agent = home.join("claude-stand-in");
    std::fs::write(&agent, format!("#!/bin/sh\n[ \"$1\" = \"--version\" ] && echo \"2.0.0 (Claude Code)\" && exit 0\nexec cat >> '{}'\n", sent.display())).unwrap();
    std::fs::set_permissions(&agent, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    let was_sent = |text: &str| std::fs::read_to_string(&sent).unwrap_or_default().contains(text);

    // Claude Code with /design: a Claude Design chat that starts with the command and writes no files.
    learn_commands(&["compact", "design", "design-sync"]);
    let hub = start(&rt, &home, &agent, None);
    let one = home.join("one");
    std::fs::create_dir_all(&one).unwrap();
    let id = hub.dispatch(design(&one, "a login card")).unwrap().unwrap();
    assert_eq!(hub.session(id).unwrap().meta.design_engine, Some(DesignEngine::ClaudeDesign));
    wait("Claude Code to be sent /design", || was_sent("/design a login card"));
    assert!(!one.join("mothr-design").exists(), "Claude Design leaves the project alone");
    assert!(!hub.session(id).unwrap().entries.iter().any(|e| matches!(e, Entry::Notice { .. })));

    // Chosen against: Mothr's files, scaffolded, and the brief is sent as it is.
    let mut s = hub.settings();
    s.agents.entry(AgentKind::ClaudeCode).or_default().design_engine = Some(DesignEngine::MothrFiles);
    hub.update_settings(s);
    let two = home.join("two");
    std::fs::create_dir_all(&two).unwrap();
    let id = hub.dispatch(design(&two, "a pricing page")).unwrap().unwrap();
    assert_eq!(hub.session(id).unwrap().meta.design_engine, Some(DesignEngine::MothrFiles));
    assert!(two.join("mothr-design/system.json").is_file());
    wait("the brief to be sent", || was_sent("a pricing page"));
    assert!(!was_sent("/design a pricing page"));

    // A chat is not a design.
    let chat = hub.dispatch(new_session(SessionKind::Chat, &two, None)).unwrap().unwrap();
    assert_eq!(hub.session(chat).unwrap().meta.design_engine, None);

    // Without /design (an older Claude Code, or not signed in to claude.ai): Mothr's files, and it says so.
    hub.shutdown();
    drop(hub);
    learn_commands(&["compact", "design-sync"]);
    let hub = start(&rt, &home, &agent, None);
    let three = home.join("three");
    std::fs::create_dir_all(&three).unwrap();
    let id = hub.dispatch(design(&three, "a settings page")).unwrap().unwrap();
    let state = hub.session(id).unwrap();
    assert_eq!(state.meta.design_engine, Some(DesignEngine::MothrFiles));
    assert!(state.entries.iter().any(|e| matches!(e, Entry::Notice { text, .. } if text.contains("/design"))), "{:?}", state.entries);
    assert!(three.join("mothr-design/system.json").is_file());
    wait("the brief to be sent", || was_sent("a settings page"));
    assert!(!was_sent("/design a settings page"));
}
