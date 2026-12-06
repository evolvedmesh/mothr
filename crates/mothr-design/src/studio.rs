//! The design studio's live views: a Storybook dev server for a design (or for the repo's own
//! Storybook) and, with no Node installed, a small preview server that reloads when the design
//! changes. Both listen on a free loopback port and stop when dropped.
//!
//! One Storybook install is shared by every design: `<runtime>/node_modules`. Each design's
//! generated project sits in a folder under `<runtime>`, so Node finds Storybook by walking up.

use crate::export::{find_js_runtime, JsRuntimeKind, STORYBOOK_VERSION};
use std::io::{BufRead, Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// How far a live view is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StudioState {
    /// Getting ready; says what it is doing.
    Starting(String),
    /// Serving at this address.
    Running(String),
    /// It can't run here; says why and what to do.
    Unavailable(String),
}

/// A live view that runs for as long as this value lives.
pub trait LiveView {
    fn state(&self) -> StudioState;
}

/// The folder a design's generated Storybook project lives in, under the shared `runtime` folder.
pub fn project_dir(runtime: &Path, design: &Path) -> PathBuf {
    // FNV-1a over the design's path: stable across runs, so a restart reuses the folder.
    let mut h: u64 = 0xcbf29ce484222325;
    for b in design.to_string_lossy().bytes() {
        h = (h ^ u64::from(b)).wrapping_mul(0x100000001b3);
    }
    let name = design.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let name: String = name.chars().filter(|c| c.is_ascii_alphanumeric() || *c == '-').take(24).collect();
    runtime.join(format!("{name}-{:08x}", h as u32))
}

/// Whether a repo has a Storybook of its own.
pub fn has_project_storybook(project: &Path) -> bool {
    project.join(".storybook").is_dir()
}

/// A command that doesn't open a console window on Windows (Mothr is a GUI app there).
fn command(program: &Path) -> Command {
    #[allow(unused_mut)]
    let mut cmd = Command::new(program);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt as _;
        cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt as _;
        // Its own process group, so stopping it stops what it started too.
        cmd.process_group(0);
    }
    cmd
}

/// Look for `name` on `PATH` and in the places a GUI app's `PATH` leaves out.
fn find_program(name: &str) -> Option<PathBuf> {
    let exts: &[&str] = if cfg!(windows) { &[".exe", ".cmd"] } else { &[""] };
    let home = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")).map(PathBuf::from);
    let mut dirs: Vec<PathBuf> = std::env::var_os("PATH").map(|p| std::env::split_paths(&p).collect()).unwrap_or_default();
    if cfg!(unix) {
        dirs.extend(["/usr/local/bin", "/opt/homebrew/bin", "/usr/bin"].map(PathBuf::from));
        if let Some(h) = &home {
            dirs.extend([".bun/bin", ".volta/bin", ".local/bin", ".cargo/bin"].map(|d| h.join(d)));
        }
    }
    dirs.iter().flat_map(|d| exts.iter().map(move |e| d.join(format!("{name}{e}")))).find(|p| p.is_file())
}

/// A free port on the loopback address (free when asked; another program could take it before
/// the server does, which shows up as the server not starting).
fn free_port() -> Option<u16> {
    TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).ok()?.local_addr().ok().map(|a| a.port())
}

fn listening(port: u16) -> bool {
    TcpStream::connect_timeout(&SocketAddr::from((Ipv4Addr::LOCALHOST, port)), Duration::from_millis(300)).is_ok()
}

/// Stop `child` and what it started.
fn kill_tree(child: &mut Child) {
    #[cfg(unix)]
    {
        let _ = command(Path::new("kill")).args(["-TERM", "--", &format!("-{}", child.id())]).stdout(Stdio::null()).stderr(Stdio::null()).status();
    }
    #[cfg(windows)]
    {
        let _ = command(Path::new("taskkill")).args(["/PID", &child.id().to_string(), "/T", "/F"]).stdout(Stdio::null()).stderr(Stdio::null()).status();
    }
    let _ = child.kill();
    let _ = child.wait();
}

fn tail(text: &str, lines: usize) -> String {
    let all: Vec<&str> = text.lines().filter(|l| !l.trim().is_empty()).collect();
    all[all.len().saturating_sub(lines)..].join("\n")
}

const NO_NODE: &str = "Storybook needs Node.js (or Bun). Install one and open this again. Meanwhile the preview below shows the design.";

/// A running Storybook dev server.
pub struct Storybook {
    state: Arc<Mutex<StudioState>>,
    child: Arc<Mutex<Option<Child>>>,
    stop: Arc<AtomicBool>,
}

impl LiveView for Storybook {
    fn state(&self) -> StudioState {
        self.state.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }
}

