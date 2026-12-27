//! A chat's way to a merged pull request: commit, push, open it, read its checks and reviews,
//! send them to the agent, merge. Runs against a throwaway `MOTHR_HOME`, a local bare repo for
//! `origin`, and stand-ins for `gh` and Claude Code, so nothing touches GitHub.
#![cfg(unix)]

use mothr_core::*;
use mothr_hub::Hub;
use std::path::Path;
use std::process::Command;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::broadcast::Receiver;

fn git(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(["-c", "user.name=Tester", "-c", "user.email=t@example.com", "-c", "commit.gpgsign=false"])
        .args(args)
        .output()
        .unwrap();
    assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8_lossy(&out.stdout).into_owned()
}

fn wait(what: &str, mut done: impl FnMut() -> bool) {
    let until = Instant::now() + Duration::from_secs(30);
    while !done() {
        assert!(Instant::now() < until, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// The next event `pick` takes, skipping the ones before it.
fn next<T>(rx: &mut Receiver<HubEvent>, what: &str, mut pick: impl FnMut(HubEvent) -> Option<T>) -> T {
    let until = Instant::now() + Duration::from_secs(30);
    loop {
        match rx.try_recv() {
            Ok(e) => {
                if let Some(t) = pick(e) {
                    return t;
                }
            }
            Err(_) => {
                assert!(Instant::now() < until, "timed out waiting for {what}");
                std::thread::sleep(Duration::from_millis(30));
            }
        }
    }
}

fn toast(rx: &mut Receiver<HubEvent>, what: &str) -> (NoticeLevel, String) {
    next(rx, what, |e| match e {
        HubEvent::Toast { level, text } => Some((level, text)),
        _ => None,
    })
}

fn script(path: &Path, body: &str) {
    std::fs::write(path, body).unwrap();
    std::fs::set_permissions(path, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
}

const PR_JSON: &str = r#"{"number":7,"title":"feat(app): generated message","url":"https://github.com/test/app/pull/7","state":"OPEN","isDraft":true,
"headRefName":"HEAD_BRANCH","baseRefName":"main","reviewDecision":"CHANGES_REQUESTED","mergeable":"MERGEABLE",
"statusCheckRollup":[{"__typename":"CheckRun","name":"test","workflowName":"CI","status":"COMPLETED","conclusion":"FAILURE","detailsUrl":"https://github.com/test/app/actions/runs/9/job/32"},
{"__typename":"CheckRun","name":"build","workflowName":"CI","status":"COMPLETED","conclusion":"SUCCESS","detailsUrl":"https://github.com/test/app/actions/runs/9/job/31"}]}"#;

const THREADS_JSON: &str = r#"{"data":{"repository":{"pullRequest":{
"reviewThreads":{"nodes":[{"id":"T1","isResolved":false,"isOutdated":false,"path":"src/lib.rs","line":42,"comments":{"nodes":[{"author":{"login":"alice"},"body":"Use a map here","url":"u"}]}}]},
"reviews":{"nodes":[]},"comments":{"nodes":[]}}}}}"#;

const FAKE_GH: &str = r#"#!/bin/sh
S="$FAKE_GH_STATE"
echo "$@" >> "$S/calls.log"
case "$1 $2" in
"api -i")
  if [ -f "$S/signed_out" ]; then echo "To get started with GitHub CLI, please run:  gh auth login" >&2; exit 1; fi
  printf 'HTTP/2.0 200 OK\r\nX-Oauth-Scopes: repo\r\n\r\n{"login":"octo"}'; exit 0;;
"api graphql") cat "$S/threads.json"; exit 0;;
"repo view") echo '{"defaultBranchRef":{"name":"main"},"squashMergeAllowed":true,"mergeCommitAllowed":false,"rebaseMergeAllowed":false}'; exit 0;;
"run list") echo '[]'; exit 0;;
"run view") printf 'build\tRun tests\t2026-12-01T10:00:00.0000000Z boom-in-tests\n'; exit 0;;
"pr view")
  if [ -f "$S/pr.json" ]; then cat "$S/pr.json"; exit 0; fi
  echo 'no pull requests found for branch' >&2; exit 1;;
