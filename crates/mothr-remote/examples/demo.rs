//! Run the remote server against an in-memory demo hub, to work on the web app:
//!
//! ```sh
//! cargo run -p mothr-remote --example demo            # prints the pairing URL
//! MOTHR_DEMO_TOKEN=devtoken-devtoken-devtoken cargo run -p mothr-remote --example demo
//! ```
//!
//! With `MOTHR_HOME` set (a temp dir), the Claude chat's picture and artifacts are written there and served.

use chrono::Utc;
use mothr_core::*;
use mothr_remote::{RemoteServer, generate_token};
use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::{Notify, broadcast};

/// The picture in the demo's Claude chat, served from the images folder.
const DEMO_IMAGE: &str = "demo-chart.png";
/// The files the Claude chat "made" (written under the throwaway profile's artifacts folder).
const DEMO_ARTIFACTS: [(&str, &str, &str, ArtifactKind); 3] = [
    ("art-doc", "demo-artifact.md", include_str!("demo-artifact.md"), ArtifactKind::Document),
    ("art-deck", "demo-deck.md", include_str!("demo-deck.md"), ArtifactKind::Slides),
    ("art-page", "demo-page.html", include_str!("demo-page.html"), ArtifactKind::Html),
];
const DEMO_TITLES: [&str; 3] = ["Mothr artifacts", "Why artifacts", "A web page"];

/// Terminals with a new screen to send, and the wake-up for the task that sends them.
type Dirty = Arc<(Mutex<HashSet<TerminalId>>, Notify)>;

struct DemoHub {
    tx: broadcast::Sender<HubEvent>,
    sessions: Mutex<Vec<SessionState>>,
    usage: Vec<ProviderUsage>,
    /// Real shells, like the hub's: the web app's terminal works against the demo.
    terminals: Arc<mothr_terminal::Terminals>,
    /// Unsent new chats, kept in memory.
    drafts: Mutex<Vec<Draft>>,
    /// Files with a public link. The demo only pretends: its addresses lead nowhere.
    shares: Mutex<Shares>,
}

impl DemoHub {
    fn change_shares(&self, f: impl FnOnce(&mut Shares)) {
        let shares = {
            let mut shares = self.shares.lock().unwrap();
            f(&mut shares);
            let on = !shares.list.is_empty();
            shares.status = SharingStatus {
                phase: if on { SharingPhase::Online } else { SharingPhase::Off },
                via: on.then_some(ShareVia::Tailscale),
                base_url: on.then(|| "https://demo.example.ts.net".into()),
                ..Default::default()
            };
            shares.clone()
        };
        let _ = self.tx.send(HubEvent::Shares { shares });
    }

    /// Send the screens of terminals that changed, at most every 80 ms each (like the hub).
    async fn terminal_loop(self: Arc<Self>, dirty: Dirty) {
        loop {
            dirty.1.notified().await;
            tokio::time::sleep(Duration::from_millis(40)).await;
            let ids: Vec<TerminalId> = dirty.0.lock().unwrap().drain().collect();
            for id in ids {
                if let Some(t) = self.terminals.get(id) {
                    let _ = self.tx.send(HubEvent::Terminal { screen: Box::new(t.screen()) });
                }
            }
            tokio::time::sleep(Duration::from_millis(40)).await;
        }
    }

    /// Where a chat's terminal starts: this repository for the "mothr" chats, else home.
    fn terminal_cwd(&self, id: TerminalId, cwd: Option<PathBuf>) -> PathBuf {
        cwd.filter(|c| c.is_dir())
            .or_else(|| self.session(id).and_then(|s| demo_root(&s.meta.project).ok()?.canonicalize().ok()))
            .or_else(|| std::env::var_os("HOME").map(PathBuf::from))
            .unwrap_or_else(|| PathBuf::from("/"))
    }

    fn emit(self: &Arc<Self>, id: SessionId, event: SessionEvent) {
        if let Some(s) = self
            .sessions
            .lock()
            .unwrap()
            .iter_mut()
            .find(|s| s.meta.id == id)
        {
            s.apply(&event);
        }
        let _ = self.tx.send(HubEvent::Session { id, event });
    }

    fn with_meta(self: &Arc<Self>, id: SessionId, f: impl FnOnce(&mut SessionMeta)) {
        let meta = {
            let mut list = self.sessions.lock().unwrap();
            let Some(s) = list.iter_mut().find(|s| s.meta.id == id) else {
                return;
            };
            f(&mut s.meta);
            s.meta.clone()
        };
        let _ = self.tx.send(HubEvent::SessionMeta { meta });
    }

    /// After an answer: back to idle once nothing else is waiting.
    fn settle(self: &Arc<Self>, id: SessionId) {
        let waiting = self.session(id).is_some_and(|s| {
            s.entries.iter().any(|e| match e {
                Entry::Permission(p) => p.resolved.is_none(),
                Entry::Question(q) => q.answers.is_none(),
                _ => false,
            })
        });
        if !waiting {
            self.emit(id, SessionEvent::Status { status: SessionStatus::Idle });
        }
    }