impl Storybook {
    /// Start Storybook for the generated project in `project` (see `export_storybook`), installing
    /// Storybook into `runtime` first when it isn't there. Returns at once; `changed` is called
    /// whenever the state does.
    pub fn for_design(runtime: PathBuf, project: PathBuf, changed: impl Fn() + Send + 'static) -> Self {
        Self::spawn(changed, move |run| run.design(&runtime, &project))
    }

    /// Start the Storybook a repo has of its own (its `storybook` script), in `repo`.
    pub fn for_repo(repo: PathBuf, changed: impl Fn() + Send + 'static) -> Self {
        Self::spawn(changed, move |run| run.repo(&repo))
    }

    fn spawn(changed: impl Fn() + Send + 'static, work: impl FnOnce(&Run) + Send + 'static) -> Self {
        let this = Self { state: Arc::new(Mutex::new(StudioState::Starting("Starting".into()))), child: Arc::new(Mutex::new(None)), stop: Arc::new(AtomicBool::new(false)) };
        let run = Run { state: this.state.clone(), child: this.child.clone(), stop: this.stop.clone(), changed: Box::new(changed) };
        std::thread::Builder::new().name("storybook".into()).spawn(move || work(&run)).ok();
        this
    }

    pub fn stop(&self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(mut child) = self.child.lock().unwrap_or_else(|e| e.into_inner()).take() {
            kill_tree(&mut child);
        }
    }
}

impl Drop for Storybook {
    fn drop(&mut self) {
        self.stop();
    }
}

/// What the Storybook thread works with.
struct Run {
    state: Arc<Mutex<StudioState>>,
    child: Arc<Mutex<Option<Child>>>,
    stop: Arc<AtomicBool>,
    changed: Box<dyn Fn() + Send>,
}

impl Run {
    fn set(&self, s: StudioState) {
        *self.state.lock().unwrap_or_else(|e| e.into_inner()) = s;
        (self.changed)();
    }

    fn stopped(&self) -> bool {
        self.stop.load(Ordering::SeqCst)
    }

    fn design(&self, runtime: &Path, project: &Path) {
        let node = find_program("node");
        let js = find_js_runtime();
        if node.is_none() && js.is_none() {
            return self.set(StudioState::Unavailable(NO_NODE.into()));
        }
        let bin = match self.install(runtime, js.as_ref()) {
            Ok(b) => b,
            Err(e) => return self.set(StudioState::Unavailable(e)),
        };
        if self.stopped() {
            return;
        }
        let Some(port) = free_port() else { return self.set(StudioState::Unavailable("No free port for Storybook.".into())) };
        // Bun runs it when there is no Node.
        let mut cmd = match &node {
            Some(node) => {
                let mut c = command(node);
                c.arg(&bin);
                c
            }
            None => {
                let mut c = command(&js.as_ref().map(|j| j.program.clone()).unwrap_or_default());
                c.arg("--bun").arg(&bin);
                c
            }
        };
        cmd.args(["dev", "-p", &port.to_string(), "--host", "127.0.0.1", "--no-open", "--ci"]).current_dir(project);
        self.serve(cmd, port);
    }

    fn repo(&self, repo: &Path) {
        let Some(js) = find_js_runtime() else { return self.set(StudioState::Unavailable(NO_NODE.into())) };
        if !repo.join("node_modules").is_dir() {
            return self.set(StudioState::Unavailable("Install this project's packages first (npm install, or bun install), then open its Storybook again.".into()));
        }
        let Some(port) = free_port() else { return self.set(StudioState::Unavailable("No free port for Storybook.".into())) };
        let mut cmd = command(&js.program);
        match js.kind {
            JsRuntimeKind::Bun => cmd.args(["run", "storybook"]),
            JsRuntimeKind::Npm => cmd.args(["run", "storybook", "--"]),
        };
        cmd.args(["-p", &port.to_string(), "--no-open", "--ci"]).current_dir(repo);
        self.serve(cmd, port);
    }

