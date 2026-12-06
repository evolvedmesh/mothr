//! Web pages in a window of their own: artifacts that are web pages, claude.ai designs and
//! artifacts, and Design mode's Storybook and live preview.
//!
//! GPUI has no web view, and the platforms' web views (WebKitGTK, WebView2, WKWebView) can't be
//! embedded in a GPUI window the same way everywhere: wry's child web view needs an X11, Win32
//! or AppKit parent, while GPUI runs on Wayland by default on Linux, where wry has none (it only
//! has GTK windows). A web view inside the main process would also make WebKitGTK a hard
//! dependency of the app. So the page opens in `mothr-webview`, a small helper next to the app
//! that shows one page in a window of its own, and Mothr drives it over stdin and stdout
//! (navigate, reload, focus; it reports the address and title it is on). The window is titled,
//! sized and, where the platform lets an app place windows (X11, Windows, macOS), put right
//! beside Mothr's. Its profile lives in `<data>/webview`, so sign-ins survive. Without the
//! helper, the page opens in the system browser.

use gpui_kit::{App, Bounds, Global, Pixels, Window};
use std::io::{BufRead, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Stdio};
use std::sync::{Arc, Mutex};

/// The helper next to this executable (or named by `MOTHR_WEBVIEW`).
fn helper() -> Option<PathBuf> {
    if let Some(p) = std::env::var_os("MOTHR_WEBVIEW").map(PathBuf::from).filter(|p| p.is_file()) {
        return Some(p);
    }
    let exe = std::env::current_exe().ok()?;
    let name = if cfg!(windows) { "mothr-webview.exe" } else { "mothr-webview" };
    let near = exe.parent()?.join(name);
    near.is_file().then_some(near)
}

/// Whether pages can open inside Mothr's own window (otherwise they open in the browser).
pub fn available() -> bool {
    helper().is_some()
}

/// Where the helper keeps cookies and storage.
pub fn profile_dir() -> PathBuf {
    mothr_core::data_dir().join("webview")
}

/// Where a window goes, in logical pixels.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Place {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl Place {
    fn arg(self) -> String {
        format!("{},{},{},{}", self.x, self.y, self.w, self.h)
    }
}

/// A window beside `mothr`'s (its bounds on `screen`): to its right when there is room for a
/// usable one, else over its right part.
pub fn beside(mothr: Place, screen: Place) -> Option<Place> {
    if mothr.w <= 0.0 || screen.w <= 0.0 {
        return None;
    }
    let room = screen.x + screen.w - (mothr.x + mothr.w);
    let wanted = (mothr.w * 0.6).clamp(640.0, 1100.0);
    Some(if room >= 640.0 {
        Place { x: mothr.x + mothr.w, y: mothr.y, w: wanted.min(room), h: mothr.h }
    } else {
        Place { x: (mothr.x + mothr.w - wanted).max(screen.x), y: mothr.y, w: wanted, h: mothr.h }
    })
}

/// Whether the platform lets an app say where its window goes. Wayland doesn't: its compositor
/// places windows, and GPUI reports no position there.
fn positions_known() -> bool {
    !cfg!(target_os = "linux") || std::env::var_os("WAYLAND_DISPLAY").is_none()
}

/// What the helper reported about the page it is on.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct Seen {
    /// The address of the last page that finished loading.
    pub url: Option<String>,
    pub title: Option<String>,
    /// Whether the profile is signed in to claude.ai, as the last claude.ai page reported.
    pub signed_in: Option<bool>,
    /// The window was closed.
    pub closed: bool,
    /// How many pages have loaded (changes whenever one does).
    pub loads: u64,
}

/// One helper window.
pub struct Web {
    child: Child,
    stdin: ChildStdin,
    seen: Arc<Mutex<Seen>>,
}

impl Web {
    fn open(url: &str, title: &str, place: Option<Place>) -> Option<Self> {
        let mut cmd = std::process::Command::new(helper()?);
        mothr_core::process::no_window(&mut cmd);
        cmd.arg("--url").arg(url).arg("--title").arg(title).arg("--profile").arg(profile_dir());
        if let Some(p) = place {
            cmd.arg("--bounds").arg(p.arg());
        }
        let mut child = cmd.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().ok()?;
        let stdin = child.stdin.take()?;
        let stdout = child.stdout.take()?;
        let seen = Arc::new(Mutex::new(Seen::default()));
        let state = seen.clone();
        std::thread::spawn(move || {
            for line in std::io::BufReader::new(stdout).lines().map_while(Result::ok) {
                let mut s = state.lock().unwrap_or_else(|e| e.into_inner());
                match line.split_once(' ') {
                    Some(("url", u)) => {
                        s.url = Some(u.to_string());
                        s.loads += 1;
                    }
                    Some(("title", t)) => s.title = Some(t.to_string()),
                    Some(("auth", v)) => s.signed_in = Some(v == "in"),
                    _ if line == "closed" => s.closed = true,
                    _ => {}
                }
            }
            state.lock().unwrap_or_else(|e| e.into_inner()).closed = true;
        });
        Some(Self { child, stdin, seen })
    }

    fn send(&mut self, line: &str) {
        let _ = writeln!(self.stdin, "{line}").and_then(|_| self.stdin.flush());
    }

    fn alive(&mut self) -> bool {
        !self.seen().closed && self.child.try_wait().ok().flatten().is_none()
    }

