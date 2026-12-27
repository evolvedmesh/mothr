//! Seeing and controlling another computer's screen, all in Mothr.
//!
//! The computer being viewed (the host) captures its screen, encodes it as H.264 for real-time
//! screen content and sends it over QUIC; the computer viewing decodes it into a window and sends
//! its mouse and keyboard back. The same approach as game-streaming hosts (hardware-friendly
//! codec, no B-frames, nothing queued: a slow link drops pictures, it doesn't fall behind), with
//! no other program to install. Trust comes from Mothr's own link between the two hubs: the
//! viewer's desktop asks the host's hub for a stream (`POST /api/screen/session`) and gets a
//! one-time token and the stream's certificate fingerprint back.
//!
//! - [`host::Host`] (in the hub): the sharing setting, the status, a stream process for each
//!   viewer.
//! - [`serve`] (`mothr --screen-serve`, feature `capture`): one stream, host side: [`capture`],
//!   [`codec`] (on the GPU through [`media`] when it can), [`inject`], over [`net`] speaking
//!   [`proto`].
//! - [`view`] (`mothr --screen-view`, feature `viewer`): the viewer window: [`panel`] is its control panel, [`grab`] takes the
//!   system's shortcuts, [`hold`] says when to give them back.
//! - [`display`]: a virtual display at the viewer's size, where the compositor can make one.
//!
//! The stream runs in the desktop app's binary, not the hub's: capturing links the system's
//! screen libraries (PipeWire, libgbm, xkbcommon on Linux), and a hub may run on a server
//! without them (`install.sh --hub`). The hub only finds the app next to itself ([`app_binary`]).

pub mod capture;
#[cfg(feature = "stream")]
pub mod codec;
pub mod display;
#[cfg(feature = "stream")]
pub mod flight;
pub mod host;
#[cfg(feature = "viewer")]
pub mod grab;
#[cfg(feature = "viewer")]
pub mod hold;
#[cfg(feature = "capture")]
pub mod inject;
pub mod keys;
#[cfg(feature = "stream")]
pub mod media;
#[cfg(feature = "stream")]
pub mod net;
#[cfg(feature = "viewer")]
pub mod panel;
#[cfg(all(target_os = "linux", feature = "capture"))]
pub mod portal;
pub mod proto;
#[cfg(feature = "viewer")]
pub mod render;
#[cfg(feature = "capture")]
pub mod serve;
#[cfg(feature = "viewer")]
pub mod view;
#[cfg(all(target_os = "linux", feature = "capture"))]
pub mod wlkeys;
#[cfg(target_os = "linux")]
pub mod wlr;
#[cfg(feature = "stream")]
pub mod yuv;

/// The app's argument that runs one stream ([`serve::main`]).
pub const SERVE_ARG: &str = "--screen-serve";
/// The app's argument that asks the desktop portal once (`portal::prepare_main`).
pub const PREPARE_ARG: &str = "--screen-prepare";
/// The app's argument that opens the viewer ([`view::main`]).
pub const VIEW_ARG: &str = "--screen-view";

pub use capture::Backend;
pub use host::Host;

use std::path::{Path, PathBuf};

/// Where the hub keeps what screen sharing needs (the portal's token, the streams' log).
pub fn screen_dir() -> PathBuf {
    mothr_core::data_dir().join("screen")
}

/// The desktop app, which runs streams: `MOTHR_APP`, else next to the running program (the
/// installs and `target/<profile>` while developing). `None` for a hub installed on its own.
pub fn app_binary() -> Option<PathBuf> {
    if let Some(p) = std::env::var_os("MOTHR_APP").filter(|p| !p.is_empty()) {
        return Some(PathBuf::from(p));
    }
    let exe = std::env::current_exe().ok()?;
    let name = if cfg!(windows) { "mothr.exe" } else { "mothr" };
    Some(exe.parent()?.join(name)).filter(|p| p.is_file())
}

/// Where the desktop portal's restore token is kept.
pub(crate) fn portal_token(dir: &Path) -> PathBuf {
    dir.join("portal-token")
}

/// Whether the desktop portal has already been allowed (a restore token is kept).
pub fn portal_prepared(dir: &Path) -> bool {
    portal_token(dir).is_file()
}

/// A one-time token for a stream.
pub fn new_token() -> String {
    use rand::RngCore as _;
    let mut bytes = [0u8; 32];
    rand::rng().fill_bytes(&mut bytes);
    hex::encode(bytes)
}

/// Something that works, but not fully, with this way of capturing.
pub fn input_warning(backend: Backend, dir: &Path) -> Option<String> {
    #[cfg(target_os = "linux")]
    if backend == Backend::Portal && !portal_prepared(dir) {
        return Some("This desktop asks once whether to share the screen and the mouse and keyboard: allow it at this computer when sharing is turned on.".into());
    }
    let _ = (backend, dir);
    if cfg!(target_os = "macos") {
        return Some("macOS asks once to allow Screen Recording and Accessibility for Mothr (System Settings → Privacy & Security). Without them, viewers see a blank screen and can't control it.".into());
    }
    if cfg!(windows) {
        return Some("Viewers can't control windows that run as administrator.".into());
    }
    None
}

/// The last lines of a log, to explain a failure.
pub(crate) fn log_tail(path: &Path, lines: usize) -> Option<String> {
    let text = std::fs::read_to_string(path).ok()?;
    let tail: Vec<&str> = text.lines().filter(|l| !l.trim().is_empty()).collect();
    let start = tail.len().saturating_sub(lines);
    let joined = tail[start..].join("\n");
    (!joined.is_empty()).then_some(joined)
}

#[cfg(test)]
mod tests {
    #[test]
    fn tokens_are_long_and_fresh() {
        let (a, b) = (super::new_token(), super::new_token());
        assert_eq!(a.len(), 64);
        assert_ne!(a, b);
    }
}
