//! What the command palette of the main window lists: the window's commands, the computers', and
//! those of the computer on screen. Its chats are the ones of every connected computer.

use super::Shell;
use crate::computers::{Computers, Status};
use crate::store::Store;
use mothr_core::tildify;
use crate::ui::palette::{self, Commands, Host, Open, Sources};
use crate::ui::workspace::Workspace;
use chrono::{DateTime, Utc};
use gpui_kit::*;
use mothr_core::{SessionKind, SessionMeta, SessionStatus};

/// The chats of a hub (a design is one too) with when they last changed. Subagents are reached
/// from the chat that started them.
pub fn chats_of(store: &Entity<Store>, cx: &App) -> Vec<(DateTime<Utc>, SessionMeta)> {
    let mut chats: Vec<_> = store.read(cx).sessions.iter().map(|s| &s.meta).filter(|m| m.parent.is_none() && !m.archived).map(|m| (m.updated_at, m.clone())).collect();
    chats.sort_by_key(|(at, _)| std::cmp::Reverse(*at));
    chats
}

/// "studio · mothr · Needs you"
pub fn chat_line(meta: &SessionMeta, computer: Option<&str>) -> String {
    let place = if meta.general { "General".to_string() } else { meta.project.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| tildify(&meta.project)) };
    let status = match meta.status {
        SessionStatus::Working | SessionStatus::Starting | SessionStatus::NeedsInput | SessionStatus::Error(_) => Some(meta.status.label()),
        SessionStatus::Idle | SessionStatus::Ended => None,
    };
    [computer, Some(place.as_str()), status].into_iter().flatten().collect::<Vec<_>>().join(" · ")
}

pub fn chat_icon(meta: &SessionMeta) -> &'static str {
    match meta.kind {
        SessionKind::Design => "palette",
        _ if meta.status == SessionStatus::NeedsInput => "message-circle-question",
        _ => "message-square",
    }
}

impl Host for Shell {
    fn palette(&mut self) -> &mut Option<Open> {
        &mut self.palette
    }

    fn sources(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Sources {
        let active = self.computers.read(cx).active.clone();
        let ws = self.workspaces.get(&active).cloned();
        let mut commands = Commands::default();
        let mut repos = None;
        if let Some(ws) = &ws {
            Workspace::commands(ws, &mut commands, window, cx);
            repos = Some(Workspace::repo_search(ws));
        }
        crate::ui::computers::commands(&self.computers, ws.as_ref(), &mut commands, window, cx);
        palette::window_commands(&mut commands, window, cx);
        Sources { commands, chats: self.chats(cx), repos }
    }
}

impl Shell {
    /// Every chat of every connected computer, the last active first.
    fn chats(&self, cx: &App) -> Commands {
        let computers = self.computers.read(cx);
        let several = computers.list.len() > 1;
        let mut all = vec![];
        for c in &computers.list {
            // A computer being found again still shows what it had; one that is gone has nothing.
            let Some(ws) = self.workspaces.get(&c.id).filter(|_| matches!(c.status, Status::Online | Status::Reconnecting(_))) else { continue };
            let showing = (c.id == computers.active).then(|| ws.read(cx).shown_chat()).flatten();
            all.extend(chats_of(ws.read(cx).store(), cx).into_iter().map(|(at, meta)| (at, meta, c.id.clone(), c.name.clone(), ws.clone(), showing)));
        }
        all.sort_by_key(|c| std::cmp::Reverse(c.0));
        let mut out = Commands::default();
        for (_, meta, computer, name, ws, showing) in all {
            let id = meta.id;
            let go = |beside: bool| {
                let (computers, computer, ws) = (self.computers.downgrade(), computer.clone(), ws.downgrade());
                move |window: &mut Window, cx: &mut App| {
                    computers.update(cx, |c: &mut Computers, cx| c.select(&computer, cx)).ok();
                    ws.update(cx, |w, cx| w.go_to_chat(id, beside, window, cx)).ok();
                }
            };
            out.add("", if meta.title.is_empty() { "New chat".to_string() } else { meta.title.clone() }, go(false))
                .detail(chat_line(&meta, several.then_some(name.as_str())))
                .about(meta.agent.display_name())
                .icon(chat_icon(&meta))
                .on(showing == Some(id))
                .beside(go(true));
        }
        out
    }
}
