//! Mothr for phones and browsers: every screen of the app, built from the desktop's own
//! components (`mothr-ui`) and driven by a paired computer through `mothr-client`.
//!
//! A shell starts it with [`start`] and its [`platform::Platform`]: `mothr-mobile` on Android and
//! iOS, `mothr-web` in a browser, and `examples/preview.rs` in a desktop window.

mod artifact;
mod chat;
mod chats;
mod computers;
mod files;
mod host;
mod hub;
mod motion;
mod new_chat;
mod notifications;
mod pair;
pub mod platform;
mod prefs;
mod projects;
mod settings;
mod shell;
mod side;
mod terminal;
mod ui;
mod updates;

use gpui_kit::{App, WindowOptions};
pub use mothr_ui::assets::Assets;
use platform::Platform;
use std::rc::Rc;

/// Open the app in a window of its own. `options` carries what only the shell knows about it.
pub fn start(device: Rc<dyn Platform>, options: WindowOptions, cx: &mut App) -> anyhow::Result<()> {
    gpui_kit::init(cx);
    mothr_ui::theme::load_fonts(cx);
    mothr_ui::tokens::set_touch(device.touch());
    let copy = device.clone();
    cx.set_global(mothr_ui::menus::Clipboard(Rc::new(move |text, cx| copy.copy(text, cx))));
    platform::install(device, cx);
    prefs::load(cx);
    updates::start(cx);
    cx.open_window(options, shell::root)?;
    Ok(())
}
