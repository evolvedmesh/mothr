//! GitHub through the `gh` CLI: whether it's installed and signed in, helpers to sign in or
//! grant more access, and the workflow runs of a repo.
//!
//! Everything here blocks (it starts `gh` and `git`); call it off the UI thread.

use mothr_core::process::no_window;
use mothr_core::{GithubAuthFlow, GithubStatus, RunState, WorkflowRun, parse_github_remote};
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::Arc;

pub mod inbox;
pub mod pr;
use std::time::{Duration, Instant};

/// The scopes Mothr needs: `repo` reads the runs of private repos.
pub const REQUIRED_SCOPES: &[&str] = &["repo"];

const HOST: &str = "github.com";
const TIMEOUT: Duration = Duration::from_secs(30);

/// The `gh` binary, looking in the usual bin folders too (a GUI app starts with a thin PATH).
pub fn gh_path() -> Option<PathBuf> {
    let home = mothr_core::home_dir();
    let mut dirs: Vec<PathBuf> = std::env::var_os("PATH").map(|p| std::env::split_paths(&p).collect()).unwrap_or_default();
    for d in [
        home.join(".local/bin"),
        PathBuf::from("/opt/homebrew/bin"),
        PathBuf::from("/usr/local/bin"),
        PathBuf::from("/usr/bin"),
        PathBuf::from("/snap/bin"),
        PathBuf::from("C:/Program Files/GitHub CLI"),
    ] {
        if d.is_dir() && !dirs.contains(&d) {
            dirs.push(d);
        }
    }
    let path = std::env::join_paths(dirs).ok()?;
    let cwd = std::env::current_dir().unwrap_or_default();
    which::which_in("gh", Some(path), cwd).ok()
}

pub(crate) fn gh(program: &Path) -> Command {
    let mut cmd = Command::new(program);
    cmd.env("GH_PROMPT_DISABLED", "1")
        .env("GH_NO_UPDATE_NOTIFIER", "1")
        .env("GH_SPINNER_DISABLED", "1")
        .env("NO_COLOR", "1")
        .stdin(Stdio::null());
    no_window(&mut cmd);
    cmd
}

pub(crate) struct Output {
    pub(crate) ok: bool,
    pub(crate) stdout: String,
    pub(crate) stderr: String,
}

/// Run to the end, or kill after `TIMEOUT` (a hung network shouldn't hang Mothr).
pub(crate) fn run(cmd: Command) -> Option<Output> {
    run_for(cmd, TIMEOUT)
}

pub(crate) fn run_for(mut cmd: Command, timeout: Duration) -> Option<Output> {
    let mut child = cmd.stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().ok()?;
    let mut out = child.stdout.take()?;
    let mut err = child.stderr.take()?;
    let reader = std::thread::spawn(move || {
        let mut s = String::new();
        std::io::Read::read_to_string(&mut out, &mut s).ok();
        s
    });
    let err_reader = std::thread::spawn(move || {
        let mut s = String::new();
        std::io::Read::read_to_string(&mut err, &mut s).ok();
        s
    });
    let start = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(s)) => break s,
            Ok(None) if start.elapsed() > timeout => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(40)),
            Err(_) => return None,
        }
    };
    Some(Output { ok: status.success(), stdout: reader.join().unwrap_or_default(), stderr: err_reader.join().unwrap_or_default() })
}

/// Is `gh` installed, signed in, and allowed to read workflow runs?
pub fn status() -> GithubStatus {
    let Some(program) = gh_path() else { return GithubStatus::Missing };
    // `-i` prints the response headers, which carry the token's scopes.
    let mut cmd = gh(&program);
    cmd.args(["api", "-i", "--hostname", HOST, "user"]);
    let Some(out) = run(cmd) else { return GithubStatus::Unknown };
    if !out.ok {
        let e = out.stderr.to_lowercase();
        // Offline or a GitHub hiccup is not "signed out".
        let auth = e.contains("gh auth login") || e.contains("http 401") || e.contains("not logged in") || e.contains("bad credentials");
        return if auth { GithubStatus::SignedOut } else { GithubStatus::Unknown };
    }
    parse_status(&out.stdout)
}

/// The sign-in state from `gh api -i user` output.
pub fn parse_status(output: &str) -> GithubStatus {
    let (head, body) = output.split_once("\r\n\r\n").or_else(|| output.split_once("\n\n")).unwrap_or((output, ""));
    let user = serde_json::from_str::<serde_json::Value>(body.trim())
        .ok()
        .and_then(|v| v.get("login").and_then(|l| l.as_str()).map(str::to_string))
        .unwrap_or_default();
    let scopes = head.lines().find_map(|l| {
        let (k, v) = l.split_once(':')?;
        k.eq_ignore_ascii_case("x-oauth-scopes").then(|| v.split(',').map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect::<Vec<_>>())
    });
    // Fine-grained and app tokens send no scope header: nothing to check, so trust them.
    let Some(scopes) = scopes else { return GithubStatus::Ready { user } };
    let missing: Vec<String> = REQUIRED_SCOPES.iter().filter(|r| !scopes.iter().any(|s| s == *r)).map(|s| s.to_string()).collect();
    if missing.is_empty() { GithubStatus::Ready { user } } else { GithubStatus::NeedsAccess { user, missing } }
}

