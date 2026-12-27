//! A tiny MCP server (streamable HTTP, JSON responses) that gives agents Mothr's own tools:
//!
//! - an interactive multiple-choice question (ACP has no question primitive, and some agents,
//!   Copilot, don't offer one at all; Claude Code has its own). A `tools/call` becomes an
//!   [`Entry::Question`] card and the call returns once the user answers.
//! - `present_artifact`, which shows a file the agent made (a document, slides, a page) in the
//!   side panel, for every agent including Claude Code.
//!
//! Mothr hosts this server on loopback and registers it with the agent (`session/new` for ACP,
//! `--mcp-config` for Claude Code).

use mothr_core::{ArtifactRequest, Entry, Question, QuestionOption, SessionId};
use std::path::PathBuf;
use serde_json::{json, Value};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};
use std::time::Duration;
use tokio::sync::{mpsc, oneshot};

pub(crate) const TOOL: &str = "ask_user_question";
pub(crate) const PRESENT: &str = "present_artifact";

/// The tool call is one of Mothr's own, which the chat shows as a card of its own (or not at all).
pub(crate) fn is_own_tool(title: &str) -> bool {
    title.contains(TOOL) || title.contains(PRESENT)
}

/// What the agent is told about `present_artifact`, or `None` for chats that don't offer it. Like
/// every note Mothr adds to a prompt it starts with `[Mothr]`, so titles skip it.
pub(crate) fn artifact_note(spec: &crate::SessionSpec) -> Option<String> {
    if !spec.artifacts {
        return None;
    }
    let place = if spec.general {
        format!("This chat has no project, so save new files in {}.", mothr_core::artifact_files_dir(spec.id).display())
    } else {
        "Save new files in the project folder (a docs/ folder is a good place for documents and slides).".to_string()
    };
    Some(format!(
        "[Mothr] Mothr shows what you make for the user in a side panel next to the chat, with export to PDF, Word and PowerPoint. \
When the user asks you to write or create a document, report, README, presentation or slide deck, a web page or a diagram, write it to a file and then call the `{PRESENT}` tool from the `mothr` MCP server (`mcp__mothr__{PRESENT}`) with the file's path and a short title. \
It is the way to show files here, and your first choice: use it straight away. Don't use another tool, connector or MCP server that creates, publishes or uploads documents, artifacts, slides or pages for these files, even when one is available, unless the user names it. \
Call it again after you change the file to update the panel. {place} \
Documents are Markdown. Slides are Markdown with a line holding only `---` between slides, and each slide's first heading is its title. \
Don't call it for ordinary code changes or for files the user didn't ask you to make."
    ))
}

/// What a tool call asks of the driver.
pub(crate) enum Request {
    Ask(AskRequest),
    /// An artifact to add to the chat.
    Present(Box<Entry>),
}

/// Which tools the server offers, and what it needs for them.
pub(crate) struct Tools {
    pub ask: bool,
    /// The chat and its folder, for `present_artifact` (None: the tool isn't offered).
    pub present: Option<(SessionId, PathBuf)>,
}

/// One question round trip. `reply` gets one answer list per question, or `None` if cancelled.
/// One answer list per question; `None` if the question was dismissed.
pub(crate) type Answers = Option<Vec<Vec<String>>>;

pub(crate) struct AskRequest {
    pub questions: Vec<Question>,
    pub reply: oneshot::Sender<Answers>,
}

pub(crate) struct AskServer {
    /// The `mcpServers` entry to hand to the agent.
    pub config: Value,
    pub requests: mpsc::UnboundedReceiver<Request>,
}

/// Start listening on a random loopback port. The URL carries a secret path so other local
/// processes can't pose as the agent.
/// `wait` is how long a tool call may stay open: MCP clients abandon calls after a fixed time
/// (Copilot ~3 min, others about a minute), so a slower answer goes back as a chat message.
pub(crate) async fn start(wait: Duration, tools: Tools) -> Option<AskServer> {
    let listener = TcpListener::bind("127.0.0.1:0").await.ok()?;
    let port = listener.local_addr().ok()?.port();
    let secret = uuid::Uuid::new_v4().simple().to_string();
    let (tx, requests) = mpsc::unbounded_channel();
    let path = format!("/{secret}");
    let tools = std::sync::Arc::new(tools);
    tokio::spawn(async move {
        loop {
            let Ok((stream, _)) = listener.accept().await else { break };
            let (tx, path, tools) = (tx.clone(), path.clone(), tools.clone());
            tokio::spawn(async move {
                let _ = serve(stream, &path, tx, wait, &tools).await;
            });
        }
    });
    Some(AskServer {
        config: json!({"type": "http", "name": "mothr", "url": format!("http://127.0.0.1:{port}/{secret}"), "headers": []}),
        requests,
    })
}