    /// Simulate an agent turn: stream thinking + markdown, run a tool, finish.
    fn fake_turn(self: &Arc<Self>, id: SessionId, prompt: String) {
        let hub = self.clone();
        std::thread::spawn(move || {
            let pause = |ms| std::thread::sleep(Duration::from_millis(ms));
            hub.emit(
                id,
                SessionEvent::Upsert {
                    entry: Entry::User {
                        id: new_entry_id(),
                        text: prompt.clone(),
                        attachments: vec![],
                        at: Utc::now(), agent_ref: None, prev_ref: None
                    },
                },
            );
            hub.emit(
                id,
                SessionEvent::Status {
                    status: SessionStatus::Working,
                },
            );
            let th = new_entry_id();
            for w in "Let me look at the project layout first.".split_inclusive(' ') {
                hub.emit(
                    id,
                    SessionEvent::AppendText {
                        entry_id: th.clone(),
                        thinking: true,
                        delta: w.into(),
                    },
                );
                pause(30);
            }
            hub.emit(id, SessionEvent::StreamEnd { entry_id: th });
            let tool_id = new_entry_id();
            let mut tool = ToolCall {
                id: tool_id,
                name: "Bash".into(),
                title: "ls -la".into(),
                kind: ToolKind::Execute,
                status: ToolStatus::Running,
                input: Some("ls -la".into()),
                output: None,
                diffs: vec![],
                locations: vec![],
                declined: false,
            };
            hub.emit(
                id,
                SessionEvent::Upsert {
                    entry: Entry::Tool(tool.clone()),
                },
            );
            pause(600);
            tool.status = ToolStatus::Completed;
            tool.output = Some("Cargo.toml\nsrc\ntests\nREADME.md".into());
            hub.emit(
                id,
                SessionEvent::Upsert {
                    entry: Entry::Tool(tool),
                },
            );
            // "slow" in the prompt: keep working for a while, to try what the composer offers while busy.
            if prompt.to_lowercase().contains("slow") {
                pause(20_000);
            }
            // "permission" / "question" in the prompt: stop and wait for the user, like a real
            // agent would ("later" waits a few seconds first, to test phone notifications).
            let lower = prompt.to_lowercase();
            if lower.contains("permission") || lower.contains("question") {
                pause(if lower.contains("later") { 8_000 } else { 300 });
                let entry = if lower.contains("permission") {
                    // The tool call the permission is for, waiting like a real agent's.
                    let waiting = ToolCall {
                        id: new_entry_id(),
                        name: "Bash".into(),
                        title: "cargo publish -p mothr-core".into(),
                        kind: ToolKind::Execute,
                        status: ToolStatus::Pending,
                        input: Some("cargo publish -p mothr-core".into()),
                        output: None,
                        diffs: vec![],
                        locations: vec![],
                        declined: false,
                    };
                    hub.emit(id, SessionEvent::Upsert { entry: Entry::Tool(waiting.clone()) });
                    Entry::Permission(PermissionRequest {
                        id: new_entry_id(),
                        tool_call_id: Some(waiting.id),
                        title: "Run `cargo publish`".into(),
                        detail: Some("cargo publish -p mothr-core".into()),
                        kind: ToolKind::Execute,
                        options: vec![
                            PermissionOption { id: "allow".into(), label: "Allow once".into(), kind: PermissionOptionKind::AllowOnce },
                            PermissionOption { id: "always".into(), label: "Always allow".into(), kind: PermissionOptionKind::AllowAlways },
                            PermissionOption { id: "deny".into(), label: "Deny".into(), kind: PermissionOptionKind::RejectOnce },
                        ],
                        resolved: None,
                        diffs: vec![],
                    })
                } else {
                    Entry::Question(QuestionRequest {
                        id: new_entry_id(),
                        questions: vec![Question {
                            header: Some("Database".into()),
                            question: "Which database should the cache use?".into(),
                            options: vec![
                                QuestionOption { label: "SQLite".into(), description: Some("One file, no server".into()) },
                                QuestionOption { label: "Postgres".into(), description: None },
                            ],
                            multi_select: false,
                        }],
                        answers: None,
                    })
                };
                hub.emit(id, SessionEvent::Upsert { entry });
                hub.emit(id, SessionEvent::Status { status: SessionStatus::NeedsInput });
                return;
            }
            let a = new_entry_id();
            let reply = format!(
                "You said: **{}**\n\nHere's a plan:\n\n1. Read `src/lib.rs`\n2. Write tests\n3. Ship it\n\n```rust\nfn main() {{\n    println!(\"hello <world>\");\n}}\n```\n",
                prompt.replace('*', "")
            );
            for chunk in reply.split_inclusive(' ') {
                hub.emit(
                    id,
                    SessionEvent::AppendText {
                        entry_id: a.clone(),
                        thinking: false,
                        delta: chunk.into(),
                    },
                );
                pause(25);
            }
            hub.emit(id, SessionEvent::StreamEnd { entry_id: a });
            hub.emit(
                id,
                SessionEvent::Upsert {
                    entry: Entry::TurnEnd {
                        id: new_entry_id(),
                        stop_reason: "end_turn".into(),
                        duration_ms: Some(4200),
                        cost_usd: Some(0.0123),
                    },
                },
            );
            hub.emit(
                id,
                SessionEvent::Context {
                    usage: ContextUsage {
                        used_tokens: 61_000,
                        window_tokens: 200_000,
                        cost_usd: Some(0.42),
                        input_tokens: 50_000,
                        output_tokens: 11_000,
                        credits: None,
                    },
                },
            );
            hub.emit(
                id,
                SessionEvent::Status {
                    status: SessionStatus::Idle,
                },
            );
            // What was queued while it worked goes next, like the hub does.
            let next = {
                let mut list = hub.sessions.lock().unwrap();
                list.iter_mut().find(|s| s.meta.id == id).and_then(|s| (!s.meta.queue.is_empty()).then(|| s.meta.queue.remove(0)))
            };
            if let Some(q) = next {
                hub.with_meta(id, |_| {});
                hub.fake_turn(id, q.text);
            }
        });
    }
}

/// One draft waiting to be sent, written on "the desktop".
fn demo_drafts() -> Vec<Draft> {
    let mut d = Draft::new(DraftId::new_v4());
    d.text = "# Speed up the test suite\n\nThe API tests take 4 minutes.\n\n- Find the slowest ten\n- Run the database ones in parallel\n".into();
    d.agent = Some(AgentKind::ClaudeCode);
    d.project = Some(ProjectRef { git_branch: Some("main".into()), ..ProjectRef::from_path("/home/me/projects/api".into()) });
    d.updated_at = chrono::Utc::now() - chrono::Duration::minutes(12);
    vec![d]
}