/// "owner/name" of the GitHub remote of the repo at `project` (origin first).
pub fn repo_slug(project: &Path) -> Option<String> {
    let mut cmd = Command::new("git");
    cmd.arg("-C").arg(project).args(["remote", "-v"]).stdin(Stdio::null());
    no_window(&mut cmd);
    let out = run(cmd)?;
    if !out.ok {
        return None;
    }
    let remotes: Vec<(&str, &str)> = out.stdout.lines().filter(|l| l.ends_with("(fetch)")).filter_map(|l| {
        let mut p = l.split_whitespace();
        Some((p.next()?, p.next()?))
    }).collect();
    remotes
        .iter()
        .find(|(n, _)| *n == "origin")
        .into_iter()
        .chain(remotes.iter())
        .find_map(|(_, url)| parse_github_remote(url))
}

/// The newest workflow runs of `repo` ("owner/name"). `Err` is a sentence for the user.
pub fn runs(repo: &str, limit: usize) -> Result<Vec<WorkflowRun>, String> {
    let program = gh_path().ok_or("GitHub CLI isn't installed")?;
    let mut cmd = gh(&program);
    cmd.args(["run", "list", "-R", repo, "-L", &limit.to_string(), "--json"])
        .arg("databaseId,workflowName,displayTitle,headBranch,headSha,event,status,conclusion,url,startedAt,updatedAt");
    let out = run(cmd).ok_or("GitHub didn't answer")?;
    if !out.ok {
        return Err(explain(&out.stderr));
    }
    parse_runs(&out.stdout).ok_or_else(|| "GitHub sent something Mothr didn't understand".to_string())
}

/// Plain words for a `gh` failure.
fn explain(stderr: &str) -> String {
    let e = stderr.to_lowercase();
    if e.contains("http 404") || e.contains("could not resolve") {
        "This sign-in can't see the repo, or it has no Actions".into()
    } else if e.contains("http 403") || e.contains("scope") || e.contains("resource not accessible") {
        "This sign-in isn't allowed to read Actions here".into()
    } else if e.contains("gh auth login") || e.contains("http 401") {
        "Not signed in to GitHub".into()
    } else if e.contains("rate limit") {
        "GitHub rate limit reached; trying again later".into()
    } else {
        stderr.lines().find(|l| !l.trim().is_empty()).unwrap_or("GitHub request failed").trim().to_string()
    }
}

/// The runs in `gh run list --json` output.
pub fn parse_runs(json: &str) -> Option<Vec<WorkflowRun>> {
    let v: serde_json::Value = serde_json::from_str(json).ok()?;
    let s = |r: &serde_json::Value, k: &str| r.get(k).and_then(|x| x.as_str()).unwrap_or_default().to_string();
    let t = |r: &serde_json::Value, k: &str| r.get(k).and_then(|x| x.as_str()).and_then(|x| x.parse().ok());
    v.as_array()?
        .iter()
        .map(|r| {
            Some(WorkflowRun {
                id: r.get("databaseId")?.as_u64()?,
                workflow: s(r, "workflowName"),
                title: s(r, "displayTitle"),
                branch: s(r, "headBranch"),
                sha: s(r, "headSha"),
                event: s(r, "event"),
                state: RunState::from_github(&s(r, "status"), &s(r, "conclusion")),
                url: s(r, "url"),
                started_at: t(r, "startedAt"),
                updated_at: t(r, "updatedAt"),
            })
        })
        .collect()
}

/// A sign-in running: `gh` waits for the user to enter a code in the browser.
pub struct AuthFlow {
    child: Arc<parking_lot::Mutex<Child>>,
}

impl AuthFlow {
    /// Stop waiting.
    pub fn cancel(&self) {
        let _ = self.child.lock().kill();
    }
}

/// Which `gh` command to run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AuthKind {
    /// `gh auth login --web`.
    SignIn,
    /// `gh auth refresh`, asking for the scopes Mothr needs.
    GrantAccess,
}

impl AuthKind {
    pub fn purpose(self) -> &'static str {
        match self {
            AuthKind::SignIn => "Sign in",
            AuthKind::GrantAccess => "Grant access",
        }
    }
}

