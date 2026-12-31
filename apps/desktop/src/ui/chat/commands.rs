//! Everything a chat offers, for the command palette: what the agent asks for, the composer, the
//! header's tools and menu, and its messages. The panels beside it add theirs.

use super::*;
use crate::ui::artifact::{Target, export_commands};
use crate::ui::commands::options::{mode_command, setting_commands};
use crate::ui::commands::{changes, files, pr, prompt_editor};
use crate::ui::host::host;
use crate::ui::palette::{Commands, not_empty};
use crate::ui::{accounts, worktree};
use mothr_ui::composer::{apply_pick, settings_of};
use mothr_ui::transcript::tool_diff;

/// A message's first line, short enough for a list.
fn gist(text: &str) -> String {
    let line = text.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or("(empty)");
    let mut out: String = line.chars().take(90).collect();
    if line.chars().count() > 90 {
        out.push('…');
    }
    out
}

/// The fenced code blocks of Markdown text, with their language.
fn code_blocks(text: &str) -> Vec<(String, String)> {
    let mut out = vec![];
    // The fence that is open, its language and what it holds so far.
    let mut open: Option<(String, String, String)> = None;
    for line in text.lines() {
        let start = line.trim_start();
        let ticks: String = start.chars().take_while(|c| *c == '`' || *c == '~').collect();
        match &mut open {
            Some((fence, ..)) if ticks.len() >= fence.len() && ticks.starts_with(fence.as_str()) && start.trim_end() == ticks => {
                let (_, lang, code) = open.take().expect("a fence is open");
                out.push((lang, code));
            }
            Some((_, _, code)) => {
                code.push_str(line);
                code.push('\n');
            }
            None if ticks.len() >= 3 => open = Some((ticks.clone(), start[ticks.len()..].trim().to_string(), String::new())),
            None => {}
        }
    }
    out
}

impl ChatView {
    pub fn commands(this: &Entity<Self>, out: &mut Commands, window: &mut Window, cx: &mut App) {
        let v = this.read(cx);
        let store = v.store.clone();
        let Some(s) = store.read(cx).session(v.id).cloned() else { return };
        let (id, busy) = (v.id, v.composer.read(cx).is_busy(cx));

        Self::asked(this, &s, out, cx);
        if let Some(editor) = this.read(cx).editor() {
            prompt_editor::commands(&editor, out, cx);
        }
        Self::composer(this, &s, busy, out, cx);
        Self::settings(this, &s, busy, out, cx);
        Self::tools(this, &s, out, cx);
        Self::transcript(this, &s, out, window, cx);
        Self::pull_request(&store, &s, out, cx);

        // Agents of this chat, and the chat this one works for.
        if let Some(parent) = s.meta.parent {
            out.on(this, "Chat", "Go to the Orchestrator", move |_, _, cx| cx.emit(ChatEvent::Open(parent))).alias("Open Parent Chat");
        }
        let kids: Vec<SessionMeta> = store.read(cx).children(id).into_iter().map(|k| k.meta.clone()).collect();
        if !kids.is_empty() {
            let open = this.read(cx).agents_open;
            out.on(this, "Agents Map", if open { "Back to the Chat" } else { "Show Subagents as a Map" }, move |v, window, cx| v.set_agents_open(!open, window, cx)).id("agents.map").alias("Toggle Agents Map");
            let (me, list) = (this.clone(), kids.clone());
            out.pick("Chat", "Go to a Subagent…", "Which subagent's chat to open", move |out, _, _| {
                for k in &list {
                    let id = k.id;
                    out.item(&me, k.title.clone(), move |_, _, cx| cx.emit(ChatEvent::Open(id))).detail(k.status.label().to_string());
                }
            });
            let live: Vec<SessionMeta> = kids.into_iter().filter(|k| k.status.is_live()).collect();
            if !live.is_empty() {
                let store = store.clone();
                out.pick("Chat", "Stop a Subagent…", "Which subagent to stop", move |out, _, _| {
                    for k in &live {
                        out.send(&store, "", k.title.clone(), AppCommand::Session { id: k.id, command: SessionCommand::Cancel }).detail(k.status.label().to_string());
                    }
                });
            }
        }

        // The panels on screen.
        let v = this.read(cx);
        if let Some((_, usual, _)) = v.side_panel(cx).filter(|_| !v.graph_full) {
            let share = tokens::appearance().side_share(usual);
            for (title, to) in [("Make the Side Panel Wider", share + 0.08), ("Make the Side Panel Narrower", share - 0.08)] {
                let store = store.clone();
                out.add("View", title, move |_, cx| set_side_share(&store, Some(to.clamp(0.2, 0.8)), cx)).alias("Resize Side Panel");
            }
            if tokens::appearance().side_panel.is_some() {
                let store = store.clone();
                out.add("View", "Reset the Side Panel Width", move |_, cx| set_side_share(&store, None, cx)).alias("Resize Side Panel");
            }
        }
        let (panel, artifact) = (v.changes.clone().filter(|_| v.changes_open), v.artifact.clone().filter(|_| v.artifact_open));
        let (graph, map, terminal) = (v.graph.clone().filter(|_| v.graph_open), v.agent_map.clone().filter(|_| v.agents_open), v.terminal.clone().filter(|_| v.terminal_open));
        if let Some(p) = panel {
            changes::commands(&p, store.read(cx).hub.is_local(), out, cx);
        }
        if let Some((p, _)) = &v.files {
            files::commands(p, out, cx);
        }
        if let Some(p) = artifact {
            ArtifactPanel::commands(&p, out, cx);
        }
        if let Some(g) = graph {
            GitGraph::commands(&g, out, window, cx);
        }
        if let Some(m) = map {
            AgentMap::commands(&m, out, cx);
        }
        if let Some(t) = terminal {
            TerminalView::commands(&t, out);
        }
    }