    /// Make sure Storybook is installed under `runtime`; returns the script that runs it.
    fn install(&self, runtime: &Path, js: Option<&crate::export::JsRuntime>) -> Result<PathBuf, String> {
        let entry = || -> Option<PathBuf> {
            let pkg = runtime.join("node_modules/storybook");
            let json: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(pkg.join("package.json")).ok()?).ok()?;
            let bin = match &json["bin"] {
                serde_json::Value::String(s) => s.clone(),
                v => v["storybook"].as_str()?.to_string(),
            };
            Some(pkg.join(bin))
        };
        if let Some(e) = entry().filter(|e| e.is_file()) {
            return Ok(e);
        }
        let js = js.ok_or("Installing Storybook needs npm or Bun.")?;
        self.set(StudioState::Starting("Installing Storybook (first time only, about a minute)".into()));
        std::fs::create_dir_all(runtime).map_err(|e| format!("Couldn't create {}: {e}", runtime.display()))?;
        let pkg = serde_json::json!({
            "name": "mothr-design-studio", "private": true, "version": "0.0.0", "type": "module",
            "devDependencies": { "storybook": STORYBOOK_VERSION, "@storybook/html-vite": STORYBOOK_VERSION, "vite": "^7.0.0" }
        });
        std::fs::write(runtime.join("package.json"), pkg.to_string()).map_err(|e| e.to_string())?;
        let out = command(&js.program)
            .arg("install")
            .current_dir(runtime)
            .env("CI", "1")
            .env("STORYBOOK_DISABLE_TELEMETRY", "1")
            .output()
            .map_err(|e| format!("Couldn't run {}: {e}", js.program.display()))?;
        if !out.status.success() {
            return Err(format!("Installing Storybook failed (offline?):\n{}", tail(&String::from_utf8_lossy(&out.stderr), 6)));
        }
        entry().filter(|e| e.is_file()).ok_or_else(|| "Storybook installed, but its start script is missing.".into())
    }

    /// Run `cmd` until it listens on `port`, then keep it until stopped.
    fn serve(&self, mut cmd: Command, port: u16) {
        self.set(StudioState::Starting("Starting Storybook".into()));
        cmd.env("STORYBOOK_DISABLE_TELEMETRY", "1").env("CI", "1").stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::piped());
        let mut child = match cmd.spawn() {
            Ok(c) => c,
            Err(e) => return self.set(StudioState::Unavailable(format!("Couldn't start Storybook: {e}"))),
        };
        // Keep the last of its error output, to say why it stopped.
        let errors = Arc::new(Mutex::new(String::new()));
        if let Some(stderr) = child.stderr.take() {
            let errors = errors.clone();
            std::thread::spawn(move || {
                for line in std::io::BufReader::new(stderr).lines().map_while(Result::ok) {
                    let mut e = errors.lock().unwrap_or_else(|e| e.into_inner());
                    e.push_str(&line);
                    e.push('\n');
                    if e.len() > 4000 {
                        let cut = e.len() - 4000;
                        e.drain(..cut);
                    }
                }
            });
        }
        *self.child.lock().unwrap_or_else(|e| e.into_inner()) = Some(child);
        let started = Instant::now();
        let mut up = false;
        loop {
            if self.stopped() {
                return;
            }
            let exited = {
                let mut guard = self.child.lock().unwrap_or_else(|e| e.into_inner());
                match guard.as_mut() {
                    Some(c) => c.try_wait().ok().flatten().is_some(),
                    None => return,
                }
            };
            if exited {
                let why = tail(&errors.lock().unwrap_or_else(|e| e.into_inner()), 6);
                return self.set(StudioState::Unavailable(format!("Storybook stopped.{}{}", if why.is_empty() { "" } else { "\n" }, why)));
            }
            if !up && listening(port) {
                up = true;
                self.set(StudioState::Running(format!("http://127.0.0.1:{port}/")));
            }
            if !up && started.elapsed() > Duration::from_secs(120) {
                return self.set(StudioState::Unavailable("Storybook didn't start in two minutes.".into()));
            }
            std::thread::sleep(Duration::from_millis(250));
        }
    }
}

/// The design as one page, served from memory at a loopback address; the page reloads itself
/// when [`Preview::set`] gives it a new version. For when Node isn't there.
pub struct Preview {
    url: String,
    page: Arc<Mutex<String>>,
    version: Arc<AtomicU64>,
    stop: Arc<AtomicBool>,
}

/// Added before `</body>`: polls the version and reloads when it changes.
const RELOAD: &str = "<script>(function(){var v=null;setInterval(function(){fetch('/__version').then(function(r){return r.text()}).then(function(t){if(v===null)v=t;else if(t!==v)location.reload()}).catch(function(){})},700)})()</script>";

impl Preview {
    pub fn start(html: String) -> std::io::Result<Self> {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
        listener.set_nonblocking(true)?;
        let url = format!("http://127.0.0.1:{}/", listener.local_addr()?.port());
        let this = Self { url, page: Arc::new(Mutex::new(html)), version: Arc::new(AtomicU64::new(1)), stop: Arc::new(AtomicBool::new(false)) };
        let (page, version, stop) = (this.page.clone(), this.version.clone(), this.stop.clone());
        std::thread::Builder::new().name("design-preview".into()).spawn(move || {
            while !stop.load(Ordering::SeqCst) {
                match listener.accept() {
                    Ok((stream, _)) => {
                        let (page, version) = (page.clone(), version.clone());
                        std::thread::spawn(move || {
                            let _ = answer(stream, &page, &version);
                        });
                    }
                    Err(_) => std::thread::sleep(Duration::from_millis(40)),
                }
            }
        })?;
        Ok(this)
    }