impl HubApi for DemoHub {
    fn snapshot(&self) -> HubSnapshot {
        let agent = |kind, ok: bool| AgentInstall {
            kind,
            binary: None,
            version: None,
            transport: ok.then(|| Transport::Acp {
                program: "agent".into(),
                args: vec![],
                env: vec![],
            }),
            note: None,
        };
        let project = |p: &str| ProjectRef {
            pinned: p.ends_with("mothr"),
            git_branch: Some("main".into()),
            tags: vec!["rust".into()],
            ..ProjectRef::from_path(p.into())
        };
        let sessions = self.sessions.lock().unwrap().clone();
        let pull_requests = sessions.iter().filter(|s| s.meta.pr.is_some()).map(|s| demo_pr_status(s.meta.id)).collect();
        HubSnapshot {
            sessions,
            agents: vec![
                agent(AgentKind::ClaudeCode, true),
                agent(AgentKind::Codex, true),
                agent(AgentKind::Copilot, true),
                agent(AgentKind::OpenCode, false),
                agent(AgentKind::Hermes, true),
            ],
            usage: self.usage.clone(),
            accounts: demo_accounts(),
            pinned_projects: vec![project("/home/me/projects/mothr")],
            recent_projects: vec![
                project("/home/me/projects/website"),
                project("/home/me/projects/api"),
            ],
            terminals: self.terminals.screens(),
            agent_models: [(AgentKind::ClaudeCode, claude_models())].into(),
            drafts: self.drafts.lock().unwrap().clone(),
            github: GithubSnapshot { status: GithubStatus::Ready { user: "me".into() }, ..Default::default() },
            pull_requests,
            shares: self.shares.lock().unwrap().clone(),
            ..Default::default()
        }
    }

    fn session(&self, id: SessionId) -> Option<SessionState> {
        self.sessions
            .lock()
            .unwrap()
            .iter()
            .find(|s| s.meta.id == id)
            .cloned()
    }

    fn subscribe(&self) -> broadcast::Receiver<HubEvent> {
        self.tx.subscribe()
    }

