//! What the terminal's buttons do, for the command palette. Where it docks is a setting.

use super::*;
use crate::ui::palette::Commands;

impl TerminalView {
    pub fn commands(this: &Entity<Self>, out: &mut Commands) {
        out.on(this, "Terminal", "Focus Terminal", |t, window, cx| t.focus(window, cx));
        out.on(this, "Terminal", "Copy Selection", |t, _, cx| t.copy(cx));
        out.on(this, "Terminal", "Paste", |t, window, cx| {
            t.paste(cx);
            t.focus(window, cx);
        });
        out.on(this, "Terminal", "Restart the Shell", |t, _, cx| t.restart(cx)).alias("Kill Terminal");
        out.on(this, "Terminal", "Scroll to Top", |t, _, cx| t.scroll(Scroll::Top, cx));
        out.on(this, "Terminal", "Scroll to Bottom", |t, _, cx| t.scroll(Scroll::Bottom, cx));
    }
}