    /// Permissions and questions waiting for an answer, in this chat.
    fn asked(this: &Entity<Self>, s: &SessionState, out: &mut Commands, cx: &App) {
        let dock = this.read(cx).question.clone();
        let mut edits = 0;
        for e in &s.entries {
            match e {
                Entry::Permission(p) if p.resolved.is_none() => {
                    let review = p.kind == ToolKind::Edit && !p.diffs.is_empty();
                    edits += review as usize;
                    for o in &p.options {
                        let title = match o.kind {
                            PermissionOptionKind::AllowOnce if review => "Accept",
                            PermissionOptionKind::RejectOnce if review => "Reject",
                            _ => o.label.as_str(),
                        };
                        let (entry_id, option_id) = (p.id.clone(), o.id.clone());
                        out.on(this, "Needs You", format!("{title} — {}", p.title), move |v, window, cx| {
                            v.dispatch(SessionCommand::RespondPermission { entry_id: entry_id.clone(), option_id: option_id.clone() }, window, cx);
                        })
                        .id(format!("permission.{:?}", o.kind))
                        .about(match o.kind {
                            PermissionOptionKind::AllowOnce | PermissionOptionKind::AllowAlways => "approve allow permission",
                            PermissionOptionKind::RejectOnce | PermissionOptionKind::RejectAlways => "deny reject permission",
                        });
                    }
                }
                Entry::Question(q) if q.answers.is_none() => {
                    let n = q.questions.len().max(1);
                    let (qi, picked) = dock.read(cx).step(q);
                    let Some(question) = q.questions.get(qi) else { continue };
                    let multi = question.multi_select;
                    for o in &question.options {
                        let (entry, label) = (q.id.clone(), o.label.clone());
                        out.on(&dock, "Needs You", format!("{} — {}", if multi { "Pick or Unpick" } else { "Answer" }, o.label), move |v, window, cx| {
                            if multi {
                                v.pick_answer(&entry, qi, &label, true, cx);
                            } else {
                                v.answer(&entry, qi, n, &label, window, cx);
                            }
                        })
                        .id("question.answer")
                        .detail(question.question.clone())
                        .about(o.description.clone().unwrap_or_default())
                        .on(picked.contains(&o.label));
                    }
                    let (me, entry) = (dock.downgrade(), q.id.clone());
                    out.ask("Needs You", "Type an Answer…", question.question.clone(), "", not_empty, move |text, window, cx| {
                        me.update(cx, |v, cx| {
                            v.pick_answer(&entry, qi, text.trim(), multi, cx);
                            v.next_question(&entry, qi, n, window, cx);
                        })
                        .ok();
                    })
                    .detail(question.question.clone());
                    if !picked.is_empty() {
                        let entry = q.id.clone();
                        out.on(&dock, "Needs You", if qi + 1 == n { "Send the Answer" } else { "Next Question" }, move |v, window, cx| v.next_question(&entry, qi, n, window, cx)).id("question.next");
                    }
                    if qi > 0 {
                        let entry = q.id.clone();
                        out.on(&dock, "Needs You", "Previous Question", move |v, _, cx| v.previous_question(&entry, cx));
                    }
                    let entry_id = q.id.clone();
                    out.on(this, "Needs You", "Skip the Question", move |v, window, cx| v.dispatch(SessionCommand::AnswerQuestion { entry_id: entry_id.clone(), answers: vec![] }, window, cx));
                }
                _ => {}
            }
        }
        if edits > 1 {
            for (title, accept) in [("Accept All Edits", true), ("Reject All Edits", false)] {
                out.on(this, "Needs You", title, move |v, window, cx| {
                    let Some(s) = v.store.read(cx).session(v.id) else { return };
                    let want = if accept { PermissionOptionKind::AllowOnce } else { PermissionOptionKind::RejectOnce };
                    let answers: Vec<(String, String)> = s
                        .entries
                        .iter()
                        .filter_map(|e| match e {
                            Entry::Permission(p) if p.resolved.is_none() && p.kind == ToolKind::Edit && !p.diffs.is_empty() => p.options.iter().find(|o| o.kind == want).map(|o| (p.id.clone(), o.id.clone())),
                            _ => None,
                        })
                        .collect();
                    for (entry_id, option_id) in answers {
                        v.dispatch(SessionCommand::RespondPermission { entry_id, option_id }, window, cx);
                    }
                });
            }
        }
    }

