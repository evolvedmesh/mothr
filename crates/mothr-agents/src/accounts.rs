//! More logins of Claude Code beside the user's own (see [`mothr_core::AgentAccount`]).
//!
//! Claude Code keeps its login in its config folder, and `CLAUDE_CONFIG_DIR` says which folder
//! that is. An account made in Mothr is such a folder, where everything but the login and the
//! CLI's own state is a link to the user's (`~/.claude`): instructions, settings, skills,
//! plugins, and the transcripts, so a chat can go on under another account.

use crate::AccountRef;
use mothr_core::process::no_window;
use serde_json::{Map, Value, json};
use std::hash::{DefaultHasher, Hash as _, Hasher as _};
use std::io::{BufRead as _, BufReader, Read, Write as _};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::Arc;
use std::time::Duration;

/// Folders every Claude Code makes for itself: made in the user's folder when missing, so both
/// accounts end up with the same one.
const SHARED_ALWAYS: &[&str] = &["projects", "file-history", "plans", "plugins"];
/// What else is shared once the user has it.
const SHARED: &[&str] =
    &["skills", "agents", "commands", "output-styles", "rules", "hooks", "workflows", "settings.json", "CLAUDE.md", "keybindings.json"];
/// Logins handed to the CLI through the environment. They would win over the account's own.
const LOGIN_ENV: &[&str] = &["ANTHROPIC_API_KEY", "ANTHROPIC_AUTH_TOKEN", "CLAUDE_CODE_OAUTH_TOKEN"];

/// Linking checks and then makes links: one chat at a time.
static LINKING: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// The user's own Claude Code folder.
pub(crate) fn main_dir() -> PathBuf {
    std::env::var_os("CLAUDE_CONFIG_DIR")
        .filter(|d| !d.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| mothr_core::home_dir().join(".claude"))
}

/// Where the user's own Claude Code keeps its state, MCP servers included.
fn main_state_file() -> PathBuf {
    match std::env::var_os("CLAUDE_CONFIG_DIR").filter(|d| !d.is_empty()) {
        Some(d) => PathBuf::from(d).join(".claude.json"),
        None => mothr_core::home_dir().join(".claude.json"),
    }
}

/// Run `cmd` (a `claude`) on the account in `dir`.
pub fn on_account(cmd: &mut Command, dir: &Path) {
    for key in LOGIN_ENV {
        cmd.env_remove(key);
    }
    cmd.env("CLAUDE_CONFIG_DIR", dir);
}

/// Make the account's folder and bring its links up to date.
pub fn prepare(dir: &Path) -> std::io::Result<()> {
    link_shared(&main_dir(), dir)
}

fn link_shared(main: &Path, dir: &Path) -> std::io::Result<()> {
    let _one = LINKING.lock().unwrap_or_else(|e| e.into_inner());
    private_dir(dir)?;
    for name in SHARED_ALWAYS {
        std::fs::create_dir_all(main.join(name))?;
    }
    for name in SHARED_ALWAYS.iter().chain(SHARED) {
        let (from, to) = (main.join(name), dir.join(name));
        if from.exists() {
            link(&from, &to).map_err(|e| std::io::Error::new(e.kind(), format!("couldn't share {} with the account: {e}", from.display())))?;
        }
    }
    Ok(())
}

/// Make `to` a link to `from`. Something else in its place is never deleted: it is kept beside
/// the link, unless it is the same file or an empty folder.
fn link(from: &Path, to: &Path) -> std::io::Result<()> {
    if let Ok(meta) = std::fs::symlink_metadata(to) {
        let same = matches!((from.canonicalize(), to.canonicalize()), (Ok(a), Ok(b)) if a == b);
        if same {
            return Ok(());
        }
        if is_link(&meta) {
            unlink(to)?;
        } else if meta.is_dir() {
            if std::fs::remove_dir(to).is_err() {
                set_aside(to)?;
            }
        } else if std::fs::read(from).ok() == std::fs::read(to).ok() {
            std::fs::remove_file(to)?;
        } else {
            set_aside(to)?;
        }
    }
    make_link(from, to)
}