/// Start signing in (or granting access). `on_flow` gets the code to enter once `gh` prints it;
/// `on_done` is called when `gh` exits, with whether it succeeded or what went wrong.
pub fn start_auth(
    kind: AuthKind,
    on_flow: impl Fn(GithubAuthFlow) + Send + 'static,
    on_done: impl FnOnce(Result<(), String>) + Send + 'static,
) -> Result<AuthFlow, String> {
    let program = gh_path().ok_or("GitHub CLI isn't installed")?;
    let mut cmd = gh(&program);
    match kind {
        AuthKind::SignIn => cmd.args(["auth", "login", "--web", "--hostname", HOST, "--git-protocol", "https", "--skip-ssh-key"]),
        AuthKind::GrantAccess => {
            cmd.args(["auth", "refresh", "--hostname", HOST]);
            for s in REQUIRED_SCOPES {
                cmd.args(["--scopes", s]);
            }
            &mut cmd
        }
    };
    cmd.stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = cmd.spawn().map_err(|e| format!("couldn't start gh: {e}"))?;
    let (out, err) = (child.stdout.take(), child.stderr.take());
    let child = Arc::new(parking_lot::Mutex::new(child));
    let (tx, rx) = std::sync::mpsc::channel::<String>();
    for stream in [out.map(|o| Box::new(o) as Box<dyn std::io::Read + Send>), err.map(|e| Box::new(e) as Box<dyn std::io::Read + Send>)].into_iter().flatten() {
        let tx = tx.clone();
        std::thread::spawn(move || {
            for line in BufReader::new(stream).split(b'\n').filter_map(Result::ok) {
                let _ = tx.send(String::from_utf8_lossy(&line).trim().to_string());
            }
        });
    }
    drop(tx);
    let waiter = child.clone();
    std::thread::spawn(move || {
        let mut tail: Vec<String> = vec![];
        let mut flow: Option<GithubAuthFlow> = None;
        // The output ends when `gh` exits and both pipes close.
        for line in rx {
            if let Some(code) = parse_code(&line) {
                let f = GithubAuthFlow { code, url: flow.as_ref().map(|f| f.url.clone()).unwrap_or_else(|| format!("https://{HOST}/login/device")), purpose: kind.purpose().into() };
                on_flow(f.clone());
                flow = Some(f);
            }
            if !line.is_empty() {
                tail.push(line);
                if tail.len() > 6 {
                    tail.remove(0);
                }
            }
        }
        let status = loop {
            match waiter.lock().try_wait() {
                Ok(Some(s)) => break Ok(s),
                Ok(None) => {}
                Err(e) => break Err(e),
            }
            std::thread::sleep(Duration::from_millis(40));
        };
        on_done(match status {
            Ok(s) if s.success() => Ok(()),
            _ => Err(tail.last().cloned().unwrap_or_else(|| "sign-in didn't finish".into())),
        });
    });
    Ok(AuthFlow { child })
}

/// The code in "! First copy your one-time code: ABCD-1234".
fn parse_code(line: &str) -> Option<String> {
    let rest = line.split_once("one-time code:")?.1.trim();
    let code: String = rest.chars().take_while(|c| c.is_ascii_alphanumeric() || *c == '-').collect();
    (code.len() >= 8).then_some(code)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn status_from_headers() {
        let ok = "HTTP/2.0 200 OK\r\nX-Oauth-Scopes: gist, repo, workflow\r\n\r\n{\"login\":\"octo\"}";
        assert_eq!(parse_status(ok), GithubStatus::Ready { user: "octo".into() });
        let thin = "HTTP/2.0 200 OK\nX-Oauth-Scopes: gist\n\n{\"login\":\"octo\"}";
        assert_eq!(parse_status(thin), GithubStatus::NeedsAccess { user: "octo".into(), missing: vec!["repo".into()] });
        let fine = "HTTP/2.0 200 OK\r\nContent-Type: application/json\r\n\r\n{\"login\":\"octo\"}";
        assert_eq!(parse_status(fine), GithubStatus::Ready { user: "octo".into() });
    }

    #[test]
    fn runs_parse() {
        let json = r#"[{"databaseId":7,"workflowName":"CI","displayTitle":"fix: x","headBranch":"dev","headSha":"abc","event":"push","status":"completed","conclusion":"success","url":"https://github.com/a/b/actions/runs/7","startedAt":"2026-12-01T10:00:00Z","updatedAt":"2026-12-01T10:05:00Z"},
            {"databaseId":8,"workflowName":"CI","displayTitle":"wip","headBranch":"x","headSha":"def","event":"pull_request","status":"in_progress","conclusion":"","url":"u","startedAt":"","updatedAt":""}]"#;
        let runs = parse_runs(json).unwrap();
        assert_eq!(runs.len(), 2);
        assert_eq!(runs[0].state, RunState::Success);
        assert!(runs[0].started_at.is_some());
        assert_eq!(runs[1].state, RunState::Running);
        assert!(runs[1].started_at.is_none());
        assert_eq!(parse_runs("[]"), Some(vec![]));
        assert_eq!(parse_runs("nope"), None);
    }

    #[test]
    fn device_code() {
        assert_eq!(parse_code("! First copy your one-time code: ABCD-1234").as_deref(), Some("ABCD-1234"));
        assert_eq!(parse_code("Logged in as x"), None);
    }

    #[test]
    fn explains_errors() {
        assert!(explain("HTTP 404: Not Found").contains("can't see"));
        assert!(explain("gh: To use GitHub CLI, run: gh auth login").contains("Not signed in"));
    }
}