    /// The message box: sending, what goes with the message, the queue and slash commands.
    fn composer(this: &Entity<Self>, s: &SessionState, busy: bool, out: &mut Commands, cx: &App) {
        let v = this.read(cx);
        let (id, store) = (v.id, v.store.clone());
        if busy {
            out.on(this, "Chat", "Stop the Agent", |v, window, cx| v.dispatch(SessionCommand::Cancel, window, cx)).alias("Cancel").alias("Interrupt").keys("escape");
        }
        for q in &s.meta.queue {
            let (queue_id, text) = (q.id.clone(), q.text.clone());
            out.on(this, "Queue", format!("Send Now “{}”", gist(&q.text)), move |v, window, cx| {
                let id = v.id;
                v.store.update(cx, |s, cx| s.dispatch(AppCommand::Dequeue { id, queue_id: queue_id.clone() }, window, cx));
                v.dispatch(SessionCommand::Prompt { text: text.clone(), attachments: vec![], delivery: Delivery::Interrupt }, window, cx);
            })
            .id("queue.now");
            out.send(&store, "Queue", format!("Remove “{}”", gist(&q.text)), AppCommand::Dequeue { id, queue_id: q.id.clone() }).id("queue.remove");
        }
        if !v.can_write(cx) {
            return;
        }
        let (me, c) = (&v.composer, v.composer.read(cx));
        if c.has_draft(cx) && v.editor.is_none() {
            if busy {
                let steer = s.meta.agent.supports_steering();
                if steer && c.editing().is_none() {
                    out.on(me, "Chat", "Steer the Agent With This Message", |v, window, cx| v.send(Delivery::Steer, window, cx)).keys("enter");
                }
                out.on(me, "Chat", "Queue This Message", |v, window, cx| v.send(Delivery::Normal, window, cx)).keys(if steer { "secondary-shift-enter" } else { "enter" });
                out.on(me, "Chat", "Send This Message Now", |v, window, cx| v.send(Delivery::Interrupt, window, cx)).keys("alt-enter").detail("Stops the current turn");
            } else {
                out.on(me, "Chat", "Send Message", |v, window, cx| v.send(Delivery::Normal, window, cx)).keys("enter");
            }
            out.on(me, "Chat", "Clear the Message Box", |v, window, cx| v.clear(window, cx));
        }
        if c.editing().is_some() {
            out.on(me, "Chat", "Stop Editing the Message", |v, window, cx| v.cancel_edit(window, cx)).alias("Cancel Edit").keys("escape");
        }
        out.on(this, "Chat", "Attach Files…", |v, _, cx| v.pick_files(cx)).alias("Add Images");
        for path in c.attachments() {
            let file = path.clone();
            out.on(me, "Chat", format!("Remove Attachment {}", folder_name(path)), move |v, _, cx| v.unattach(&file, cx)).id("chat.unattach");
        }
        for r in c.commit_refs() {
            let commit = r.clone();
            out.on(me, "Chat", format!("Remove Commit {}", r.short()), move |v, _, cx| v.remove_commit(&commit, cx)).id("chat.unref").detail(r.subject.clone());
        }
        if v.editor.is_none() && c.editor_allowed() {
            out.on(this, "Chat", "Write in the Full-Screen Editor", |v, window, cx| v.open_editor(window, cx)).keys("secondary-shift-e").alias("Open Prompt Editor");
        }
        let commands = if s.commands.iter().any(|c| !c.skill) { s.commands.clone() } else { store.read(cx).known_commands(s.meta.agent) };
        for c in commands {
            let cmd = c.clone();
            out.on(this, "Slash", format!("/{}", c.name), move |v, window, cx| {
                v.composer.update(cx, |c, cx| c.pick_slash(&cmd, window, cx));
                v.focus(window, cx);
            })
            .detail(c.description.clone().unwrap_or_default())
            .about(if c.skill { "skill slash command" } else { "slash command" });
        }
    }