    fn dispatch(&self, command: AppCommand) -> anyhow::Result<Option<SessionId>> {
        // `dispatch` takes &self; re-wrap so helper threads can hold the hub.
        let this = HUB.get().expect("hub").clone();
        match command {
            AppCommand::NewSession {
                agent,
                kind,
                project,
                mode,
                prompt,
                worktree,
                account,
                ..
            } => {
                let mut meta = SessionMeta::new(agent, kind, project, mode);
                meta.account = account_key(account).filter(|_| agent.supports_accounts());
                if worktree.is_some() {
                    // No real checkout here: just what the views show for one.
                    let words: Vec<String> = prompt.as_deref().unwrap_or_default().split_whitespace().take(4).map(|w| w.chars().filter(|c| c.is_ascii_alphanumeric()).collect::<String>().to_lowercase()).filter(|w| !w.is_empty()).collect();
                    let slug = if words.is_empty() { "chat".to_string() } else { words.join("-") };
                    meta.worktree = Some(Worktree { path: format!("/tmp/mothr-demo/worktrees/{slug}").into(), branch: format!("mothr/{slug}"), base: "main".into(), creating: false, removed: false });
                }
                let state = SessionState::new(meta);
                let id = state.meta.id;
                self.sessions.lock().unwrap().push(state.clone());
                let _ = self.tx.send(HubEvent::SessionCreated {
                    state: Box::new(state),
                });
                this.emit(
                    id,
                    SessionEvent::Ready {
                        agent_session_id: None,
                        model: Some("demo-model".into()),
                        models: vec![],
                        modes: vec![],
                    },
                );
                if let Some(p) = prompt {
                    this.fake_turn(id, p);
                }
                Ok(Some(id))
            }
            AppCommand::Session { id, command } => {
                match command {
                    SessionCommand::Prompt { text, attachments, delivery } => {
                        let busy = this.session(id).is_some_and(|s| matches!(s.meta.status, SessionStatus::Working | SessionStatus::NeedsInput));
                        if busy && delivery == Delivery::Normal {
                            let q = QueuedPrompt { id: new_entry_id(), text, attachments };
                            this.with_meta(id, |m| m.queue.push(q));
                        } else {
                            this.fake_turn(id, text);
                        }
                    }
                    SessionCommand::Cancel => this.emit(
                        id,
                        SessionEvent::Status {
                            status: SessionStatus::Idle,
                        },
                    ),
                    SessionCommand::SetMode { mode } => this.emit(id, SessionEvent::Mode { mode }),
                    SessionCommand::SetModel { model } => this.emit(id, SessionEvent::Model { model }),
                    SessionCommand::SetEffort { effort } => {
                        let context = this.session(id).and_then(|s| s.meta.context_limit);
                        this.emit(id, SessionEvent::Options { effort: Some(effort), context });
                    }
                    SessionCommand::SetContext { context } => {
                        let effort = this.session(id).and_then(|s| s.meta.effort);
                        this.emit(id, SessionEvent::Options { effort, context: Some(context) });
                    }
                    SessionCommand::RespondPermission {
                        entry_id,
                        option_id,
                    } => {
                        this.emit(
                            id,
                            SessionEvent::Resolved {
                                entry_id,
                                choice: Some(option_id),
                                answers: None,
                            },
                        );
                        this.settle(id);
                    }
                    SessionCommand::AnswerQuestion { entry_id, answers } => {
                        this.emit(
                            id,
                            SessionEvent::Resolved {
                                entry_id,
                                choice: None,
                                answers: Some(answers),
                            },
                        );
                        this.settle(id);
                    }
                    other => anyhow::bail!("demo hub ignores {other:?}"),
                }
                Ok(None)
            }
            AppCommand::Dequeue { id, queue_id } => Ok({
                this.with_meta(id, |m| m.queue.retain(|q| q.id != queue_id));
                None
            }),
            AppCommand::SaveDraft { draft } => {
                let mut drafts = self.drafts.lock().unwrap();
                drafts.retain(|d| d.id != draft.id);
                if draft.is_empty() {
                    let _ = self.tx.send(HubEvent::DraftRemoved { id: draft.id });
                } else {
                    drafts.insert(0, draft.clone());
                    let _ = self.tx.send(HubEvent::Draft { draft });
                }
                Ok(None)
            }
            AppCommand::SetAccount { id, account } => {
                let account = account_key(account);
                this.with_meta(id, |m| m.account = account);
                Ok(None)
            }
            AppCommand::DeleteDraft { id } => {
                self.drafts.lock().unwrap().retain(|d| d.id != id);
                let _ = self.tx.send(HubEvent::DraftRemoved { id });
                Ok(None)
            }
            AppCommand::PinSession { id, pinned } => Ok({
                this.with_meta(id, |m| m.pinned = pinned);
                None
            }),
            AppCommand::Rename { id, title } => Ok({
                this.with_meta(id, |m| m.title = title);
                None
            }),
            AppCommand::Archive { id, archived } => Ok({
                this.with_meta(id, |m| m.archived = archived);
                None
            }),
            AppCommand::MarkRead { id } => Ok({
                this.with_meta(id, |m| m.unread = false);
                None
            }),
            AppCommand::Resume { id } => Ok({
                this.emit(
                    id,
                    SessionEvent::Status {
                        status: SessionStatus::Idle,
                    },
                );
                None
            }),
            AppCommand::TerminalOpen { id, cwd } => {
                let t = self.terminals.open(id, self.terminal_cwd(id, cwd));
                // An exited shell starts again when someone opens it.
                if t.exited().is_some() {
                    t.restart();
                }
                Ok(None)
            }
            AppCommand::TerminalInput { id, data } => {
                let t = self.terminals.get(id).ok_or_else(|| anyhow::anyhow!("no terminal is open there"))?;
                t.write(data.into_bytes());
                Ok(None)
            }
            AppCommand::TerminalResize { id, cols, rows } => {
                let t = self.terminals.get(id).ok_or_else(|| anyhow::anyhow!("no terminal is open there"))?;
                t.resize(cols, rows, None);
                Ok(None)
            }
            AppCommand::TerminalRestart { id } => {
                let t = self.terminals.get(id).ok_or_else(|| anyhow::anyhow!("no terminal is open there"))?;
                t.restart();
                Ok(None)
            }
            AppCommand::TerminalClose { id } => {
                if self.terminals.close(id) {
                    let _ = self.tx.send(HubEvent::TerminalClosed { id });
                }
                Ok(None)
            }
            AppCommand::RemoveWorktree { id, .. } => Ok({
                this.with_meta(id, |m| {
                    if let Some(w) = m.worktree.as_mut() {
                        w.removed = true;
                    }
                });
                None
            }),
            AppCommand::Delete { id } => {
                if self.terminals.close(id) {
                    let _ = self.tx.send(HubEvent::TerminalClosed { id });
                }
                self.sessions.lock().unwrap().retain(|s| s.meta.id != id);
                let _ = self.tx.send(HubEvent::SessionRemoved { id });
                Ok(None)
            }
            AppCommand::PrDraft { id, what, .. } => {
                let (title, body) = match what {
                    PrDraftKind::Commit => ("fix(auth): keep the session across restarts".to_string(), "The cookie was dropped when the server restarted.".to_string()),
                    PrDraftKind::PullRequest => ("fix(auth): refactor the middleware".to_string(), "## Summary\n\nSplits the auth middleware in two.".to_string()),
                };
                let _ = self.tx.send(HubEvent::PrDraft { id, what, title, body, generated: true, error: None });
                Ok(None)
            }
            AppCommand::PrRefresh { id } => {
                let has_pr = self.session(id).is_some_and(|s| s.meta.pr.is_some());
                let status = if has_pr {
                    demo_pr_status(id)
                } else {
                    // A chat on the main branch with changes: the first steps of the way out.
                    PrStatus { chat: id, git: GitState { branch: Some("main".into()), default_branch: Some("main".into()), base: Some("main".into()), remote: true, github: Some("me/website".into()), uncommitted: 3, suggested_branch: "mothr/landing-page-copy".into(), ..Default::default() }, pr: None, error: None }
                };
                let _ = self.tx.send(HubEvent::PrStatus { status });
                Ok(None)
            }
            AppCommand::ShareFile { id, entry, expiry, password, downloads } => {
                let file = self.session(id).and_then(|s| s.file(&entry)).ok_or_else(|| anyhow::anyhow!("no such file"))?;
                let now = Utc::now();
                self.change_shares(|all| match all.list.iter_mut().find(|s| s.is_of(id, &entry)) {
                    Some(s) => s.updated_at = now,
                    None => all.list.insert(
                        0,
                        Share {
                            id: new_entry_id(),
                            session: id,
                            entry: entry.clone(),
                            title: file.title,
                            kind: file.kind,
                            path: file.path,
                            token: generate_token(),
                            created_at: now,
                            updated_at: now,
                            expires_at: expiry.unwrap_or_default().from(now),
                            password: password.is_some(),
                            downloads,
                            opens: 0,
                            last_opened: None,
                        },
                    ),
                });
                Ok(None)
            }
            AppCommand::ChangeShare { share, expiry, password, downloads } => {
                self.change_shares(|all| {
                    if let Some(s) = all.list.iter_mut().find(|s| s.id == share) {
                        if let Some(e) = expiry {
                            s.expires_at = e.from(Utc::now());
                        }
                        s.password = password.map_or(s.password, |p| !p.is_empty());
                        s.downloads = downloads.unwrap_or(s.downloads);
                    }
                });
                Ok(None)
            }
            AppCommand::StopShare { share } => {
                self.change_shares(|all| all.list.retain(|s| s.id != share));
                Ok(None)
            }
            AppCommand::StopAllShares => {
                self.change_shares(|all| all.list.clear());
                Ok(None)
            }
            other => {
                let _ = self.tx.send(HubEvent::Toast {
                    level: NoticeLevel::Info,
                    text: format!("demo: {other:?}"),
                });
                Ok(None)
            }
        }
    }

    fn search_projects(&self, query: &str, limit: usize) -> Vec<ProjectHit> {
        let q = query.to_lowercase();
        ["mothr", "website", "api", "shell-tools", "sheets"]
            .iter()
            .filter_map(|name| {
                // Subsequence match, reporting char indices into `name` and the full path.
                let path = format!("/home/me/projects/{name}");
                let indices = |hay: &str| {
                    let mut out = vec![];
                    let mut chars = q.chars().peekable();
                    for (i, c) in hay.chars().enumerate() {
                        if chars.peek() == Some(&c) {
                            out.push(i as u32);
                            chars.next();
                        }
                    }
                    (chars.peek().is_none()).then_some(out)
                };
                let ni = indices(name)?;
                Some(ProjectHit {
                    project: ProjectRef { tags: vec!["git".into()], ..ProjectRef::from_path(PathBuf::from(&path)) },
                    score: 100,
                    name_indices: ni,
                    path_indices: indices(&path).unwrap_or_default(),
                    display_path: path.clone(),
                })
            })
            .take(limit)
            .collect()
    }

