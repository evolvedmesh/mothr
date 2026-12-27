//! Two Claude accounts: signing in to a second one, choosing it for a workspace or a chat, moving
//! a chat between them, and removing it. Runs against a throwaway `MOTHR_HOME` and
//! `CLAUDE_CONFIG_DIR`, and a stand-in for the `claude` binary that notes what it ran on.
#![cfg(unix)]

use mothr_core::*;
use mothr_hub::Hub;
use std::path::Path;
use std::time::{Duration, Instant};

/// Signs in with any code but "wrong", and answers each message with a finished turn.
const CLAUDE: &str = r#"#!/bin/sh
dir="$CLAUDE_CONFIG_DIR"
case "$1 $2" in
  "--version "*) echo '2.2.0 (Claude Code)'; exit;;
  "auth status")
    if [ -f "$dir/.credentials.json" ]; then
      echo "{\"loggedIn\": true, \"email\": \"$(cat "$dir/.credentials.json")\", \"orgId\": \"o\", \"subscriptionType\": \"max\", \"planTier\": \"max_5x\"}"
    else echo '{"loggedIn": false}'; exit 1; fi; exit;;
  "auth login")
    echo 'Opening browser to sign in…'; echo 'https://claude.ai/oauth/authorize?code=true'; printf 'Paste code here if prompted > '
    read -r code
    [ "$code" = wrong ] && { echo "Couldn't log in: That code wasn't accepted."; exit 1; }
    printf '%s' "$code" > "$dir/.credentials.json"; exit;;
  "auth logout") echo "logout $dir" >> "$MOTHR_HOME/runs"; exit;;
esac
echo "run $dir key=$ANTHROPIC_API_KEY $*" >> "$MOTHR_HOME/runs"
case "$*" in *"--output-format text"*) echo 'A title'; exit;; esac
name=Opus; case "$dir" in *accounts*) name='Work Opus';; esac
while read -r line; do
  case "$line" in
    *'"initialize"'*) echo "{\"type\":\"control_response\",\"response\":{\"subtype\":\"success\",\"request_id\":\"mothr-1\",\"response\":{\"models\":[{\"value\":\"opus\",\"displayName\":\"$name\"}],\"commands\":[{\"name\":\"compact\",\"description\":\"\"}]}}}";;
    *'"type":"user"'*)
      echo '{"type":"system","subtype":"init","session_id":"conversation-1","model":"opus"}'
      echo '{"type":"rate_limit_event","rate_limit_info":{"unifiedWindows":{"five_hour":{"utilization":0.5,"status":"allowed"}}}}'
      echo '{"type":"result","subtype":"success","is_error":false,"result":"ok","session_id":"conversation-1"}';;
  esac
done
"#;