    /// How the chat runs, and where.
    fn settings(this: &Entity<Self>, s: &SessionState, busy: bool, out: &mut Commands, cx: &App) {
        let v = this.read(cx);
        let (id, store, m) = (v.id, v.store.clone(), &s.meta);
        if !s.models.is_empty() {
            let host = host(&store);
            setting_commands(out, &settings_of(s, false), move |pick, window, cx| apply_pick(&host, id, pick, window, cx));
        }
        if !m.is_subagent() {
            let modes = if s.models.is_empty() { permission_modes(m.agent, &store.read(cx).known_models(m.agent, m.account.as_deref()), m.model.as_deref()) } else { s.permission_modes() };
            let me = this.downgrade();
            mode_command(out, m.agent, modes, m.permission_mode, move |mode, window, cx| {
                me.update(cx, |v, cx| v.dispatch(SessionCommand::SetMode { mode }, window, cx)).ok();
            });
        }
        let choices = store.read(cx).accounts_of(m);
        if !choices.is_empty() && !busy {
            accounts::account_command(out, "Chat", "Go On With Another Account…", choices, m.account.clone(), {
                let store = store.clone();
                move |account, window, cx| {
                    store.update(cx, |s, cx| s.dispatch(AppCommand::SetAccount { id, account: Some(account) }, window, cx));
                }
            });
        }
        if m.kind == SessionKind::Chat && !m.general && !m.is_subagent() {
            out.on(this, "Chat", "Add a Repo to This Chat…", move |_, _, cx| cx.emit(ChatEvent::AddProject(id))).alias("Work Across Repos");
            for (i, p) in m.extra_projects.iter().enumerate() {
                let mut projects = m.extra_projects.clone();
                projects.remove(i);
                out.send(&store, "Chat", format!("Remove {} From This Chat", folder_name(p)), AppCommand::SetExtraProjects { id, projects });
            }
        }
    }