fn set_aside(path: &Path) -> std::io::Result<()> {
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    let free = (1..).map(|n| path.with_file_name(format!("{name}.own-{n}"))).find(|p| std::fs::symlink_metadata(p).is_err());
    std::fs::rename(path, free.expect("some number is free"))
}

#[cfg(unix)]
fn is_link(meta: &std::fs::Metadata) -> bool {
    meta.file_type().is_symlink()
}

#[cfg(unix)]
fn unlink(path: &Path) -> std::io::Result<()> {
    std::fs::remove_file(path)
}

#[cfg(unix)]
fn make_link(from: &Path, to: &Path) -> std::io::Result<()> {
    std::os::unix::fs::symlink(from, to)
}

/// A symlink or a junction.
#[cfg(windows)]
fn is_link(meta: &std::fs::Metadata) -> bool {
    use std::os::windows::fs::MetadataExt as _;
    const REPARSE_POINT: u32 = 0x400;
    meta.file_attributes() & REPARSE_POINT != 0
}

#[cfg(windows)]
fn unlink(path: &Path) -> std::io::Result<()> {
    std::fs::remove_dir(path).or_else(|_| std::fs::remove_file(path))
}

/// Symlinks need a privilege on Windows that most users don't have; a junction (folders) and a
/// hard link (files, brought up to date by [`link`] before each chat) don't.
#[cfg(windows)]
fn make_link(from: &Path, to: &Path) -> std::io::Result<()> {
    use std::os::windows::fs::{symlink_dir, symlink_file};
    if !from.is_dir() {
        return symlink_file(from, to).or_else(|_| std::fs::hard_link(from, to)).or_else(|_| std::fs::copy(from, to).map(|_| ()));
    }
    symlink_dir(from, to).or_else(|_| {
        let out = no_window(Command::new("cmd").args(["/C", "mklink", "/J"]).arg(to).arg(from)).output()?;
        if out.status.success() { Ok(()) } else { Err(std::io::Error::other(String::from_utf8_lossy(&out.stderr).trim().to_string())) }
    })
}

/// A folder only the user can read: it holds a login.
fn private_dir(dir: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(dir)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))?;
    }
    Ok(())
}

/// The user's own MCP servers (for everything, and for `cwd` alone) as a config file for
/// `--mcp-config`. They are kept in the CLI's state file, which is per account, so an account
/// doesn't have them by itself. A file, because they can hold keys and arguments are public.
pub(crate) fn mcp_config(dir: &Path, cwd: &Path) -> Option<PathBuf> {
    let state: Value = serde_json::from_str(&std::fs::read_to_string(main_state_file()).ok()?).ok()?;
    let servers = mcp_servers(&state, cwd)?;
    let folder = dir.join("mothr-mcp");
    // One per folder: they can have different servers.
    let mut hash = DefaultHasher::new();
    cwd.hash(&mut hash);
    let path = folder.join(format!("{:016x}.json", hash.finish()));
    let written = private_dir(&folder).and_then(|()| write_private(&path, &json!({ "mcpServers": servers }).to_string()));
    match written {
        Ok(()) => Some(path),
        Err(e) => {
            tracing::warn!("couldn't hand the MCP servers to the account: {e}");
            None
        }
    }
}

/// Replace a file with one only the user can read.
fn write_private(path: &Path, text: &str) -> std::io::Result<()> {
    let tmp = path.with_extension("tmp");
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.mode(0o600);
    }
    options.open(&tmp)?.write_all(text.as_bytes())?;
    std::fs::rename(&tmp, path)
}

fn mcp_servers(state: &Value, cwd: &Path) -> Option<Map<String, Value>> {
    let mut servers = state["mcpServers"].as_object().cloned().unwrap_or_default();
    // The CLI writes the paths of its projects with forward slashes.
    let key = cwd.to_string_lossy().replace('\\', "/");
    if let Some(own) = state["projects"][&key]["mcpServers"].as_object() {
        servers.extend(own.clone());
    }
    (!servers.is_empty()).then_some(servers)
}