    fn worktree_status(&self, _id: SessionId) -> anyhow::Result<WorktreeStatus> {
        Ok(WorktreeStatus { exists: true, uncommitted: 2, unmerged: 1 })
    }

    fn chat_changes(&self, id: SessionId, query: ChangesQuery<'_>) -> anyhow::Result<GitChanges> {
        let in_worktree = self.sessions.lock().unwrap().iter().any(|s| s.meta.id == id && s.meta.worktree.is_some());
        let mut changes = demo_changes(in_worktree);
        if let Some(only) = query.only {
            changes.files.retain(|f| f.path == only);
        } else if !query.patches {
            changes.files.iter_mut().for_each(|f| f.patch.clear());
        }
        Ok(changes)
    }

    // Browsing serves this repository as the "mothr" project, so the Projects screens have
    // real files to show.
    fn list_dir(&self, project: &std::path::Path, dir: &str) -> anyhow::Result<DirListing> {
        mothr_projects::browse::list_dir(&demo_root(project)?, dir)
    }

    fn read_file(&self, project: &std::path::Path, file: &str) -> anyhow::Result<FileContent> {
        mothr_projects::browse::read_file(&demo_root(project)?, file)
    }

    fn find_files(&self, project: &std::path::Path, query: &str, limit: usize) -> anyhow::Result<Vec<FileHit>> {
        mothr_projects::browse::find_files(&demo_root(project)?, query, limit)
    }
}

static HUB: std::sync::OnceLock<Arc<DemoHub>> = std::sync::OnceLock::new();

