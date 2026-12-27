//! What the web pane's buttons do, for the command palette.

use super::*;
use crate::ui::palette::Commands;

impl WebPane {
    pub fn commands(this: &Entity<Self>, out: &mut Commands, cx: &App) {
        let p = this.read(cx);
        let open = p.was_open;
        if let Some(t) = p.targets.get(p.selected) {
            out.on(this, "Page", if open { "Show Its Window" } else { "Open in the Mothr Window" }, |p, window, cx| p.open(None, window, cx)).id("page.open").detail(t.label.clone());
            out.link("Page", "Open in Browser", t.url.clone()).detail(t.label.clone());
            out.copy("Page", "Copy Link", t.url.clone());
        }
        if p.targets.len() > 1 {
            let (pane, targets, selected) = (this.clone(), p.targets.clone(), p.selected);
            out.pick("Page", "Show Another Page…", "Which page", move |out, _, _| {
                for (i, t) in targets.iter().enumerate() {
                    out.item(&pane, t.label.clone(), move |p, window, cx| p.open(Some(i), window, cx)).detail(t.detail.clone()).icon(t.icon).on(i == selected);
                }
            });
        }
        if open {
            out.on(this, "Page", "Reload", |p, _, cx| webview::reload(cx, &p.key));
            out.on(this, "Page", "Close Its Window", |p, _, cx| p.close(cx));
        }
        if p.signed_out {
            out.on(this, "Page", "Sign In to Claude", |p, window, cx| p.sign_in(window, cx));
        }
    }
}