    /// The header's buttons and its "…" menu.
    fn tools(this: &Entity<Self>, s: &SessionState, out: &mut Commands, cx: &App) {
        let v = this.read(cx);
        let (id, store, m) = (v.id, v.store.clone(), &s.meta);
        let hub = store.read(cx).hub.clone();
        let is_repo = m.kind == SessionKind::Chat && !m.general && crate::repo::is_repo(&hub, m.cwd());
        if m.kind == SessionKind::Chat && (is_repo || v.change_summary.1.total > 0) {
            let open = v.changes_open;
            out.on(this, "View", if open { "Hide Changes" } else { "Show Changes" }, move |v, _, cx| v.set_changes_open(!open, cx)).id("view.changes").alias("Toggle Changes").alias("Review Edits").about("diff files");
        }
        let made = store.read(cx).chat_files(id).unwrap_or_default().to_vec();
        let open = v.files.is_some();
        if !made.is_empty() || open {
            out.on(this, "View", if open { "Hide Files" } else { "Show Files" }, move |v, window, cx| v.set_files_open(!open, window, cx))
                .id("view.files")
                .alias("Toggle Files")
                .alias("Show Artifacts")
                .about("documents slides pages pictures made");
        }
        if !made.is_empty() {
            let (me, list) = (this.clone(), made.clone());
            out.pick("Files", "Open a File This Chat Made…", "Which file", move |out, _, _| {
                for f in list.iter().filter(|f| !f.missing) {
                    let file = f.clone();
                    out.item(&me, f.title.clone(), move |v, window, cx| v.show_artifact(file.session, file.entry.clone(), window, cx)).detail(f.name());
                }
            })
            .id("files.open")
            .alias("Open Artifact")
            .about("document slides page picture");
            let host = crate::ui::host::host(&store);
            files::share_commands(&host, made, out, cx);
        }
        if is_repo {
            let open = v.graph_open;
            out.on(this, "View", if open { "Hide Git Graph" } else { "Show Git Graph" }, move |v, window, cx| v.set_graph_open(!open, window, cx)).id("view.graph").alias("Toggle Git Graph").about("commits history log");
        }
        if m.agent.supports_remote_control() {
            let on = m.remote_control.enabled;
            out.on(this, "Chat", if on { "Turn Off Remote Control" } else { "Turn On Remote Control" }, move |v, window, cx| v.dispatch(SessionCommand::SetRemoteControl { enabled: !on }, window, cx))
                .id("chat.remote-control")
                .alias("Toggle Remote Control")
                .detail("Continue this chat from your phone");
            if let Some(url) = &m.remote_control.url {
                out.copy("Chat", "Copy the Remote Control Link", url.clone());
                out.link("Chat", "Open the Remote Control Page", url.clone());
            }
        }
        out.send(&store, "Chat", if m.pinned { "Unpin Chat" } else { "Pin Chat" }, AppCommand::PinSession { id, pinned: !m.pinned }).id("chat.pin").alias("Toggle Pin");
        {
            let store = store.downgrade();
            out.ask("Chat", "Rename Chat…", "Title of the chat", m.title.clone(), not_empty, move |title, window, cx| {
                store.update(cx, |s, cx| s.dispatch(AppCommand::Rename { id, title: title.trim().to_string() }, window, cx)).ok();
            });
        }
        let live = worktree::live(m).map(|w| w.path.clone());
        let cwd = m.cwd().to_path_buf();
        if hub.is_local() {
            let path = cwd.clone();
            out.add("Chat", if live.is_some() { "Open Worktree Folder" } else { "Open Repo Folder" }, move |_, cx| worktree::open_folder(&path, cx)).id("chat.folder").alias("Reveal in File Manager");
        }
        out.copy("Chat", if live.is_some() { "Copy Worktree Path" } else { "Copy Folder Path" }, cwd.display().to_string()).id("chat.copy-path");
        if live.is_some() {
            let store = store.clone();
            out.add("Chat", "Remove Worktree…", move |window, cx| worktree::ask(host(&store), id, false, window, cx));
        }
        if !m.is_subagent() {
            let others: Vec<mothr_core::Workspace> = {
                let s = store.read(cx);
                let here = s.workspace_of(m);
                s.workspaces.iter().filter(|w| Some(w.id) != here).cloned().collect()
            };
            if !others.is_empty() {
                let store = store.clone();
                out.pick("Chat", "Move to Another Workspace…", "Which workspace the chat goes to", move |out, _, _| {
                    for w in &others {
                        out.send(&store, "", w.name.clone(), AppCommand::SetWorkspace { id, workspace: w.id }).icon(crate::ui::workspaces::workspace_icon(w));
                    }
                });
            }
        }
        out.send(&store, "Chat", "Archive Chat", AppCommand::Archive { id, archived: true });
        out.add("Chat", "Delete Chat", move |window, cx| worktree::delete_chat(&host(&store), id, window, cx));
    }