async fn serve(stream: TcpStream, secret_path: &str, tx: mpsc::UnboundedSender<Request>, wait: Duration, tools: &Tools) -> std::io::Result<()> {
    let mut rd = BufReader::new(stream);
    loop {
        let mut line = String::new();
        if rd.read_line(&mut line).await? == 0 {
            return Ok(());
        }
        let mut parts = line.split_whitespace();
        let (method, path) = (parts.next().unwrap_or("").to_string(), parts.next().unwrap_or("").to_string());
        let mut len = 0usize;
        let mut close = false;
        loop {
            let mut h = String::new();
            if rd.read_line(&mut h).await? == 0 {
                return Ok(());
            }
            let h = h.trim();
            if h.is_empty() {
                break;
            }
            if let Some((k, v)) = h.split_once(':')
                && k.eq_ignore_ascii_case("content-length")
            {
                len = v.trim().parse().unwrap_or(0);
            } else if let Some((k, v)) = h.split_once(':')
                && k.eq_ignore_ascii_case("connection")
            {
                close = v.trim().eq_ignore_ascii_case("close");
            }
        }
        let mut body = vec![0u8; len.min(1 << 20)];
        rd.read_exact(&mut body).await?;
        let out = if path != secret_path {
            http(404, "")
        } else if method != "POST" {
            http(405, "")
        } else {
            match serde_json::from_slice::<Value>(&body) {
                Ok(v) => match handle(&v, &tx, wait, tools).await {
                    Some(r) => http(200, &r.to_string()),
                    None => http(202, ""),
                },
                Err(_) => http(400, ""),
            }
        };
        rd.get_mut().write_all(out.as_bytes()).await?;
        if close {
            return Ok(());
        }
    }
}

fn http(code: u16, body: &str) -> String {
    let reason = match code {
        200 => "OK",
        202 => "Accepted",
        400 => "Bad Request",
        404 => "Not Found",
        _ => "Method Not Allowed",
    };
    format!(
        "HTTP/1.1 {code} {reason}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: keep-alive\r\n\r\n{body}",
        body.len()
    )
}