fn wait<T>(what: &str, mut f: impl FnMut() -> Option<T>) -> T {
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        if let Some(v) = f() {
            return v;
        }
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn chat(project: &Path, account: Option<&str>) -> AppCommand {
    AppCommand::NewSession {
        agent: AgentKind::ClaudeCode,
        kind: SessionKind::Chat,
        project: project.to_path_buf(),
        mode: PermissionMode::Ask,
        model: None,
        effort: None,
        context: None,
        prompt: Some("hello".into()),
        workspace: None,
        extra_projects: vec![],
        worktree: None,
        account: account.map(Into::into),
    }
}

#[test]
fn a_second_claude_account() {
    const AGENT: AgentKind = AgentKind::ClaudeCode;
    let tmp = std::env::temp_dir().join(format!("mothr-accounts-{}-{}", std::process::id(), chrono::Utc::now().timestamp_nanos_opt().unwrap_or(0)));
    let (home, main, repo) = (tmp.join("mothr"), tmp.join("claude-home"), tmp.join("repo"));
    for d in [&home, &main, &repo] {
        std::fs::create_dir_all(d).unwrap();
    }
    std::fs::write(main.join(".credentials.json"), "me@home.org").unwrap();
    std::fs::write(main.join("CLAUDE.md"), "be brief").unwrap();
    std::fs::write(main.join(".claude.json"), r#"{"mcpServers": {"notes": {"command": "notes"}}}"#).unwrap();
    // SAFETY: this test binary runs this one test, so nothing else reads the environment.
    unsafe {
        std::env::set_var("MOTHR_HOME", &home);
        std::env::set_var("CLAUDE_CONFIG_DIR", &main);
        std::env::set_var("ANTHROPIC_API_KEY", "key-of-the-user");
    }
    let claude = tmp.join("claude");
    std::fs::write(&claude, CLAUDE).unwrap();
    std::fs::set_permissions(&claude, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    let mut settings = Settings { project_roots: vec![tmp.join("none")], usage_poll_secs: 0, github_actions: false, ..Default::default() };
    for kind in AgentKind::ALL {
        settings.agents.insert(kind, AgentOverride { disabled: kind != AGENT, program: (kind == AGENT).then(|| claude.clone()), ..Default::default() });
    }
    let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().unwrap();
    let hub = Hub::start(rt.handle().clone(), settings.clone());
    let accounts = || hub.snapshot().accounts;
    let runs = || std::fs::read_to_string(home.join("runs")).unwrap_or_default();
    // The runs of chats (they carry Mothr's own tool), not the probes for models.
    let last_run = |n: usize| wait("the chat's agent to start", || {
        let all: Vec<String> = runs().lines().filter(|l| l.contains("mcp__mothr__")).map(Into::into).collect();
        (all.len() >= n).then(|| all[n - 1].clone())
    });
    let idle = |id| wait("the turn to end", || (hub.session(id)?.meta.status == SessionStatus::Idle && hub.session(id)?.meta.agent_session_id.is_some()).then_some(()));

    // There is only the login Claude Code has anyway, and nothing to choose.
    wait("the main login", || accounts()[0].email.clone().filter(|e| e == "me@home.org"));
    assert_eq!(accounts().len(), 1);
    assert_eq!(accounts()[0].plan.as_deref(), Some("Max 5x"));
    assert!(account_choices(&accounts(), AGENT).is_empty());

    // Add one: a wrong code ends the sign-in, the right one signs it in.
    assert!(hub.dispatch(AppCommand::AddAccount { agent: AgentKind::Codex, name: String::new() }).is_err());
    hub.dispatch(AppCommand::AddAccount { agent: AGENT, name: " Work ".into() }).unwrap();
    let work = accounts()[1].id.clone();
    let url = || accounts()[1].sign_in.clone().and_then(|s| s.url);
    let code = |code: &str| hub.dispatch(AppCommand::AccountSignInCode { agent: AGENT, id: work.clone(), code: code.into() });
    assert!(wait("the sign-in page", url).starts_with("https://claude.ai/oauth/"));
    assert!(hub.dispatch(chat(&repo, Some(&work))).is_err(), "it has no login yet");
    code("wrong").unwrap();
    wait("the sign-in to fail", || accounts()[1].sign_in.is_none().then_some(()));
    assert_eq!(accounts()[1].signed_in, Some(false));
    assert!(code("late").is_err());
    hub.dispatch(AppCommand::AccountSignIn { agent: AGENT, id: work.clone() }).unwrap();
    wait("the sign-in page", url);
    code("me@work.com\n").unwrap();
    wait("the second login", || (accounts()[1].signed_in == Some(true)).then_some(()));
    assert_eq!((accounts()[1].label(), accounts()[1].detail()), ("Work".into(), "me@work.com · Max 5x".into()));
    wait("its own models", || accounts()[1].models.first().filter(|m| m.name == "Work Opus").cloned());

    // Its folder has the login; the rest is the user's own.
    let dir = account_dir(AGENT, &work);
    assert_eq!(std::fs::read_to_string(dir.join("CLAUDE.md")).unwrap(), "be brief");
    assert_eq!(std::fs::read_to_string(main.join(".credentials.json")).unwrap(), "me@home.org");

    // A chat runs on the main account, unless its workspace or the user says otherwise.
    let first = hub.dispatch(chat(&repo, None)).unwrap().unwrap();
    let run = last_run(1);
    assert!(run.starts_with(&format!("run {} key=key-of-the-user ", main.display())), "{run}");
    let ws = hub.snapshot().workspaces[0].id;
    hub.dispatch(AppCommand::SetWorkspaceAccount { id: ws, account: Some(work.clone()) }).unwrap();
    // Renaming it from a view that knows no accounts keeps the account.
    hub.dispatch(AppCommand::UpdateWorkspace { workspace: Workspace { account: None, name: "Office".into(), ..hub.snapshot().workspaces[0].clone() } }).unwrap();
    assert_eq!(hub.snapshot().workspaces[0].account.as_ref(), Some(&work));
    let second = hub.dispatch(chat(&repo, None)).unwrap().unwrap();
    let run = last_run(2);
    assert!(run.starts_with(&format!("run {} key= ", dir.display())), "the user's API key must not win over the account: {run}");
    assert!(run.contains("mothr-mcp/"), "the user's MCP servers come along: {run}");
    assert_eq!(hub.session(second).unwrap().meta.account.as_ref(), Some(&work));
    let third = hub.dispatch(chat(&repo, Some(MAIN_ACCOUNT))).unwrap().unwrap();
    assert!(last_run(3).starts_with(&format!("run {} ", main.display())));
    assert_eq!(hub.session(third).unwrap().meta.account, None);

    // Each account has limits of its own.
    for id in [first, second, third] {
        idle(id);
    }
    let mut limits: Vec<Option<String>> = wait("both accounts' limits", || Some(hub.snapshot().usage).filter(|u| u.len() == 2)).into_iter().map(|u| u.account).collect();
    limits.sort();
    assert_eq!(limits, [None, Some(work.clone())]);

    // Moving a chat goes on with the same conversation on the other account, and says so.
    hub.dispatch(AppCommand::SetAccount { id: first, account: Some(work.clone()) }).unwrap();
    let run = last_run(4);
    assert!(run.starts_with(&format!("run {} ", dir.display())) && run.contains("--resume conversation-1"), "{run}");
    assert!(hub.session(first).unwrap().entries.iter().any(|e| matches!(e, Entry::Notice { text, .. } if text.starts_with("Switched to Work"))));
    assert!(hub.dispatch(AppCommand::SetAccount { id: first, account: Some("nope".into()) }).is_err());

    // A restarted hub knows them, and what the chats run on.
    hub.shutdown();
    let hub = Hub::start(rt.handle().clone(), settings);
    assert_eq!(hub.snapshot().accounts.iter().map(AgentAccount::label).collect::<Vec<_>>(), ["me@home.org", "Work"]);
    assert_eq!(hub.session(first).unwrap().meta.account.as_ref(), Some(&work));

    // Removing one signs it out and leaves what was shared. Its chats don't move on their own.
    assert!(hub.dispatch(AppCommand::RemoveAccount { agent: AGENT, id: MAIN_ACCOUNT.into() }).is_err());
    std::fs::write(main.join("projects/kept"), "").unwrap();
    hub.dispatch(AppCommand::RemoveAccount { agent: AGENT, id: work.clone() }).unwrap();
    wait("the folder to go", || (!dir.exists()).then_some(()));
    assert!(runs().contains(&format!("logout {}", dir.display())));
    assert!(main.join("projects/kept").exists() && main.join("CLAUDE.md").exists());
    let s = hub.snapshot();
    assert_eq!((s.accounts.len(), s.workspaces[0].account.clone()), (1, None));
    assert!(s.usage.iter().all(|u| u.account.is_none()));
    let e = hub.dispatch(AppCommand::Resume { id: first }).unwrap_err().to_string();
    assert!(e.contains("was removed"), "{e}");
    hub.dispatch(AppCommand::SetAccount { id: first, account: None }).unwrap();
    hub.dispatch(AppCommand::Resume { id: first }).unwrap();
    assert!(last_run(5).starts_with(&format!("run {} ", main.display())));
    hub.shutdown();
    let _ = std::fs::remove_dir_all(&tmp);
}
