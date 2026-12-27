//! The sidebar's own controls, for the command palette.

use super::*;
use crate::ui::palette::Commands;

impl Sidebar {
    pub fn commands(this: &Entity<Self>, out: &mut Commands, cx: &App) {
        let bar = this.read(cx);
        let mode = bar.mode;
        for m in [GroupMode::Smart, GroupMode::Project, GroupMode::Agent, GroupMode::Date].into_iter().filter(|m| *m != mode) {
            out.on(this, "View", format!("Group Chats by {}", m.label()), move |s, _, cx| {
                s.mode = m;
                cx.notify();
            })
            .alias("Sort Sidebar");
        }
        out.on(this, "View", "Search Chats in the Sidebar", |s, window, cx| s.search.update(cx, |i, cx| i.focus(window, cx))).alias("Filter Chats");
        if !bar.query.is_empty() {
            out.on(this, "View", "Clear the Sidebar's Search", |s, window, cx| {
                s.search.update(cx, |i, cx| i.set_value("", window, cx));
                s.query.clear();
                cx.notify();
            });
        }
        if !bar.collapsed.is_empty() {
            out.on(this, "View", "Expand All Chat Groups", |s, _, cx| {
                s.collapsed.clear();
                cx.notify();
            });
        }
        out.on(this, "View", "Collapse All Chat Groups", |s, _, cx| {
            let names: Vec<String> = s.groups(s.store.read(cx)).into_iter().map(|(name, _)| name).collect();
            s.collapsed.extend(names);
            cx.notify();
        });
    }

    /// The chats as the sidebar lists them, top to bottom.
    pub fn order(&self, cx: &App) -> Vec<SessionId> {
        self.groups(self.store.read(cx)).into_iter().flat_map(|(_, chats)| chats).map(|m| m.id).collect()
    }
}