fn demo_sessions() -> Vec<SessionState> {
    let mk = |agent, project: &str, title: &str, status| {
        let mut meta = SessionMeta::new(
            agent,
            SessionKind::Chat,
            project.into(),
            PermissionMode::Ask,
        );
        meta.title = title.into();
        meta.status = status;
        meta.model = Some("demo-model".into());
        SessionState::new(meta)
    };
    let mut a = mk(
        AgentKind::ClaudeCode,
        "/home/me/projects/mothr",
        "Wire up remote control",
        SessionStatus::NeedsInput,
    );
    a.meta.account = Some("work".into());
    a.meta.context = ContextUsage {
        used_tokens: 152_000,
        window_tokens: 200_000,
        cost_usd: Some(1.84),
        input_tokens: 0,
        output_tokens: 0,
        credits: None,
    };
    a.commands = ["compact|Summarize the conversation to free up context|", "review|Review the current changes|[focus]", "init|Write a CLAUDE.md for this project|", "model|Switch the model|<name>"]
        .iter()
        .map(|c| {
            let mut p = c.split('|');
            CommandInfo {
                name: p.next().unwrap_or_default().into(),
                description: p.next().map(String::from),
                hint: p.next().filter(|h| !h.is_empty()).map(String::from),
                skill: false,
            }
        })
        .collect();
    // Like Claude Code: the chat reports a full model id that isn't in the list, so its
    // reasoning levels come from the "default" entry.
    a.models = claude_models();
    a.meta.model = Some("claude-opus-5-5".into());
    a.meta.effort = Some("high".into());
    a.entries = vec![
        Entry::User { id: "u1".into(), text: "Add a remote-control server.\nUse axum.".into(), attachments: vec![], at: Utc::now() , agent_ref: None, prev_ref: None},
        Entry::Thinking { id: "th".into(), text: "The user wants **axum**. Let me check the workspace.".into(), streaming: false },
        Entry::Plan { id: "plan".into(), items: vec![
            PlanItem { content: "Read the hub API".into(), status: PlanStatus::Completed },
            PlanItem { content: "Write the server".into(), status: PlanStatus::InProgress },
            PlanItem { content: "Write the web client".into(), status: PlanStatus::Pending },
        ] },
        // Finished calls in a row: compact chats fold them into one line.
        Entry::Tool(ToolCall { id: "r1".into(), name: "Read".into(), title: "Read src/hub.rs".into(), kind: ToolKind::Read, status: ToolStatus::Completed, input: Some("src/hub.rs".into()), output: None, diffs: vec![], locations: vec!["src/hub.rs".into()], declined: false }),
        Entry::Tool(ToolCall { id: "r2".into(), name: "Bash".into(), title: "cargo tree".into(), kind: ToolKind::Execute, status: ToolStatus::Completed, input: Some("cargo tree -p axum --depth 1".into()), output: Some("axum v0.8.4".into()), diffs: vec![], locations: vec![], declined: false }),
        Entry::Tool(ToolCall { id: "t1".into(), name: "Edit".into(), title: "Edit src/lib.rs".into(), kind: ToolKind::Edit, status: ToolStatus::Completed, input: Some("src/lib.rs".into()), output: None,
            diffs: vec![FileDiff { path: "src/lib.rs".into(), old_text: Some("fn a() {}\nfn b() {}\nfn c() {}".into()), new_text: "fn a() {}\nfn b() -> u8 { 1 }\nfn c() {}\nfn d() {}".into(), start_line: None }], locations: vec![], declined: false }),
        Entry::Tool(ToolCall { id: "t2".into(), name: "Bash".into(), title: "cargo test".into(), kind: ToolKind::Execute, status: ToolStatus::Failed, input: Some("cargo test -p mothr-remote".into()), output: Some("error[E0308]: mismatched types\n  --> src/lib.rs:2:20".into()), diffs: vec![], locations: vec![], declined: false }),
        Entry::Tool(ToolCall { id: "t3".into(), name: "Write".into(), title: "Write NOTES.md".into(), kind: ToolKind::Edit, status: ToolStatus::Failed, input: Some("NOTES.md".into()), output: Some("Not run: stopped".into()), diffs: vec![], locations: vec![], declined: true }),
        Entry::Assistant { id: "a1".into(), text: "I'll fix the type error. See [axum docs](https://docs.rs/axum) and `Router::new()`.\n\n| step | state |\n|---|---|\n| build | ok |".into(), streaming: false },
        Entry::Image { id: "img1".into(), path: images_dir().join(DEMO_IMAGE), mime: Some("image/png".into()) },
        Entry::Assistant { id: "a2".into(), text: "I wrote the write-up and a short deck about it; they're open in the panel.".into(), streaming: false },
        Entry::Artifact { id: DEMO_ARTIFACTS[0].0.into(), title: DEMO_TITLES[0].into(), kind: DEMO_ARTIFACTS[0].3, path: artifacts_dir().join("demo").join(DEMO_ARTIFACTS[0].1), versions: vec![], at: Utc::now(), url: None },
        Entry::Artifact { id: DEMO_ARTIFACTS[1].0.into(), title: DEMO_TITLES[1].into(), kind: DEMO_ARTIFACTS[1].3, path: artifacts_dir().join("demo").join(DEMO_ARTIFACTS[1].1), versions: vec![], at: Utc::now(), url: None },
        Entry::Artifact { id: DEMO_ARTIFACTS[2].0.into(), title: DEMO_TITLES[2].into(), kind: DEMO_ARTIFACTS[2].3, path: artifacts_dir().join("demo").join(DEMO_ARTIFACTS[2].1), versions: vec![], at: Utc::now(), url: None },
        Entry::Notice { id: "n1".into(), level: NoticeLevel::Warning, text: "Context window is 76% full".into() },
        Entry::Permission(PermissionRequest { id: "p1".into(), tool_call_id: None, title: "Run `rm -rf target/`".into(), detail: Some("rm -rf target/".into()), kind: ToolKind::Execute, options: vec![
            PermissionOption { id: "allow".into(), label: "Allow once".into(), kind: PermissionOptionKind::AllowOnce },
            PermissionOption { id: "always".into(), label: "Always allow".into(), kind: PermissionOptionKind::AllowAlways },
            PermissionOption { id: "deny".into(), label: "Deny".into(), kind: PermissionOptionKind::RejectOnce },
        ], resolved: None, diffs: vec![] }),
        Entry::Question(QuestionRequest { id: "q1".into(), questions: vec![
            Question { header: Some("Port".into()), question: "Which port should the server use?".into(), options: vec![QuestionOption { label: "7878".into(), description: Some("Default".into()) }, QuestionOption { label: "8080".into(), description: None }], multi_select: false },
            Question { header: Some("Tunnels".into()), question: "Which tunnels should be supported?".into(), options: vec![QuestionOption { label: "Tailscale".into(), description: None }, QuestionOption { label: "Dev Tunnels".into(), description: None }], multi_select: true },
        ], answers: None }),
    ];
    let mut b = mk(
        AgentKind::Codex,
        "/home/me/projects/api",
        "Refactor auth middleware",
        SessionStatus::Working,
    );
    b.entries.push(Entry::Assistant {
        id: "a".into(),
        text: "Working on it".into(),
        streaming: true,
    });
    b.meta.worktree = Some(Worktree { path: "/tmp/mothr-demo/worktrees/refactor-auth-middleware".into(), branch: "mothr/refactor-auth-middleware".into(), base: "main".into(), creating: false, removed: false });
    b.meta.pr = Some(PullRequest { number: 41, url: "https://github.com/me/api/pull/41".into(), state: PrState::Open, checks: ChecksState::Failing, head: "mothr/refactor-auth-middleware".into(), base: "main".into() });
    let mut c = mk(
        AgentKind::Copilot,
        "/home/me/projects/website",
        "Landing page copy",
        SessionStatus::Idle,
    );
    c.meta.unread = true;
    let mut d = mk(
        AgentKind::Hermes,
        "/home/me/projects/website",
        "Old experiment",
        SessionStatus::Ended,
    );
    d.meta.pinned = true;
    let e = mk(
        AgentKind::OpenCode,
        "/home/me/projects/mothr",
        "Fix flaky test",
        SessionStatus::Error("agent crashed".into()),
    );
    let mut all = vec![a, b, c, d, e];
    // A chat of many turns, to try scrolling through one: MOTHR_DEMO_LONG=<turns>.
    if let Some(turns) = std::env::var("MOTHR_DEMO_LONG").ok().and_then(|n| n.parse().ok()) {
        let mut long = mk(AgentKind::ClaudeCode, "/home/me/projects/mothr", "Move the hub to a background process", SessionStatus::Idle);
        long.entries = long_transcript(turns);
        all.insert(1, long);
    }
    all
}