"pr create")
  echo "$@" > "$S/create.args"
  head=$(echo "$@" | sed 's/.*--head \([^ ]*\).*/\1/')
  sed "s|HEAD_BRANCH|$head|" "$S/open.json" > "$S/pr.json"
  echo "https://github.com/test/app/pull/7"; exit 0;;
"pr merge")
  echo "$@" > "$S/merge.args"
  sed 's/"OPEN"/"MERGED"/' "$S/pr.json" > "$S/pr.tmp" && mv "$S/pr.tmp" "$S/pr.json"; exit 0;;
esac
echo "fake gh: unexpected: $*" >&2
exit 1
"#;

#[test]
fn a_chat_goes_from_edits_to_a_merged_pull_request() {
    let home = std::env::temp_dir().join(format!("mothr-pr-test-{}-{}", std::process::id(), chrono::Utc::now().timestamp_nanos_opt().unwrap_or(0)));
    std::fs::create_dir_all(&home).unwrap();
    let bin = home.join("bin");
    let state = home.join("fake-gh");
    std::fs::create_dir_all(&bin).unwrap();
    std::fs::create_dir_all(&state).unwrap();
    // SAFETY: this test binary runs this one test, so nothing else reads the environment.
    unsafe {
        std::env::set_var("MOTHR_HOME", &home);
        std::env::set_var("FAKE_GH_STATE", &state);
        std::env::set_var("PATH", format!("{}:{}", bin.display(), std::env::var("PATH").unwrap_or_default()));
    }
    script(&bin.join("gh"), FAKE_GH);
    std::fs::write(state.join("open.json"), PR_JSON).unwrap();
    std::fs::write(state.join("threads.json"), THREADS_JSON).unwrap();
    let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().unwrap();

    // A repo whose origin looks like GitHub's and is a local bare repo underneath.
    let bare = home.join("origin.git");
    let repo = home.join("app");
    std::fs::create_dir_all(&repo).unwrap();
    git(&home, &["init", "--bare", "-b", "main", bare.to_str().unwrap()]);
    git(&repo, &["init", "-b", "main"]);
    git(&repo, &["config", &format!("url.{}.pushInsteadOf", bare.display()), "https://github.com/test/app.git"]);
    git(&repo, &["remote", "add", "origin", "https://github.com/test/app.git"]);
    std::fs::write(repo.join("a.txt"), "one\n").unwrap();
    git(&repo, &["add", "-A"]);
    git(&repo, &["commit", "-m", "first"]);
    git(&repo, &["push", "-u", "origin", "main"]);
    git(&repo, &["remote", "set-head", "origin", "main"]);

    // The stand-in agent: version for detection, a canned text for one-shot `-p` calls, and
    // otherwise a process that says nothing (the chat shows what was sent as the user's messages).
    let agent = home.join("claude-stand-in");
    script(
        &agent,
        "#!/bin/sh\n[ \"$1\" = \"--version\" ] && echo \"2.0.0 (Claude Code)\" && exit 0\n[ \"$1\" = \"-p\" ] && printf 'feat(app): generated message\\n\\nWhat and why.\\n' && exit 0\nexec sleep 60\n",
    );
    let mut settings = Settings { project_roots: vec![home.clone()], usage_poll_secs: 0, ..Default::default() };
    settings.agents.insert(AgentKind::ClaudeCode, AgentOverride { program: Some(agent.clone()), ..Default::default() });
    let hub: Arc<Hub> = Hub::start(rt.handle().clone(), settings);
    wait("the stand-in agent to be found", || hub.snapshot().agents.iter().any(|a| a.kind == AgentKind::ClaudeCode && a.transport.is_some()));
    let mut rx = hub.subscribe();

    let id = hub
        .dispatch(AppCommand::NewSession {
            agent: AgentKind::ClaudeCode,
            kind: SessionKind::Chat,
            project: repo.clone(),
            mode: PermissionMode::Ask,
            model: None,
            effort: None,
            context: None,
            prompt: Some("Add a feature".into()),
            workspace: None,
            extra_projects: vec![],
            worktree: Some(WorktreeRequest::default()),
            account: None,
        })
        .unwrap()
        .unwrap();
    wait("the worktree", || hub.session(id).unwrap().meta.worktree.is_some_and(|w| !w.creating));
    let w = hub.session(id).unwrap().meta.worktree.unwrap();
    let status_of = |hub: &Arc<Hub>| hub.snapshot().pull_requests.into_iter().find(|s| s.chat == id);

    // Nothing changed yet: the checkout is read, there's no pull request, and nothing to commit.
    hub.dispatch(AppCommand::PrRefresh { id }).unwrap();
    wait("the first status", || status_of(&hub).is_some());
    let s = status_of(&hub).unwrap();
    assert_eq!(s.git.branch.as_deref(), Some(w.branch.as_str()));
    assert_eq!((s.git.base.as_deref(), s.git.uncommitted, s.git.pushed), (Some("main"), 0, false));
    assert_eq!(s.git.github.as_deref(), Some("test/app"));
    assert!(s.pr.is_none());
    let err = hub.dispatch(AppCommand::GitCommit { id, message: "  ".into(), paths: None }).unwrap_err();
    assert!(err.to_string().contains("commit message"), "{err}");

    // The agent's edits; a commit message drafted from them, then committed.
    std::fs::write(w.path.join("feature.txt"), "new\n").unwrap();
    hub.dispatch(AppCommand::PrDraft { id, what: PrDraftKind::Commit, generate: true }).unwrap();
    let (title, body, generated) = next(&mut rx, "the drafted message", |e| match e {
        HubEvent::PrDraft { what: PrDraftKind::Commit, title, body, generated, error: None, .. } => Some((title, body, generated)),
        _ => None,
    });
    assert_eq!((title.as_str(), body.as_str(), generated), ("feat(app): generated message", "What and why.", true));
    hub.dispatch(AppCommand::GitCommit { id, message: format!("{title}\n\n{body}"), paths: None }).unwrap();
    let (level, text) = toast(&mut rx, "the commit");
    assert_eq!(level, NoticeLevel::Info, "{text}");
    assert!(text.starts_with("Committed ") && text.contains("feat(app): generated message"), "{text}");
    assert_eq!(git(&w.path, &["status", "--porcelain"]).trim(), "");

    // Not signed in: nothing is pushed, and it says why.
    std::fs::write(state.join("signed_out"), "").unwrap();
    hub.dispatch(AppCommand::GitPush { id }).unwrap();
    let (level, text) = toast(&mut rx, "the sign-in refusal");
    assert_eq!((level, text.as_str()), (NoticeLevel::Error, "Sign in to GitHub first"));
    assert!(!git(&bare, &["branch", "--list"]).contains("mothr/"));
    std::fs::remove_file(state.join("signed_out")).unwrap();

    // Signed in: the branch is published, and the status says so.
    hub.dispatch(AppCommand::GitPush { id }).unwrap();
    let (level, text) = toast(&mut rx, "the push");
    assert_eq!((level, text.as_str()), (NoticeLevel::Info, format!("Pushed {}", w.branch).as_str()));
    assert!(git(&bare, &["branch", "--list"]).contains(&w.branch));
    wait("the pushed status", || status_of(&hub).is_some_and(|s| s.git.pushed && s.git.unpushed == 0));

    // The pull request text starts from the commits; opening it keeps it with the chat.
    hub.dispatch(AppCommand::PrDraft { id, what: PrDraftKind::PullRequest, generate: false }).unwrap();
    let title = next(&mut rx, "the pull request fallback", |e| match e {
        HubEvent::PrDraft { what: PrDraftKind::PullRequest, title, generated: false, error: None, .. } => Some(title),
        _ => None,
    });
    assert_eq!(title, "feat(app): generated message");
    hub.dispatch(AppCommand::PrCreate { id, title: title.clone(), body: "What and why.".into(), base: None, draft: true }).unwrap();
    let (level, text) = toast(&mut rx, "the pull request");
    assert_eq!((level, text.as_str()), (NoticeLevel::Info, "Opened pull request #7"));
    let args = std::fs::read_to_string(state.join("create.args")).unwrap();
    assert!(args.contains(&format!("--head {} --base main", w.branch)) && args.contains("--draft") && args.contains("-R test/app"), "{args}");
    let pr = hub.session(id).unwrap().meta.pr.expect("the chat keeps its pull request");
    assert_eq!((pr.number, pr.state, pr.base.as_str()), (7, PrState::Draft, "main"));
    let err = hub.dispatch(AppCommand::PrCreate { id, title: "again".into(), body: String::new(), base: None, draft: false }).unwrap_err();
    assert!(err.to_string().contains("already has a pull request"), "{err}");

    // The checks and the reviews are read; the failing check and the comment go to the agent
    // only when asked.
    wait("the pull request status", || status_of(&hub).and_then(|s| s.pr).is_some_and(|p| !p.threads.is_empty()));
    let d = status_of(&hub).unwrap().pr.unwrap();
    assert_eq!((d.checks_state(), d.review, d.merge_methods.clone()), (ChecksState::Failing, ReviewDecision::ChangesRequested, vec![MergeMethod::Squash]));
    assert_eq!(hub.session(id).unwrap().meta.pr.unwrap().checks, ChecksState::Failing);
    let said = |hub: &Arc<Hub>| {
        hub.session(id).unwrap().entries.iter().filter_map(|e| if let Entry::User { text, .. } = e { Some(text.clone()) } else { None }).collect::<Vec<_>>().join("\n")
    };
    assert!(!said(&hub).contains("pull request #7"), "nothing is sent on its own");
    hub.dispatch(AppCommand::PrFixChecks { id }).unwrap();
    assert_eq!(toast(&mut rx, "the failing checks sent").1, "Sent the failing checks of #7 to the agent");
    wait("the failing checks in the chat", || said(&hub).contains("boom-in-tests"));
    let text = said(&hub);
    assert!(text.contains("### CI / test") && text.contains("pull request #7") && text.contains("boom-in-tests"), "{text}");
    assert!(!text.contains("### CI / build"), "passing checks aren't sent");
    let err = hub.dispatch(AppCommand::PrSendComments { id, threads: vec!["nope".into()] }).unwrap_err();
    assert!(err.to_string().contains("Pick the comments"), "{err}");
    hub.dispatch(AppCommand::PrSendComments { id, threads: vec!["T1".into()] }).unwrap();
    assert_eq!(toast(&mut rx, "the comment sent").1, "Sent 1 comment to the agent");
    wait("the comment in the chat", || said(&hub).contains("src/lib.rs:42"));
    let text = said(&hub);
    assert!(text.contains("### src/lib.rs:42") && text.contains("> Use a map here"), "{text}");

    // Merging only the way the repo allows.
    hub.dispatch(AppCommand::PrMerge { id, method: MergeMethod::Rebase }).unwrap();
    let (level, text) = toast(&mut rx, "the refused merge");
    assert_eq!(level, NoticeLevel::Error, "{text}");
    assert!(text.contains("doesn't allow"), "{text}");
    assert!(!state.join("merge.args").exists());
    hub.dispatch(AppCommand::PrMerge { id, method: MergeMethod::Squash }).unwrap();
    let (_, text) = toast(&mut rx, "the merge");
    assert_eq!(text, "Merged pull request #7");
    assert!(std::fs::read_to_string(state.join("merge.args")).unwrap().contains("--squash"));
    wait("the merged state", || hub.session(id).unwrap().meta.pr.is_some_and(|p| p.state == PrState::Merged));

    // The pull request is part of the chat on disk.
    hub.shutdown();
    drop(hub);
    let mut settings = Settings { project_roots: vec![home.clone()], usage_poll_secs: 0, ..Default::default() };
    settings.agents.insert(AgentKind::ClaudeCode, AgentOverride { program: Some(agent), ..Default::default() });
    let hub = Hub::start(rt.handle().clone(), settings);
    assert_eq!(hub.session(id).unwrap().meta.pr.map(|p| (p.number, p.state)), Some((7, PrState::Merged)));

    hub.shutdown();
    drop(hub);
    rt.shutdown_background();
    let _ = std::fs::remove_dir_all(&home);
}
