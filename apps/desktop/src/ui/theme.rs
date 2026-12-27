//! The shared theme, plus the desktop's way of changing it.

pub use mothr_ui::theme::*;

use super::tokens;
use gpui_kit::*;

/// Change the accent, tone or layout: saved to settings and applied at once.
pub fn edit_appearance(store: &Entity<crate::store::Store>, f: impl FnOnce(&mut mothr_core::Appearance), cx: &mut App) {
    let hub = store.read(cx).desktop.clone();
    let mut s = hub.settings();
    f(&mut s.appearance);
    tokens::set_appearance(s.appearance.clone());
    hub.update_settings(s);
    tune(cx);
    cx.refresh_windows();
}
