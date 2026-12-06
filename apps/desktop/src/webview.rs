//! Web pages in a window of their own: Mothr's artifacts that are web pages today, and Design's
//! Storybook and other sites later.
//!
//! GPUI has no web view, and the platforms' web views (WebKitGTK, WebView2, WKWebView) can't be
//! embedded in a GPUI window the same way everywhere, so the page opens in `mothr-webview`, a
//! small helper next to the app that shows one page in a window of its own. Its profile lives
//! in `<data>/webview`, so sign-ins survive. Without the helper, the page opens in the system
//! browser.

use gpui_kit::*;
use std::path::{Path, PathBuf};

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

/// Where the helper keeps cookies and storage.
pub fn profile_dir() -> PathBuf {
    mothr_core::data_dir().join("webview")
}

/// Open a web address (or a `file://` address) in the helper's window, or the system browser.
pub fn open_url(url: &str, title: &str, cx: &mut App) {
    if let Some(helper) = helper() {
        let mut cmd = std::process::Command::new(helper);
        mothr_core::process::no_window(&mut cmd);
        cmd.arg("--url").arg(url).arg("--title").arg(title).arg("--profile").arg(profile_dir());
        if cmd.spawn().is_ok() {
            return;
        }
    }
    cx.open_url(url);
}

/// Open a local page.
pub fn open_file(path: &Path, cx: &mut App) {
    let title = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    open_url(&format!("file://{}", path.display()), &title, cx);
}