/// `turns` questions with the reasoning, tool calls and answers of an agent, in varying shapes.
fn long_transcript(turns: usize) -> Vec<Entry> {
    const ASKS: [&str; 5] = [
        "The hub should keep running when the window closes. Where do we start?",
        "ok, and what happens to a chat that is waiting for me?",
        "Can you check why the second client gets the events twice?",
        "Write a test for that",
        "Good. Now make it work on Windows too, and tell me what you changed.",
    ];
    const ANSWERS: [&str; 5] = [
        "The window owns the hub today, so closing it stops every agent. Three things have to move:\n\n1. **The process.** `mothr-hubd` holds the hub and outlives the app.\n2. **The lock.** One hub per data folder, or two of them write the same transcript.\n3. **The way in.** The app finds it through `hub.json`.\n\nI'd start with the lock, because everything else depends on it.",
        "It keeps waiting. The request stays in the transcript, and the next client that connects sees it.",
        "Both listeners were on the same channel: the snapshot subscribed before it was sent, and the socket subscribed again.\n\n```rust\nlet rx = hub.subscribe();\nlet snapshot = hub.snapshot();\nsocket.send(snapshot).await?;\nforward(rx, socket).await\n```\n\nNow there is one subscription, taken *before* the snapshot, so nothing is lost in between either.",
        "Added `reconnecting_client_hears_each_event_once`. It connects, drops the socket halfway through a turn, connects again and counts.\n\n| case | before | after |\n|---|---|---|\n| first connection | 1 | 1 |\n| after a reconnect | 2 | 1 |\n| two clients | 1 each | 1 each |",
        "Windows has no `setsid`, so the hub starts with `DETACHED_PROCESS` and no console window.\n\n- `process.rs` picks the flags for each system\n- `lock.rs` uses `LockFileEx` there\n- The installer stops a running hub before it replaces the file\n\n> The hub's log is in the data folder, as on the other systems.\n\nTested under Wine: start, close the window, open it again, and the chat was still going.",
    ];
    let tool = |id: String, title: &str, kind, input: &str, output: Option<&str>| {
        Entry::Tool(ToolCall { id, name: "Tool".into(), title: title.into(), kind, status: ToolStatus::Completed, input: Some(input.into()), output: output.map(Into::into), diffs: vec![], locations: vec![], declined: false })
    };
    (0..turns)
        .flat_map(|n| {
            let k = n % ASKS.len();
            let mut turn = vec![
                Entry::User { id: format!("lu{n}"), text: format!("{} ({})", ASKS[k], n + 1), attachments: vec![], at: Utc::now(), agent_ref: None, prev_ref: None },
                Entry::Thinking { id: format!("lt{n}"), text: "Let me look at how the hub is started and who holds it.".into(), streaming: false },
                tool(format!("lr{n}"), "Read hub.rs", ToolKind::Read, "crates/mothr-hub/src/lib.rs", None),
                tool(format!("ls{n}"), "Search", ToolKind::Search, "subscribe\\(", Some("crates/mothr-hub/src/lib.rs:214")),
            ];
            if k != 1 {
                turn.push(tool(format!("lx{n}"), "Bash", ToolKind::Execute, "cargo test -p mothr-hub", Some("test result: ok. 41 passed; 0 failed")));
            }
            turn.push(Entry::Assistant { id: format!("la{n}"), text: ANSWERS[k].into(), streaming: false });
            turn
        })
        .collect()
}

/// A personal and a work subscription of Claude Code.
fn demo_accounts() -> Vec<AgentAccount> {
    let account = |id: &str, name: &str, email: &str, plan: &str| AgentAccount { email: Some(email.into()), plan: Some(plan.into()), signed_in: Some(true), ..AgentAccount::new(id, AgentKind::ClaudeCode, name) };
    vec![account(MAIN_ACCOUNT, "Personal", "me@home.example", "Max 20x"), account("work", "Work", "me@work.example", "Team")]
}

fn demo_usage() -> Vec<ProviderUsage> {
    let win = |label: &str, f: f32| LimitWindow {
        kind: WindowKind::FiveHour,
        label: label.into(),
        used_fraction: f,
        resets_at: Some(Utc::now() + chrono::Duration::minutes(134)),
        used: None,
        limit: None,
        detail: None,
    };
    let mut claude = ProviderUsage::new(Provider::Anthropic, "demo");
    claude.plan = Some("Max 20x".into());
    claude.windows = vec![win("5h", 0.42), win("Weekly", 0.78)];
    let mut codex = ProviderUsage::new(Provider::OpenAi, "demo");
    codex.windows = vec![win("5h", 0.93)];
    let mut copilot = ProviderUsage::new(Provider::GitHubCopilot, "demo");
    copilot.windows = vec![LimitWindow {
        used: Some(212.0),
        limit: Some(300.0),
        ..win("AIC", 0.71)
    }];
    let mut work = ProviderUsage::new(Provider::Anthropic, "demo");
    work.account = Some("work".into());
    work.plan = Some("Team".into());
    work.windows = vec![win("5h", 0.12), win("Weekly", 0.31)];
    vec![claude, work, codex, copilot]
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let (tx, _) = broadcast::channel(1024);
    let dirty: Dirty = Arc::default();
    let d = dirty.clone();
    let terminals = Arc::new(mothr_terminal::Terminals::new(move |id| {
        d.0.lock().unwrap().insert(id);
        d.1.notify_one();
    }));
    let hub = Arc::new(DemoHub {
        tx,
        sessions: Mutex::new(demo_sessions()),
        usage: demo_usage(),
        terminals,
        drafts: Mutex::new(demo_drafts()),
        shares: Mutex::default(),
    });
    let _ = HUB.set(hub.clone());
    // The chart the Claude chat "produced". Only with a throwaway profile: never write into
    // the real one (without it the chat shows the image's name instead).
    if std::env::var_os("MOTHR_HOME").is_some() {
        std::fs::create_dir_all(images_dir())?;
        std::fs::write(images_dir().join(DEMO_IMAGE), include_bytes!("demo-chart.png"))?;
        std::fs::create_dir_all(artifacts_dir().join("demo"))?;
        for (_, name, text, _) in DEMO_ARTIFACTS {
            std::fs::write(artifacts_dir().join("demo").join(name), text)?;
        }
    }
    tokio::spawn(hub.clone().terminal_loop(dirty));
    let token = std::env::var("MOTHR_DEMO_TOKEN").unwrap_or_else(|_| generate_token());
    let port = std::env::var("MOTHR_DEMO_PORT")
        .ok()
        .and_then(|p| p.parse().ok())
        .unwrap_or(7979);
    let settings = RemoteSettings {
        enabled: true,
        bind: "127.0.0.1".into(),
        port,
        token,
        tunnel: TunnelKind::None,
        ..Default::default()
    };
    // Browsers can turn on notifications; only a throwaway profile remembers them.
    let server = match std::env::var_os("MOTHR_HOME") {
        Some(_) => RemoteServer::start_with_push(hub.clone(), settings, data_dir().join("push.json")).await?,
        None => RemoteServer::start(hub.clone(), settings).await?,
    };
    println!(
        "Mothr remote demo: {}",
        server.pairing_url().unwrap_or_default()
    );
    tokio::signal::ctrl_c().await?;
    server.stop().await;
    hub.terminals.close_all();
    Ok(())
}