/// Who an account is signed in as.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Login {
    pub signed_in: bool,
    pub email: Option<String>,
    pub org: Option<String>,
    pub org_id: Option<String>,
    pub plan: Option<String>,
}

/// Ask Claude Code who the account in `dir` (None: the user's own) is signed in as. None when it
/// doesn't say. Blocking, up to a few seconds.
pub fn login(program: &Path, dir: Option<&Path>) -> Option<Login> {
    let mut cmd = Command::new(program);
    cmd.args(["auth", "status", "--json"]).current_dir(std::env::temp_dir());
    if let Some(d) = dir {
        on_account(&mut cmd, d);
    }
    parse_login(&output(&mut cmd, Duration::from_secs(20))?)
}

fn parse_login(text: &str) -> Option<Login> {
    let v: Value = serde_json::from_str(text.trim()).ok()?;
    let s = |k: &str| v[k].as_str().filter(|s| !s.is_empty()).map(str::to_string);
    let signed_in = v["loggedIn"].as_bool()?;
    let plan = mothr_usage::claude_plan_name(v["subscriptionType"].as_str(), v["planTier"].as_str());
    Some(Login { signed_in, email: s("email"), org: s("orgName"), org_id: s("orgId"), plan })
}

/// What `cmd` prints, or None when it can't start or takes longer than `limit`.
fn output(cmd: &mut Command, limit: Duration) -> Option<String> {
    no_window(cmd).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null());
    let mut child = cmd.spawn().ok()?;
    let mut out = child.stdout.take()?;
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut text = String::new();
        let _ = out.read_to_string(&mut text);
        let _ = tx.send(text);
    });
    let text = rx.recv_timeout(limit).ok();
    if text.is_none() {
        let _ = child.kill();
    }
    let _ = child.wait();
    text
}

/// A `claude auth login` waiting for the user.
pub struct SignIn {
    child: Arc<parking_lot::Mutex<Child>>,
    stdin: ChildStdin,
}

impl SignIn {
    /// Hand over the code the sign-in page showed.
    pub fn code(&mut self, code: &str) -> std::io::Result<()> {
        // One line, whatever was pasted.
        let code: String = code.split_whitespace().collect();
        writeln!(self.stdin, "{code}")?;
        self.stdin.flush()
    }

    pub fn cancel(&self) {
        let _ = self.child.lock().kill();
    }
}

/// Start signing the account in `dir` (None: the user's own) in to a Claude subscription. Claude
/// Code opens the browser; `on_url` gets the page to open elsewhere instead, which ends with a
/// code for [`SignIn::code`]. `on_done` is called when it is over, with who is signed in now or
/// what went wrong.
pub fn sign_in(
    program: &Path,
    dir: Option<PathBuf>,
    on_url: impl Fn(String) + Send + 'static,
    on_done: impl FnOnce(Result<Login, String>) + Send + 'static,
) -> anyhow::Result<SignIn> {
    let mut cmd = Command::new(program);
    cmd.args(["auth", "login", "--claudeai"]).current_dir(std::env::temp_dir());
    if let Some(d) = &dir {
        prepare(d)?;
        on_account(&mut cmd, d);
    }
    no_window(&mut cmd).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = cmd.spawn().map_err(|e| anyhow::anyhow!("Couldn't start Claude Code: {e}"))?;
    let stdin = child.stdin.take().expect("piped stdin");
    let (out, err) = (child.stdout.take().expect("piped stdout"), child.stderr.take().expect("piped stderr"));
    let child = Arc::new(parking_lot::Mutex::new(child));
    let (tx, rx) = std::sync::mpsc::channel::<String>();
    for stream in [Box::new(out) as Box<dyn Read + Send>, Box::new(err)] {
        let tx = tx.clone();
        std::thread::spawn(move || {
            for line in BufReader::new(stream).split(b'\n').map_while(Result::ok) {
                let _ = tx.send(String::from_utf8_lossy(&line).trim().to_string());
            }
        });
    }
    drop(tx);
    let (waiter, program) = (child.clone(), program.to_path_buf());
    std::thread::spawn(move || {
        let mut last = String::new();
        // The output ends when the CLI exits.
        for line in rx {
            if let Some(url) = sign_in_url(&line) {
                on_url(url);
            } else if !line.is_empty() {
                last = line;
            }
        }
        let ok = loop {
            match waiter.lock().try_wait() {
                Ok(Some(status)) => break status.success(),
                Ok(None) => {}
                Err(_) => break false,
            }
            std::thread::sleep(Duration::from_millis(40));
        };
        // It also exits cleanly when nobody signed in, so ask.
        let now = if ok { login(&program, dir.as_deref()).filter(|l| l.signed_in) } else { None };
        on_done(now.ok_or_else(|| sign_in_error(&last)));
    });
    Ok(SignIn { child, stdin })
}