    pub fn url(&self) -> &str {
        &self.url
    }

    /// Show a newer version of the page.
    pub fn set(&self, html: String) {
        *self.page.lock().unwrap_or_else(|e| e.into_inner()) = html;
        self.version.fetch_add(1, Ordering::SeqCst);
    }
}

impl LiveView for Preview {
    fn state(&self) -> StudioState {
        StudioState::Running(self.url.clone())
    }
}

impl Drop for Preview {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
    }
}

fn answer(mut stream: TcpStream, page: &Mutex<String>, version: &AtomicU64) -> std::io::Result<()> {
    stream.set_nonblocking(false)?;
    stream.set_read_timeout(Some(Duration::from_secs(2)))?;
    // The whole request head: closing with part of it unread would reset the connection.
    let mut buf = [0u8; 4096];
    let mut n = 0;
    while n < buf.len() && !buf[..n].windows(4).any(|w| w == b"\r\n\r\n") {
        match stream.read(&mut buf[n..])? {
            0 => break,
            k => n += k,
        }
    }
    let head = String::from_utf8_lossy(&buf[..n]);
    let path = head.lines().next().and_then(|l| l.split_whitespace().nth(1)).unwrap_or("/");
    let (status, ctype, body) = match path.split('?').next().unwrap_or("/") {
        "/" | "/index.html" => {
            let html = page.lock().unwrap_or_else(|e| e.into_inner()).clone();
            let html = match html.rfind("</body>") {
                Some(i) => format!("{}{RELOAD}{}", &html[..i], &html[i..]),
                None => format!("{html}{RELOAD}"),
            };
            ("200 OK", "text/html; charset=utf-8", html)
        }
        "/__version" => ("200 OK", "text/plain", version.load(Ordering::SeqCst).to_string()),
        _ => ("404 Not Found", "text/plain", "Not found".into()),
    };
    write!(stream, "HTTP/1.1 {status}\r\nContent-Type: {ctype}\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n{body}", body.len())?;
    stream.flush()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn get(url: &str, path: &str) -> String {
        let addr = url.trim_start_matches("http://").trim_end_matches('/');
        let mut s = TcpStream::connect(addr).unwrap();
        // Sent in pieces, as a slow client would.
        s.write_all(format!("GET {path} HTTP/1.1\r\n").as_bytes()).unwrap();
        s.flush().unwrap();
        std::thread::sleep(Duration::from_millis(5));
        s.write_all(b"Host: x\r\n\r\n").unwrap();
        let mut out = String::new();
        s.read_to_string(&mut out).unwrap();
        out
    }

    #[test]
    fn the_preview_serves_the_page_and_bumps_its_version() {
        let p = Preview::start("<html><body>One</body></html>".into()).unwrap();
        let first = get(p.url(), "/");
        assert!(first.contains("One") && first.contains("__version"), "{first}");
        let v1 = get(p.url(), "/__version");
        p.set("<html><body>Two</body></html>".into());
        assert!(get(p.url(), "/").contains("Two"));
        assert_ne!(v1.rsplit("\r\n\r\n").next(), get(p.url(), "/__version").rsplit("\r\n\r\n").next());
        assert!(get(p.url(), "/nope").starts_with("HTTP/1.1 404"));
        assert!(matches!(p.state(), StudioState::Running(_)));
    }

    #[test]
    fn project_folders_are_stable_and_distinct() {
        let r = Path::new("/data/design-studio");
        let a = project_dir(r, Path::new("/home/me/shop"));
        assert_eq!(a, project_dir(r, Path::new("/home/me/shop")));
        assert_ne!(a, project_dir(r, Path::new("/home/other/shop")));
        assert!(a.starts_with(r) && a.to_string_lossy().contains("shop-"));
    }

    #[test]
    fn ports_are_free_and_nothing_listens_on_them() {
        let port = free_port().unwrap();
        assert!(!listening(port));
        let held = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        assert!(listening(held.local_addr().unwrap().port()));
    }

    #[test]
    fn a_repo_with_a_storybook_folder_has_one() {
        let dir = std::env::temp_dir().join(format!("mothr-sb-has-{}", std::process::id()));
        std::fs::create_dir_all(dir.join(".storybook")).unwrap();
        assert!(has_project_storybook(&dir));
        assert!(!has_project_storybook(&dir.join("nope")));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