    fn seen(&self) -> Seen {
        self.seen.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }
}

impl Drop for Web {
    fn drop(&mut self) {
        self.send("close");
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// The helper windows that are open, by what they show (a design's folder, or "claude" for the
/// artifacts of ordinary chats).
#[derive(Default)]
struct Windows(std::collections::HashMap<String, Web>);

impl Global for Windows {}

/// Put `url` in the window called `key`: open it, or point the open one at it and bring it
/// forward. Without the helper the system browser opens it. Returns whether it opened inside
/// Mothr's own window.
pub fn show(cx: &mut App, key: &str, url: &str, title: &str, place: Option<Place>) -> bool {
    let windows = cx.default_global::<Windows>();
    if let Some(w) = windows.0.get_mut(key)
        && w.alive()
    {
        w.send(&format!("title {title}"));
        w.send(&format!("navigate {url}"));
        w.send("focus");
        return true;
    }
    windows.0.remove(key);
    match Web::open(url, title, place) {
        Some(w) => {
            windows.0.insert(key.to_string(), w);
            true
        }
        None => {
            cx.open_url(url);
            false
        }
    }
}

/// Reload the page in window `key`.
pub fn reload(cx: &mut App, key: &str) {
    if let Some(w) = cx.default_global::<Windows>().0.get_mut(key) {
        w.send("reload");
    }
}

/// Close window `key`.
pub fn close(cx: &mut App, key: &str) {
    cx.default_global::<Windows>().0.remove(key);
}

/// What window `key` last reported, if it is open.
pub fn seen(cx: &mut App, key: &str) -> Option<Seen> {
    let w = cx.default_global::<Windows>().0.get_mut(key)?;
    w.alive().then(|| w.seen())
}

/// Open a web address (or a `file://` address) in a window of its own, or the system browser.
pub fn open_url(url: &str, title: &str, cx: &mut App) {
    show(cx, &format!("page:{url}"), url, title, None);
}

/// Open a local page.
pub fn open_file(path: &Path, cx: &mut App) {
    let title = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    open_url(&format!("file://{}", path.display()), &title, cx);
}

/// Where a helper window goes next to `window`, where the platform lets us say.
pub fn place_for(window: &Window, cx: &App) -> Option<Place> {
    if !positions_known() {
        return None;
    }
    let to_place = |b: Bounds<Pixels>| Place { x: f32::from(b.origin.x), y: f32::from(b.origin.y), w: f32::from(b.size.width), h: f32::from(b.size.height) };
    let mothr = to_place(window.bounds());
    let screen = window.display(cx).map(|d| to_place(d.bounds()))?;
    beside(mothr, screen)
}

/// Whether this is the sign-in page of claude.ai.
pub fn is_claude_sign_in(url: &str) -> bool {
    url.strip_prefix("https://claude.ai/").is_some_and(|p| p.starts_with("login") || p.starts_with("logout") || p.starts_with("magic-link"))
}

/// Whether the window is on a claude.ai page that wants a sign-in: its sign-in page, or any other
/// page of the site once the page itself reported that the profile is signed out (a signed-out
/// visit to an artifact stays at the artifact's address and draws the prompt in the page).
pub fn needs_claude_sign_in(seen: &Seen) -> bool {
    let Some(url) = seen.url.as_deref() else { return false };
    is_claude_sign_in(url) || (url.starts_with("https://claude.ai/") && seen.signed_in == Some(false))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_window_goes_to_the_right_when_there_is_room() {
        let screen = Place { x: 0.0, y: 0.0, w: 3000.0, h: 1200.0 };
        let mothr = Place { x: 100.0, y: 50.0, w: 1200.0, h: 800.0 };
        let w = beside(mothr, screen).unwrap();
        assert_eq!((w.x, w.y, w.h), (1300.0, 50.0, 800.0));
        assert!(w.x + w.w <= screen.w);
    }

    #[test]
    fn a_tight_screen_overlaps_the_right_part() {
        let screen = Place { x: 0.0, y: 0.0, w: 1440.0, h: 900.0 };
        let mothr = Place { x: 0.0, y: 24.0, w: 1440.0, h: 860.0 };
        let w = beside(mothr, screen).unwrap();
        assert!(w.x > 0.0 && w.x + w.w <= 1440.0 + 0.5);
    }

    #[test]
    fn claude_sign_in_pages_are_recognised() {
        assert!(is_claude_sign_in("https://claude.ai/login?returnTo=%2Fartifact%2Fx"));
        assert!(!is_claude_sign_in("https://claude.ai/artifact/x"));
        assert!(!is_claude_sign_in("https://example.com/login"));
    }

    #[test]
    fn a_signed_out_artifact_page_needs_a_sign_in() {
        let page = |url: &str, signed_in| Seen { url: Some(url.into()), signed_in, ..Seen::default() };
        let artifact = "https://claude.ai/artifact/x";
        assert!(needs_claude_sign_in(&page(artifact, Some(false))));
        assert!(!needs_claude_sign_in(&page(artifact, Some(true))));
        assert!(!needs_claude_sign_in(&page(artifact, None)));
        assert!(needs_claude_sign_in(&page("https://claude.ai/login", None)));
        // Another site never asks for Claude's sign-in, whatever was reported before.
        assert!(!needs_claude_sign_in(&page("http://127.0.0.1:6006/", Some(false))));
        assert!(!needs_claude_sign_in(&Seen::default()));
    }
}