fn sign_in_url(line: &str) -> Option<String> {
    let url = &line[line.find("https://")?..];
    let url = url.split_whitespace().next()?;
    url.contains("/oauth/").then(|| url.to_string())
}

/// What the CLI said last, without the prompt it is printed behind.
fn sign_in_error(last: &str) -> String {
    let text = last.rsplit_once("prompted >").map_or(last, |(_, t)| t).trim();
    let text = text.strip_prefix("Couldn't log in:").unwrap_or(text).trim();
    if text.is_empty() || text.starts_with("Opening browser") { "it was closed before it finished".into() } else { text.into() }
}

/// Sign the account in `dir` out and delete its folder. What it shares with the user's own is
/// only linked there, and stays. Blocking.
pub fn remove(program: Option<&Path>, dir: &Path) -> std::io::Result<()> {
    if !dir.exists() {
        return Ok(());
    }
    // On macOS the login is in the keychain, which only the CLI should touch.
    if let Some(p) = program {
        let mut cmd = Command::new(p);
        cmd.args(["auth", "logout"]).current_dir(std::env::temp_dir());
        on_account(&mut cmd, dir);
        let _ = output(&mut cmd, Duration::from_secs(20));
    }
    // The links first, so that nothing below ever walks into the user's folder.
    for e in std::fs::read_dir(dir)?.flatten() {
        if std::fs::symlink_metadata(e.path()).is_ok_and(|m| is_link(&m)) {
            unlink(&e.path())?;
        }
    }
    std::fs::remove_dir_all(dir)
}

