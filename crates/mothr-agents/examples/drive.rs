//! Headless driver smoke test: `cargo run -p mothr-agents --example drive -- <agent_id> <cwd> "<prompt>" [model]`
//! `DRIVE_PERMISSION=allow|always|reject` picks how permission requests are answered (default allow).
//! `DRIVE_STEER=<text>` sends that as a steering message once the first tool call shows up.
//! `DRIVE_CANCEL=1` presses Stop once the first tool call shows up (the turn should end "cancelled", with no error).
//! `DRIVE_CANCEL=permission` presses Stop while the first permission request is open instead of answering it
//! (the tool should end failed and `declined`, with a short note rather than the agent's rejection text).
//! `DRIVE_SET_MODE=<mode id>` switches to that mode when the first permission request arrives,
//! instead of answering it; the driver should then answer the requests the new mode allows.
use mothr_agents::*;
use mothr_core::*;

#[tokio::main]
async fn main() {
    let args: Vec<String> = std::env::args().collect();
    let kind = AgentKind::from_id(&args[1]).expect("agent id");
    let install = detect(kind, &Default::default());
    println!("install: {install:?}");
    let transport = install.transport.expect("not available");
    let (out_tx, mut out_rx) = tokio::sync::mpsc::unbounded_channel();
    let meta = SessionMeta::new(kind, SessionKind::Chat, args[2].clone().into(), PermissionMode::Ask);
    // The skill library (point MOTHR_HOME at a test profile to try `/name`).
    let skills: Vec<Skill> = std::fs::read_dir(skills_dir()).into_iter().flatten().flatten().filter_map(|e| read_skill_dir(&e.path())).collect();
    // DRIVE_ACCOUNT=<folder> runs on the login in that folder instead of your own.
    // DRIVE_ATTACH=<image path> attaches an image to the prompt. DRIVE_RESUME=<agent session id>
    // resumes that conversation, showing its history.
    let spec = SessionSpec {
        id: meta.id, agent: kind, kind: SessionKind::Chat, cwd: args[2].clone().into(), mode: PermissionMode::Ask,
        model: args.get(4).cloned(), effort: std::env::var("DRIVE_EFFORT").ok(), context: std::env::var("DRIVE_CONTEXT").ok(), resume: std::env::var("DRIVE_RESUME").ok(), resume_at: None, replay: std::env::var("DRIVE_RESUME").is_ok(), system_prompt: None, extra_dirs: vec![], title: "smoke".into(),
        skills: skills.clone(), skills_note: catalog_note(&skills), artifacts: true, general: false, account: std::env::var("DRIVE_ACCOUNT").ok().map(|d| mothr_agents::AccountRef { id: "drive".into(), dir: d.into() }),
    };
    let mut state = SessionState::new(meta);
    let cmd = spawn(&transport, spec, out_tx).unwrap();
    cmd.send(SessionCommand::Prompt { text: args[3].clone(), attachments: std::env::var("DRIVE_ATTACH").ok().map(|p| vec![Attachment { path: p.into(), mime: Some("image/png".into()) }]).unwrap_or_default(), delivery: Default::default()}).unwrap();
    let mut prompted = true;
    let mut steer = std::env::var("DRIVE_STEER").ok();
    let cancel_on_permission = std::env::var("DRIVE_CANCEL").as_deref() == Ok("permission");
    let mut cancel = std::env::var("DRIVE_CANCEL").is_ok() && !cancel_on_permission;
    let mut cancel_permission = cancel_on_permission;
    let mut set_mode = std::env::var("DRIVE_SET_MODE").ok().map(|m| PermissionMode::from_id(&m).expect("mode id"));
    while let Some(o) = out_rx.recv().await {
        match o {
            DriverOutput::Event(_, e) => {
                match &e {
                    SessionEvent::AppendText { .. } => {}
                    other => println!("EVENT {}", serde_json::to_string(other).unwrap().chars().take(300).collect::<String>()),
                }
                state.apply(&e);
                if let SessionEvent::Upsert { entry: Entry::Tool(_) } = &e
                    && let Some(text) = steer.take() {
                    println!("STEER {text:?}");
                    cmd.send(SessionCommand::Prompt { text, attachments: vec![], delivery: Delivery::Steer }).unwrap();
                }
                if let SessionEvent::Upsert { entry: Entry::Tool(_) } = &e
                    && std::mem::take(&mut cancel) {
                    println!("CANCEL");
                    cmd.send(SessionCommand::Cancel).unwrap();
                }
                if let SessionEvent::Upsert { entry: Entry::Permission(p) } = &e
                    && p.resolved.is_none()
                    && std::mem::take(&mut cancel_permission) {
                    println!("CANCEL with the request {} open", p.id);
                    cmd.send(SessionCommand::Cancel).unwrap();
                } else if let SessionEvent::Upsert { entry: Entry::Permission(p) } = &e
                    && p.resolved.is_none()
                    && let Some(mode) = set_mode.take() {
                    println!("SET MODE {mode:?} with the request open");
                    cmd.send(SessionCommand::SetMode { mode }).unwrap();
                } else if let SessionEvent::Upsert { entry: Entry::Permission(p) } = &e
                    && p.resolved.is_none() {
                    for d in &p.diffs {
                        println!("DIFF line {:?} {:?}\n{}", d.start_line, d.stats(), unified_patch("file", &[d]));
                    }
                    let want = match std::env::var("DRIVE_PERMISSION").as_deref() {
                        Ok("reject") => PermissionOptionKind::RejectOnce,
                        Ok("always") => PermissionOptionKind::AllowAlways,
                        _ => PermissionOptionKind::AllowOnce,
                    };
                    let opt = p.options.iter().find(|o| o.kind == want).or(p.options.first()).unwrap();
                    cmd.send(SessionCommand::RespondPermission { entry_id: p.id.clone(), option_id: opt.id.clone() }).unwrap();
                }
                if let SessionEvent::Upsert { entry: Entry::Question(q) } = &e {
                    let answers = q.questions.iter().map(|qq| vec![qq.options.first().map(|o| o.label.clone()).unwrap_or("yes".into())]).collect();
                    // DRIVE_ANSWER_DELAY=<secs> answers late, to exercise the tool-call timeout.
                    let delay = std::env::var("DRIVE_ANSWER_DELAY").ok().and_then(|v| v.parse::<u64>().ok()).unwrap_or(0);
                    let (c, id) = (cmd.clone(), q.id.clone());
                    tokio::spawn(async move {
                        tokio::time::sleep(std::time::Duration::from_secs(delay)).await;
                        let _ = c.send(SessionCommand::AnswerQuestion { entry_id: id, answers });
                    });
                }
                if matches!(e, SessionEvent::Status { status: SessionStatus::Idle }) && prompted && state.entries.iter().any(|e| matches!(e, Entry::TurnEnd{..})) && !state.entries.iter().any(Entry::is_pending_input) {
                    prompted = false;
                    cmd.send(SessionCommand::Shutdown).unwrap();
                }
            }
            DriverOutput::SubEvent(_, tool, e) => println!("SUBAGENT {tool}: {}", serde_json::to_string(&e).unwrap().chars().take(200).collect::<String>()),
            DriverOutput::Usage(u) => println!("USAGE {u:?}"),
            DriverOutput::Exited(_, err) => { println!("EXITED {err:?}"); break; }
        }
    }
    println!("\n==== FINAL TRANSCRIPT ({} entries, status {:?}, ctx {:?})", state.entries.len(), state.meta.status, state.meta.context);
    for e in &state.entries { println!("- {}", serde_json::to_string(e).unwrap().chars().take(220).collect::<String>()); }
}