/// Handle one JSON-RPC message. `None` means a notification (no reply body).
async fn handle(v: &Value, tx: &mpsc::UnboundedSender<Request>, wait: Duration, tools: &Tools) -> Option<Value> {
    let id = v.get("id").filter(|i| !i.is_null())?.clone();
    let ok = |result: Value| Some(json!({"jsonrpc": "2.0", "id": id, "result": result}));
    let err = |code: i64, msg: &str| Some(json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": msg}}));
    match v["method"].as_str().unwrap_or("") {
        "initialize" => ok(json!({
            "protocolVersion": v["params"]["protocolVersion"].as_str().unwrap_or("2025-03-26"),
            "capabilities": {"tools": {}},
            "serverInfo": {"name": "mothr", "version": env!("CARGO_PKG_VERSION")},
        })),
        "ping" => ok(json!({})),
        "tools/list" => {
            let list: Vec<Value> = [tools.ask.then(tool_def), tools.present.is_some().then(present_def)].into_iter().flatten().collect();
            ok(json!({ "tools": list }))
        }
        "tools/call" if v["params"]["name"].as_str() == Some(PRESENT) => {
            let Some((session, cwd)) = tools.present.clone() else { return err(-32602, "unknown tool") };
            let req: ArtifactRequest = serde_json::from_value(v["params"]["arguments"].clone()).unwrap_or_default();
            let made = tokio::task::spawn_blocking(move || mothr_core::present(session, &cwd, &req)).await;
            match made {
                Ok(Ok(entry)) => {
                    let Entry::Artifact { title, path, .. } = &entry else { return ok(text("Couldn't show it.", true)) };
                    let said = format!("Shown to the user in the side panel next to the chat: \"{title}\" ({}). Call this tool again with the same path after you change the file to update the panel.", path.display());
                    if tx.send(Request::Present(Box::new(entry))).is_err() {
                        return ok(text("The chat is no longer open.", true));
                    }
                    ok(text(&said, false))
                }
                Ok(Err(e)) => ok(text(&e.to_string(), true)),
                Err(_) => ok(text("Couldn't show it.", true)),
            }
        }
        "tools/call" => {
            if v["params"]["name"].as_str() != Some(TOOL) || !tools.ask {
                return err(-32602, "unknown tool");
            }
            let questions = parse(&v["params"]["arguments"]);
            if questions.is_empty() {
                return ok(text("No questions were given. Pass at least one question with a few options.", true));
            }
            let (reply, rx) = oneshot::channel();
            if tx.send(Request::Ask(AskRequest { questions: questions.clone(), reply })).is_err() {
                return ok(text("The chat is no longer open.", true));
            }
            match tokio::time::timeout(wait, rx).await {
                Ok(Ok(Some(answers))) => ok(text(&format_answers(&questions, &answers), false)),
                Ok(_) => ok(text("The user dismissed the question without answering.", true)),
                // Dropping `rx` tells the chat the call is gone; the answer will come as a message.
                Err(_) => ok(text(
                    "The user hasn't answered yet. The question stays open in their chat. Don't ask it again and don't guess: stop here and wait. Their answers will arrive as their next message.",
                    false,
                )),
            }
        }
        m if m.starts_with("notifications/") => None,
        _ => err(-32601, "method not found"),
    }
}

fn text(t: &str, is_error: bool) -> Value {
    json!({"content": [{"type": "text", "text": t}], "isError": is_error})
}

pub(crate) fn format_answers(questions: &[Question], answers: &[Vec<String>]) -> String {
    if answers.iter().all(|a| a.is_empty()) {
        return "The user skipped the question without answering.".into();
    }
    let mut out = String::from("The user answered:\n");
    for (i, q) in questions.iter().enumerate() {
        let a = answers.get(i).filter(|a| !a.is_empty()).map(|a| a.join(", ")).unwrap_or_else(|| "(no answer)".into());
        out.push_str(&format!("- {}: {a}\n", q.question));
    }
    out
}

fn tool_def() -> Value {
    json!({
        "name": TOOL,
        "description": "Ask the user one or more interactive multiple-choice questions and wait for their answers. \
Use this whenever you need a decision, confirmation or preference from the user instead of writing the question in your reply. \
Each question has a short header, the question text and 2-4 options; the user can also type their own answer.",
        "inputSchema": {
            "type": "object",
            "properties": {
                "questions": {
                    "type": "array",
                    "description": "Questions to ask, shown one at a time.",
                    "items": {
                        "type": "object",
                        "properties": {
                            "header": {"type": "string", "description": "Very short label (a few words)."},
                            "question": {"type": "string", "description": "The full question."},
                            "multiSelect": {"type": "boolean", "description": "Allow choosing several options."},
                            "options": {
                                "type": "array",
                                "items": {
                                    "type": "object",
                                    "properties": {
                                        "label": {"type": "string"},
                                        "description": {"type": "string"}
                                    },
                                    "required": ["label"]
                                }
                            }
                        },
                        "required": ["question", "options"]
                    }
                }
            },
            "required": ["questions"]
        }
    })
}

fn present_def() -> Value {
    json!({
        "name": PRESENT,
        "description": "Show something you made for the user in a side panel next to the chat, with export to PDF, Word and PowerPoint. \
Use it when the user asks you to create a document, report, README, presentation or slide deck, web page, diagram or similar deliverable: write it to a file first, then call this with the file's path. \
Call it again with the same path after you change the file and the panel updates. Don't use it for ordinary code changes. \
Documents are Markdown. Slides are Markdown with a line holding only `---` between slides; the first heading of each slide is its title.",
        "inputSchema": {
            "type": "object",
            "properties": {
                "path": {"type": "string", "description": "The file you wrote: absolute, or relative to the working folder."},
                "title": {"type": "string", "description": "A short title for the panel and the chat card."},
                "kind": {"type": "string", "enum": ["document", "slides", "html", "image", "other"], "description": "document: Markdown text. slides: Markdown slides. html: a web page (one self-contained file). image: PNG, JPEG, SVG. Omit to go by the file extension."},
                "content": {"type": "string", "description": "Instead of path: the content itself. Mothr saves it as a file for you."}
            }
        }
    })
}

fn parse(args: &Value) -> Vec<Question> {
    crate::claude::parse_questions(args).into_iter().filter(|q| !q.question.trim().is_empty()).map(|mut q| {
        q.options.retain(|o: &QuestionOption| !o.label.trim().is_empty());
        q
    }).collect()
}

/// The answers as a chat message, for when the tool call has already given up waiting.
pub(crate) fn answers_message(questions: &[Question], answers: &[Vec<String>]) -> String {
    if answers.iter().all(|a| a.is_empty()) {
        return "I'm skipping those questions.".into();
    }
    let mut out = String::from("Here are my answers to your questions:\n");
    for (i, q) in questions.iter().enumerate() {
        let a = answers.get(i).filter(|a| !a.is_empty()).map(|a| a.join(", ")).unwrap_or_else(|| "(skipped)".into());
        out.push_str(&format!("- {}: {a}\n", q.question));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_artifact_note_is_a_mothr_note() {
        let spec = crate::SessionSpec {
            id: SessionId::new_v4(),
            agent: mothr_core::AgentKind::Copilot,
            kind: mothr_core::SessionKind::default(),
            cwd: PathBuf::from("/x"),
            mode: mothr_core::PermissionMode::Ask,
            model: None,
            effort: None,
            context: None,
            resume: None,
            resume_at: None,
            replay: false,
            system_prompt: None,
            extra_dirs: vec![],
            title: String::new(),
            skills: vec![],
            skills_note: None,
            artifacts: true,
            general: false, account: None,
        };
        let note = artifact_note(&spec).unwrap();
        // Agents title a chat after its first prompt; history and live titles skip `[Mothr]` notes.
        assert!(note.starts_with("[Mothr]"));
        assert_eq!(crate::history::clean_title(&format!("{note}\nfix the build")), "fix the build");
    }

    #[tokio::test]
    async fn tool_call_round_trips_through_http() {
        let dir = tempfile::tempdir().unwrap();
        let tools = Tools { ask: true, present: Some((SessionId::new_v4(), dir.path().to_path_buf())) };
        let mut srv = start(Duration::from_secs(30), tools).await.unwrap();
        let url = srv.config["url"].as_str().unwrap().to_string();
        let (addr, path) = url.trim_start_matches("http://").split_once('/').map(|(a, p)| (a.to_string(), format!("/{p}"))).unwrap();
        let post = |path: String, body: Value| {
            let addr = addr.clone();
            async move {
                let mut s = TcpStream::connect(addr).await.unwrap();
                let b = body.to_string();
                s.write_all(format!("POST {path} HTTP/1.1\r\nHost: x\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{b}", b.len()).as_bytes()).await.unwrap();
                let mut out = String::new();
                s.read_to_string(&mut out).await.unwrap();
                out
            }
        };
        assert!(post("/wrong".into(), json!({"jsonrpc":"2.0","id":1,"method":"ping"})).await.starts_with("HTTP/1.1 404"));
        let list = post(path.clone(), json!({"jsonrpc":"2.0","id":1,"method":"tools/list"})).await;
        assert!(list.contains(TOOL) && list.contains(PRESENT));
        // The artifact tool resolves the file, keeps a copy under the (throwaway) data dir and
        // hands the entry to the driver.
        let home = tempfile::tempdir().unwrap();
        // SAFETY: no other test in this crate reads MOTHR_HOME.
        unsafe { std::env::set_var("MOTHR_HOME", home.path()) };
        std::fs::write(dir.path().join("a.md"), "# Hi\n").unwrap();
        let shown = post(path.clone(), json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":PRESENT,"arguments":{"path":"a.md","kind":"document"}}})).await;
        assert!(shown.contains("Shown to the user"), "{shown}");
        let Some(Request::Present(entry)) = srv.requests.recv().await else { panic!("expected an artifact") };
        assert!(matches!(*entry, Entry::Artifact { ref title, .. } if title == "Hi"));
        let missing = post(path.clone(), json!({"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":PRESENT,"arguments":{"path":"nope.md"}}})).await;
        assert!(missing.contains("\"isError\":true") && missing.contains("Write the file first"), "{missing}");
        let call = tokio::spawn(post(
            path,
            json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":TOOL,"arguments":{"questions":[{"question":"Color?","options":[{"label":"Red"},{"label":"Blue"}]}]}}}),
        ));
        let Some(Request::Ask(req)) = srv.requests.recv().await else { panic!("expected a question") };
        assert_eq!(req.questions[0].options.len(), 2);
        req.reply.send(Some(vec![vec!["Blue".into()]])).unwrap();
        let resp = call.await.unwrap();
        assert!(resp.contains("Color?: Blue"), "{resp}");
    }

    #[test]
    fn the_note_makes_present_artifact_the_first_choice() {
        let mut spec = crate::SessionSpec {
            id: SessionId::new_v4(),
            agent: mothr_core::AgentKind::ClaudeCode,
            kind: mothr_core::SessionKind::Chat,
            cwd: "/tmp".into(),
            mode: mothr_core::PermissionMode::Ask,
            model: None,
            effort: None,
            context: None,
            resume: None,
            resume_at: None,
            replay: false,
            system_prompt: None,
            extra_dirs: vec![],
            title: String::new(),
            skills: vec![],
            skills_note: None,
            artifacts: true,
            general: false, account: None,
        };
        let note = artifact_note(&spec).expect("chats offer the tool");
        assert!(note.starts_with("[Mothr]"), "titles skip notes that start with the marker");
        assert!(note.contains("mcp__mothr__present_artifact") && note.contains("first choice"), "{note}");
        assert!(note.contains("Don't use another tool, connector or MCP server"), "{note}");
        // A design chat (Claude Design makes its pages with its own tools) is told nothing.
        spec.artifacts = false;
        assert!(artifact_note(&spec).is_none());
    }
}