/// Set `cmd` up for `account`, and say which file has the MCP servers to pass on.
pub(crate) fn start_on(cmd: &mut Command, account: &AccountRef, cwd: &Path) -> std::io::Result<Option<PathBuf>> {
    prepare(&account.dir)?;
    on_account(cmd, &account.dir);
    Ok(mcp_config(&account.dir, cwd))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(path: &Path, text: &str) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    #[test]
    fn an_account_shares_everything_but_the_login() {
        let tmp = tempfile::tempdir().unwrap();
        let (main, dir) = (tmp.path().join("main"), tmp.path().join("work"));
        write(&main.join("settings.json"), "{}");
        write(&main.join("skills/a/SKILL.md"), "a");
        write(&main.join(".credentials.json"), "mine");
        write(&main.join(".claude.json"), "{}");
        link_shared(&main, &dir).unwrap();
        assert_eq!(std::fs::read_to_string(dir.join("skills/a/SKILL.md")).unwrap(), "a");
        assert!(!dir.join(".credentials.json").exists() && !dir.join(".claude.json").exists());
        assert!(!dir.join("CLAUDE.md").exists(), "the user has none");
        // Both ways, for what exists and what comes later.
        write(&dir.join("projects/p/1.jsonl"), "chat");
        assert_eq!(std::fs::read_to_string(main.join("projects/p/1.jsonl")).unwrap(), "chat");
        write(&main.join("CLAUDE.md"), "be brief");
        link_shared(&main, &dir).unwrap();
        assert_eq!(std::fs::read_to_string(dir.join("CLAUDE.md")).unwrap(), "be brief");
    }

    #[test]
    fn what_the_account_had_of_its_own_is_kept_beside_the_link() {
        let tmp = tempfile::tempdir().unwrap();
        let (main, dir) = (tmp.path().join("main"), tmp.path().join("work"));
        write(&main.join("settings.json"), "shared");
        write(&dir.join("settings.json"), "own");
        std::fs::create_dir_all(dir.join("plugins")).unwrap();
        for _ in 0..2 {
            link_shared(&main, &dir).unwrap();
        }
        assert_eq!(std::fs::read_to_string(dir.join("settings.json")).unwrap(), "shared");
        assert_eq!(std::fs::read_to_string(dir.join("settings.json.own-1")).unwrap(), "own");
        assert!(!dir.join("settings.json.own-2").exists());
        assert!(!dir.join("plugins.own-1").exists(), "an empty folder is nothing to keep");
    }

    #[test]
    fn removing_an_account_leaves_the_shared_files() {
        let tmp = tempfile::tempdir().unwrap();
        let (main, dir) = (tmp.path().join("main"), tmp.path().join("work"));
        write(&main.join("projects/p/1.jsonl"), "chat");
        write(&main.join("settings.json"), "{}");
        link_shared(&main, &dir).unwrap();
        write(&dir.join(".credentials.json"), "login");
        remove(None, &dir).unwrap();
        assert!(!dir.exists());
        assert!(main.join("projects/p/1.jsonl").exists() && main.join("settings.json").exists());
        remove(None, &dir).unwrap();
    }

    #[test]
    fn mcp_servers_of_the_user_and_of_the_folder_are_passed_on() {
        let state = json!({
            "mcpServers": {"a": {"command": "a"}, "b": {"command": "b"}},
            "projects": {"/work": {"mcpServers": {"b": {"command": "mine"}, "c": {"command": "c"}}}},
        });
        let work = mcp_servers(&state, Path::new("/work")).unwrap();
        assert_eq!(work.keys().collect::<Vec<_>>(), ["a", "b", "c"]);
        assert_eq!(work["b"]["command"], "mine");
        assert_eq!(mcp_servers(&state, Path::new("/other")).unwrap().len(), 2);
        assert!(mcp_servers(&json!({}), Path::new("/work")).is_none());
    }

    #[test]
    fn the_login_is_read_from_auth_status() {
        let l = parse_login(r#"{"loggedIn": true, "email": "me@x.com", "orgId": "o1", "orgName": "X", "subscriptionType": "max", "planTier": "max_5x"}"#).unwrap();
        assert_eq!((l.signed_in, l.email.as_deref(), l.org_id.as_deref(), l.plan.as_deref()), (true, Some("me@x.com"), Some("o1"), Some("Max 5x")));
        assert_eq!(parse_login(r#"{"loggedIn": false, "authMethod": "none"}"#), Some(Login::default()));
        // An older CLI prints something else.
        assert_eq!(parse_login("error: unknown command 'auth'"), None);
        assert_eq!(parse_login(r#"{"type": "control_response"}"#), None);
    }

    #[test]
    fn the_sign_in_page_and_errors_are_found_in_the_output() {
        assert_eq!(sign_in_url("https://claude.ai/oauth/authorize?code=true&x=1").as_deref(), Some("https://claude.ai/oauth/authorize?code=true&x=1"));
        assert_eq!(sign_in_url("Opening browser to sign in…"), None);
        assert_eq!(sign_in_url("see https://example.com/help"), None);
        assert_eq!(sign_in_error("Paste code here if prompted > Couldn't log in: That code wasn't accepted."), "That code wasn't accepted.");
        assert_eq!(sign_in_error("Paste code here if prompted >"), "it was closed before it finished");
    }
}