/// Claude Code's models in the demo: reasoning levels on most, a choice of context on Opus, and
/// a small model that can't run auto mode (the mode picker drops it there).
fn claude_models() -> Vec<ModelInfo> {
    let efforts: Vec<String> = ["low", "medium", "high", "xhigh", "max"].map(String::from).to_vec();
    let mut default = ModelInfo::new("default", "Default (Opus)", Some("The agent's own choice".into()));
    default.efforts = efforts.clone();
    let mut opus = ModelInfo::new("opus", "Opus", Some("Most capable".into()));
    opus.efforts = efforts;
    opus.contexts = vec![ChoiceInfo::new("200k", "200k"), ChoiceInfo::new("1m", "1M")];
    let mut small = ModelInfo::new("demo-small", "Demo small", Some("Fast, no auto mode".into()));
    small.unsupported_modes = vec![PermissionMode::Auto];
    vec![default, opus, small]
}

/// The folder the demo serves for a project: this repository for "mothr", nothing else.
fn demo_root(project: &std::path::Path) -> anyhow::Result<PathBuf> {
    if project != std::path::Path::new("/home/me/projects/mothr") {
        anyhow::bail!("The demo only has files for the mothr project");
    }
    Ok(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../.."))
}

/// What the hub would know of a chat with an open pull request.
fn demo_pr_status(chat: SessionId) -> PrStatus {
    let check = |name: &str, state| PrCheck { name: name.into(), state, workflow: "CI".into(), url: "https://github.com/me/api/actions/runs/1/job/2".into() };
    let comment = |author: &str, body: &str| ThreadComment { author: author.into(), body: body.into(), url: "https://github.com/me/api/pull/41#discussion_r1".into() };
    PrStatus {
        chat,
        git: GitState { branch: Some("mothr/refactor-auth-middleware".into()), default_branch: Some("main".into()), base: Some("main".into()), remote: true, github: Some("me/api".into()), pushed: true, ..Default::default() },
        pr: Some(PrDetails {
            number: 41,
            title: "refactor(auth): split the middleware".into(),
            url: "https://github.com/me/api/pull/41".into(),
            state: PrState::Open,
            head: "mothr/refactor-auth-middleware".into(),
            base: "main".into(),
            checks: vec![check("clippy", CheckState::Passing), check("test", CheckState::Failing), check("windows", CheckState::Pending)],
            review: ReviewDecision::ChangesRequested,
            threads: vec![
                ReviewThread { id: "T1".into(), path: Some("src/auth/mod.rs".into()), line: Some(42), resolved: false, outdated: false, comments: vec![comment("alice", "This drops the query string.")] },
                ReviewThread { id: "T2".into(), path: None, line: None, resolved: false, outdated: false, comments: vec![comment("bob", "Please add a test.")] },
            ],
            mergeable: Mergeable::Clean,
            merge_methods: vec![MergeMethod::Squash, MergeMethod::Merge],
        }),
        error: None,
    }
}

/// What git would say changed in a chat's checkout: a script's rewrite, a new file, a rename, a
/// picture and a mode change, besides the agent's own edit.
fn demo_changes(worktree: bool) -> GitChanges {
    let file = |path: &str, status, added, removed, patch: &str| GitFile {
        path: path.into(),
        old_path: None,
        status,
        added,
        removed,
        binary: false,
        untracked: false,
        mode: None,
        clipped: false,
        patch: patch.into(),
    };
    let mut edit = file(
        "src/auth/mod.rs",
        GitFileStatus::Modified,
        3,
        1,
        "diff --git a/src/auth/mod.rs b/src/auth/mod.rs\nindex 1111111..2222222 100644\n--- a/src/auth/mod.rs\n+++ b/src/auth/mod.rs\n@@ -10,5 +10,7 @@ pub fn check(req: &Request) -> bool {\n     let token = req.header(\"authorization\");\n-    token.is_some()\n+    let ok = token.is_some_and(|t| t.starts_with(\"Bearer \"));\n+    tracing::debug!(ok, \"checked the token\");\n+    ok\n }\n",
    );
    edit.clipped = false;
    let mut renamed = file("src/auth/session.rs", GitFileStatus::Renamed, 0, 0, "diff --git a/src/auth/sessions.rs b/src/auth/session.rs\nsimilarity index 100%\nrename from src/auth/sessions.rs\nrename to src/auth/session.rs\n");
    renamed.old_path = Some("src/auth/sessions.rs".into());
    let mut generated = file(
        "src/generated/routes.rs",
        GitFileStatus::Added,
        4,
        0,
        "diff --git a/src/generated/routes.rs b/src/generated/routes.rs\nnew file mode 100644\n--- /dev/null\n+++ b/src/generated/routes.rs\n@@ -0,0 +1,4 @@\n+// @generated by scripts/gen-routes.sh\n+pub const ROUTES: &[&str] = &[\n+    \"/login\", \"/logout\",\n+];\n",
    );
    generated.untracked = true;
    let mut picture = file("docs/flow.png", GitFileStatus::Modified, 0, 0, "diff --git a/docs/flow.png b/docs/flow.png\nBinary files a/docs/flow.png and b/docs/flow.png differ\n");
    picture.binary = true;
    let mut script = file("scripts/gen-routes.sh", GitFileStatus::Modified, 0, 0, "diff --git a/scripts/gen-routes.sh b/scripts/gen-routes.sh\nold mode 100644\nnew mode 100755\n");
    script.mode = Some(("100644".into(), "100755".into()));
    let removed = file("src/legacy.rs", GitFileStatus::Deleted, 0, 2, "diff --git a/src/legacy.rs b/src/legacy.rs\ndeleted file mode 100644\n--- a/src/legacy.rs\n+++ /dev/null\n@@ -1,2 +0,0 @@\n-pub fn old() {}\n-pub fn older() {}\n");
    // A file at the top of the repo has no folder to show under its name.
    let readme = file("README.md", GitFileStatus::Modified, 2, 0, "diff --git a/README.md b/README.md\nindex 3333333..4444444 100644\n--- a/README.md\n+++ b/README.md\n@@ -1,2 +1,4 @@\n # api\n+\n+Run `cargo run` to start the server.\n");
    GitChanges { against: if worktree { "main".into() } else { "HEAD".into() }, worktree, files: vec![edit, renamed, generated, picture, script, removed, readme], omitted: 0 }
}