    /// The messages: reading, copying, quoting, editing, and what the agent made.
    fn transcript(this: &Entity<Self>, s: &SessionState, out: &mut Commands, window: &mut Window, cx: &mut App) {
        let writes = !s.meta.is_subagent();
        let (composer, shown) = (this.read(cx).composer.clone(), this.read(cx).transcript.clone());
        let editable = s.meta.agent.supports_edit() && s.meta.parent.is_none();
        // Newest first: that is the one meant most of the time.
        let mut messages: Vec<(EntryId, String, bool, bool)> = vec![];
        let mut tools: Vec<ToolCall> = vec![];
        let mut images: Vec<PathBuf> = vec![];
        let mut artifacts: Vec<(EntryId, String, ArtifactKind)> = vec![];
        for e in s.entries.iter().rev() {
            match e {
                Entry::User { id, text, attachments, agent_ref, .. } => {
                    messages.push((id.clone(), text.clone(), true, editable && agent_ref.is_some()));
                    images.extend(attachments.iter().filter(|a| a.mime.as_deref().is_some_and(|m| m.starts_with("image/"))).map(|a| a.path.clone()));
                }
                Entry::Assistant { id, text, .. } => messages.push((id.clone(), text.clone(), false, false)),
                Entry::Tool(t) => tools.push(t.clone()),
                Entry::Image { path, .. } => images.push(path.clone()),
                Entry::Artifact { id, title, kind, .. } => artifacts.push((id.clone(), title.clone(), *kind)),
                _ => {}
            }
        }
        let selection = gpui_kit::base::TextSelection::selected_text(window, cx).trim().to_string();
        if !selection.is_empty() {
            out.copy("Chat", "Copy Selection", selection.clone());
            if writes {
                out.on(&composer, "Chat", "Quote the Selection in Your Reply", move |v, window, cx| v.quote(&selection, window, cx));
            }
        }
        if let Some((entry, text, ..)) = messages.iter().find(|m| !m.2) {
            out.copy("Chat", "Copy the Last Reply", text.clone()).alias("Copy Answer");
            if let Some(plain) = shown.read(cx).plain_text(entry, cx) {
                out.copy("Chat", "Copy the Last Reply as Plain Text", plain);
            }
            if writes {
                let text = text.clone();
                out.on(&composer, "Chat", "Quote the Last Reply", move |v, window, cx| v.quote(&text, window, cx));
            }
        }
        if let Some((entry, text, ..)) = messages.iter().find(|m| m.3) {
            let (entry, text) = (entry.clone(), text.clone());
            out.on(&composer, "Chat", "Edit and Resend Your Last Message", move |v, window, cx| v.start_edit(entry.clone(), text.clone(), window, cx));
        }
        if !messages.is_empty() {
            let who = |user: bool| if user { "You" } else { "The agent" };
            let list = messages.clone();
            out.pick("Chat", "Copy a Message…", "Which message", move |out, _, _| {
                for (_, text, user, _) in &list {
                    out.copy("", gist(text), text.clone()).detail(who(*user));
                }
            });
            if writes {
                let (me, list) = (composer.clone(), messages.clone());
                out.pick("Chat", "Quote a Message…", "Which message to quote in your reply", move |out, _, _| {
                    for (_, text, user, _) in &list {
                        let quoted = text.clone();
                        out.item(&me, gist(text), move |v, window, cx| v.quote(&quoted, window, cx)).detail(who(*user));
                    }
                });
            }
            if messages.iter().any(|m| m.3) {
                let (me, list) = (composer.clone(), messages.clone());
                out.pick("Chat", "Edit and Resend a Message…", "The conversation goes on from the one you pick", move |out, _, _| {
                    for (entry, text, _, _) in list.iter().filter(|m| m.3) {
                        let (entry, text) = (entry.clone(), text.clone());
                        out.item(&me, gist(&text), move |v, window, cx| v.start_edit(entry.clone(), text.clone(), window, cx));
                    }
                })
                .alias("Rewind");
            }
            if messages.iter().any(|m| m.1.contains("```") || m.1.contains("~~~")) {
                out.pick("Chat", "Copy a Code Block…", "Which code block, the newest first", move |out, _, _| {
                    for (_, text, ..) in messages.iter().filter(|m| !m.2) {
                        for (lang, code) in code_blocks(text).into_iter().rev() {
                            out.copy("", gist(&code), code.trim_end_matches('\n').to_string()).detail(lang);
                        }
                    }
                });
            }
        }
        if !tools.is_empty() {
            let steps = tools.clone();
            out.pick("Chat", "Copy a Command, Path or Output…", "Which step, the newest first", move |out, _, _| {
                for t in &steps {
                    if let Some(input) = t.input.clone().filter(|i| !i.trim().is_empty()) {
                        out.copy("", gist(&input), input).detail(format!("{} · input", t.title));
                    }
                    if let Some(output) = t.output.clone().filter(|o| !o.trim().is_empty()) {
                        out.copy("", gist(&output), output).detail(format!("{} · output", t.title));
                    }
                    let diff = tool_diff(t);
                    if !diff.trim().is_empty() {
                        out.copy("", t.title.clone(), diff).detail("diff");
                    }
                }
            });
            if tools.iter().any(|t| t.kind == ToolKind::Fetch) {
                out.pick("Chat", "Open an Address the Agent Read…", "Which address", move |out, _, _| {
                    for url in tools.iter().filter(|t| t.kind == ToolKind::Fetch).filter_map(|t| t.input.clone()).filter(|u| u.starts_with("http://") || u.starts_with("https://")) {
                        out.link("", url.clone(), url);
                    }
                });
            }
        }
        if !images.is_empty() {
            let hub = this.read(cx).store.read(cx).hub.clone();
            out.pick("Chat", "Open an Image…", "Which image, the newest first", move |out, _, cx| {
                for path in &images {
                    let local = crate::repo::local_path(&hub, path, cx);
                    out.add("", folder_name(path), move |window, cx| window.dispatch_action(Box::new(crate::ui::lightbox::ViewImage { path: local.clone() }), cx)).detail(path.parent().map(tildify).unwrap_or_default());
                }
            });
        }
        if let Some((entry, title, kind)) = artifacts.into_iter().find(|a| a.2 != ArtifactKind::Link)
            && !this.read(cx).artifact_open
        {
            let target = Target { store: this.read(cx).store.clone(), session: s.meta.id, entry, version: None };
            out.pick("Artifact", format!("Export “{title}”…"), "Save it as", move |out, _, _| export_commands(out, kind, &target)).id("artifact.export-last").alias("Download Artifact").about("pdf word powerpoint");
        }
        // Folded steps and reasoning, all at once.
        out.on(&shown, "Chat", "Expand All Steps", |v, _, cx| v.expand_all(cx));
        if shown.read(cx).any_expanded() {
            out.on(&shown, "Chat", "Collapse All Steps", |v, _, cx| v.collapse_all(cx));
        }
        out.on(&shown, "Chat", "Scroll to the Latest Message", |v, _, cx| v.scroll_to_end(cx)).alias("Jump to Bottom");
        out.on(&shown, "Chat", "Scroll to the Top", |v, _, cx| v.scroll_to_top(cx));
        if shown.read(cx).has_earlier(cx) {
            out.on(&shown, "Chat", "Load Earlier Messages", |v, _, cx| v.show_earlier(cx));
        }
    }

    /// From edits to a merged pull request.
    fn pull_request(store: &Entity<Store>, s: &SessionState, out: &mut Commands, cx: &App) {
        let m = &s.meta;
        if m.kind == SessionKind::Chat && !m.general && m.parent.is_none() && crate::repo::is_repo(&store.read(cx).hub, m.cwd()) {
            pr::commands(store, m, out, cx);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{code_blocks, gist};

    #[test]
    fn code_blocks_are_found_with_their_language() {
        let text = "Run\n```sh\nls\n```\nor\n~~~\na\n```\nb\n~~~\n";
        assert_eq!(code_blocks(text), vec![("sh".to_string(), "ls\n".to_string()), (String::new(), "a\n```\nb\n".to_string())]);
    }

    #[test]
    fn a_gist_is_the_first_line_with_words() {
        assert_eq!(gist("\n\n  Fix the login \nmore"), "Fix the login");
        assert_eq!(gist(&"x".repeat(200)).chars().count(), 91);
    }
}
