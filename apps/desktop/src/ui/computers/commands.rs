//! Everything the computer switcher and the Remote page do, for the command palette.

use super::{confirm_remove, open_add, status_text};
use crate::computers::{Computers, Joining, LOCAL, Status, Viewing};
use crate::ui::palette::Commands;
use crate::ui::remote::stream_size;
use crate::ui::workspace::Workspace;
use gpui_kit::*;
use mothr_core::VirtualDisplay;

/// `ws` is the workspace on screen, if its computer is connected.
pub fn commands(computers: &Entity<Computers>, ws: Option<&Entity<Workspace>>, out: &mut Commands, window: &mut Window, cx: &mut App) {
    let size = stream_size(window, cx);
    let c = computers.read(cx);
    if c.list.len() > 1 {
        out.pick("Computer", "Switch Computer…", "Which computer's chats to show", {
            let computers = computers.clone();
            move |out, _, cx| {
                let c = computers.read(cx);
                for x in &c.list {
                    let id = x.id.clone();
                    let waiting = match (x.needs(), x.working()) {
                        (0, 0) => String::new(),
                        (0, n) => format!("{n} working · "),
                        (n, _) => format!("{n} needs you · "),
                    };
                    out.item(&computers, x.name.clone(), move |c, _, cx| c.select(&id, cx)).detail(format!("{waiting}{}", status_text(x))).icon(if x.is_local() { "monitor" } else { "server" }).on(x.id == c.active);
                }
            }
        })
        .alias("Change Computer")
        .alias("Switch Between Remote and Local");
    }
    for x in c.list.iter().filter(|x| x.id != c.active) {
        let id = x.id.clone();
        let title = if x.is_local() { "Switch to This Computer".to_string() } else { format!("Switch to {}", x.name) };
        out.on(computers, "Computer", title, move |c, _, cx| c.select(&id, cx)).id(format!("computer.switch.{}", x.id)).alias(format!("Connect to {}", x.name)).detail(status_text(x)).about(if x.is_local() { "local pc" } else { "remote pc" });
    }
    out.on(computers, "Computer", "Add Computer…", |_, window, cx| {
        let me = cx.entity();
        window.defer(cx, move |window, cx| open_add(me, window, cx));
    })
    .detail("Over SSH or with a pairing link")
    .alias("Connect to Remote Computer");
    for x in c.list.iter().filter(|x| !x.is_local()) {
        let (id, name) = (x.id.clone(), x.name.clone());
        {
            let (id, name, computers) = (id.clone(), name.clone(), computers.clone());
            // The name goes beside it, not in it: a computer's name should find switching to it first.
            out.add("Computer", "Remove Computer…", move |window, cx| confirm_remove(computers.clone(), id.clone(), name.clone(), window, cx))
                .id(format!("computer.remove.{}", x.id))
                .alias("Forget Computer")
                .detail(x.name.clone());
        }
        match &x.status {
            Status::Failed(why) => {
                let id = id.clone();
                out.on(computers, "Computer", format!("Try to Reach {name} Again"), move |c, _, cx| c.connect(&id, false, cx)).alias(format!("Reconnect {name}")).detail(why.clone());
            }
            Status::NeedsRestart(_) => {
                let id = id.clone();
                out.on(computers, "Computer", format!("Restart {name}'s Hub"), move |c, _, cx| c.connect(&id, true, cx)).detail("Stops the chats running there; they can be resumed");
            }
            Status::Online => {
                let sharing = c.hub(&id).is_some_and(|h| h.settings().screen.share);
                let (view_id, share_id) = (id.clone(), id.clone());
                if sharing && !matches!(c.remote.viewing.get(&id), Some(Viewing::Busy(_))) {
                    let page = ws.map(Entity::downgrade);
                    out.on(computers, "Remote", format!("View {name}'s Screen"), move |c, window, cx| {
                        c.view_screen(&view_id, size, cx);
                        // How it goes shows on the Remote page.
                        if let Some(page) = page.clone() {
                            window.defer(cx, move |window, cx| {
                                page.update(cx, |w, cx| w.open_remote(window, cx)).ok();
                            });
                        }
                    })
                    .alias(format!("Control {name}"));
                }
                let title = if sharing { format!("Stop Sharing {name}'s Screen") } else { format!("Share {name}'s Screen") };
                out.on(computers, "Remote", title, move |c, _, cx| c.set_sharing(&share_id, !sharing, cx)).id(format!("remote.share.{id}")).detail("So your other computers can view and control it");
            }
            _ => {}
        }
    }

    // This computer's own screen.
    let screen = c.desktop().settings().screen;
    let status = c.remote.screens.get(LOCAL);
    if screen.share || status.is_none_or(|s| s.capture.is_some()) {
        let computers = computers.downgrade();
        out.toggle("settings.screen.share", "Sharing This Computer's Screen", screen.share, move |on, _, cx| {
            computers.update(cx, |c, cx| c.set_sharing(LOCAL, on, cx)).ok();
        })
        .alias("Share This Screen");
    }
    if !matches!(status.map(|s| &s.virtual_display), Some(VirtualDisplay::Unsupported { .. })) {
        let computers = computers.downgrade();
        out.toggle("settings.screen.virtual", "a Virtual Display for Each Screen Viewer", screen.virtual_display, move |on, _, cx| {
            computers.update(cx, |c, cx| c.set_virtual_display(LOCAL, on, cx)).ok();
        });
    }

    // Computers nearby: known once the Remote page has looked for them.
    if let Some(ws) = ws {
        out.on(ws, "Remote", "Find Computers Nearby", |w, window, cx| w.open_remote(window, cx)).alias("Connect to a Computer Nearby").detail("On this network or your tailnet");
    }
    for n in c.remote.new_nearby(&c.list) {
        match c.remote.joining.get(&n.id) {
            Some(Joining::Asking | Joining::Waiting) => {
                let id = n.id.clone();
                out.on(computers, "Remote", format!("Stop Connecting to {}", n.name), move |c, _, cx| c.cancel_join(&id, cx)).alias("Cancel");
            }
            _ => {
                let near = n.clone();
                let page = ws.map(Entity::downgrade);
                out.on(computers, "Remote", format!("Connect to {}", n.name), move |c, window, cx| {
                    c.join(near.clone(), cx);
                    if let Some(page) = page.clone() {
                        window.defer(cx, move |window, cx| {
                            page.update(cx, |w, cx| w.open_remote(window, cx)).ok();
                        });
                    }
                })
                .detail("Found nearby");
            }
        }
    }
    for j in &c.remote.joins {
        for allow in [true, false] {
            let id = j.id.clone();
            out.on(computers, "Remote", if allow { format!("Let {} Connect", j.name) } else { format!("Don't Let {} Connect", j.name) }, move |c, _, cx| c.answer_join(&id, allow, cx)).detail(format!("Asks from {}", j.from)).alias(if allow { "Allow" } else { "Deny" });
        }
    }
}
