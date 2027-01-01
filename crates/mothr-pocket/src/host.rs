//! This app's side of the shared components: they read and change chats through a [`Hub`].

use crate::hub::{self, Hub, HubEvent};
use crate::platform::{File, platform};
use crate::prefs;
use gpui_kit::component::menu::PopupMenu;
use gpui_kit::*;
use mothr_core::*;
use mothr_ui::host::{ChatStyle, Hear, Host, HostEvent, HostRef, Paging, Picture};
use mothr_ui::kit::icon;
use mothr_ui::message::mime_for;
use std::path::{Path, PathBuf};
use std::rc::Rc;

pub struct HubHost(pub Entity<Hub>);

pub fn host(hub: &Entity<Hub>) -> HostRef {
    Rc::new(HubHost(hub.clone()))
}

impl Host for HubHost {
    fn session<'a>(&self, id: SessionId, cx: &'a App) -> Option<&'a SessionState> {
        self.0.read(cx).session(id)
    }

    fn children<'a>(&self, id: SessionId, cx: &'a App) -> Vec<&'a SessionState> {
        self.0.read(cx).store.subagents(id)
    }

    fn dispatch(&self, command: AppCommand, window: &mut Window, cx: &mut App) {
        hub::command(&self.0, command, window, cx);
    }

    fn chat_style(&self, cx: &App) -> ChatStyle {
        let p = prefs::prefs(cx);
        ChatStyle { thinking: p.show_thinking, detail: p.detail() }
    }

    fn paging(&self, id: SessionId, cx: &App) -> Paging {
        let s = &self.0.read(cx).store;
        Paging { loading: s.loading(id), has_earlier: s.has_earlier(id), loading_earlier: s.loading_earlier(id) }
    }

    fn load_earlier(&self, id: SessionId, cx: &mut App) {
        self.0.update(cx, |h, cx| {
            h.client.load_earlier(id);
            h.refresh(cx);
        });
    }

    fn known_commands(&self, agent: AgentKind, cx: &App) -> Vec<CommandInfo> {
        self.0.read(cx).store.commands(agent)
    }

    fn known_models(&self, agent: AgentKind, account: Option<&str>, cx: &App) -> Vec<ModelInfo> {
        self.0.read(cx).store.models_on(agent, account).to_vec()
    }

    fn picture(&self, path: &Path, cx: &App) -> Picture {
        Hub::picture(&self.0, path, cx)
    }

    fn observe(&self, hear: Hear, cx: &mut App) -> Subscription {
        let drafted = hear.clone();
        let changed = cx.observe(&self.0, move |_, cx| hear(&HostEvent::Changed, cx));
        let drafts = cx.subscribe(&self.0, move |hub, ev, cx| {
            if let HubEvent::PrDraft(id) = ev
                && let Some(d) = hub.read(cx).store.pr_drafts.get(id).cloned()
            {
                drafted(&HostEvent::PrDraft { id: *id, what: d.what, title: d.title, body: d.body, generated: d.generated, error: d.error }, cx);
            }
        });
        Subscription::join(changed, drafts)
    }

    fn in_repo(&self, id: SessionId, cx: &App) -> bool {
        self.pull_request(id, cx).is_some_and(|s| s.git.branch.is_some() || s.git.remote) || self.session(id, cx).is_some_and(|s| s.meta.worktree.is_some())
    }

    fn changes(&self, id: SessionId, query: ChangesQuery<'static>, cx: &mut App) -> Task<Result<GitChanges, String>> {
        let answer = self.0.read(cx).client.changes_of(id, query.uncommitted, query.patches);
        cx.spawn(async move |_| answer.await.map_err(|e| e.to_string()))
    }

    fn worktree_status(&self, id: SessionId, cx: &mut App) -> Task<WorktreeStatus> {
        let answer = self.0.read(cx).client.worktree_status(id);
        cx.spawn(async move |_| answer.await.unwrap_or_default())
    }

    fn github<'a>(&self, cx: &'a App) -> &'a GithubSnapshot {
        &self.0.read(cx).store.github
    }

    fn attention(&self, cx: &App) -> Vec<Attention> {
        self.0.read(cx).store.attention()
    }

    fn alerts<'a>(&self, cx: &'a App) -> &'a [Alert] {
        &self.0.read(cx).store.alerts
    }

    fn notify_prefs(&self, cx: &App) -> NotifyPrefs {
        crate::prefs::prefs(cx).notifications.clone()
    }

    fn usage<'a>(&self, cx: &'a App) -> Vec<&'a ProviderUsage> {
        self.0.read(cx).store.usage_list()
    }

    fn accounts<'a>(&self, cx: &'a App) -> &'a [AgentAccount] {
        &self.0.read(cx).store.accounts
    }

    fn pull_request<'a>(&self, id: SessionId, cx: &'a App) -> Option<&'a PrStatus> {
        self.0.read(cx).store.pull_requests.get(&id).map(|p| &**p)
    }

    fn artifact_menu(&self, id: SessionId, entry: &str, menu: PopupMenu, cx: &mut App) -> PopupMenu {
        let Some(file) = self.0.read(cx).chat_file(id, entry) else { return menu };
        mothr_ui::share::items(export_items(menu, &self.0, id, entry, file.kind, None).separator(), &host(&self.0), &file, cx)
    }

    fn files<'a>(&self, id: SessionId, cx: &'a App) -> Option<&'a [ChatFile]> {
        self.0.read(cx).chat_files(id)
    }

    fn load_files(&self, id: SessionId, cx: &mut App) {
        self.0.update(cx, |h, cx| h.load_files(id, cx));
    }

    fn file_menu(&self, file: &ChatFile, menu: PopupMenu, _: &mut App) -> PopupMenu {
        export_items(menu, &self.0, file.session, &file.entry, file.kind, None).separator()
    }

    fn save_files(&self, id: SessionId, window: &mut Window, cx: &mut App) {
        let answer = self.0.read(cx).client.chat_files_zip(id);
        hand_over(answer, false, window, cx);
    }

    fn shares<'a>(&self, cx: &'a App) -> &'a Shares {
        &self.0.read(cx).store.shares
    }

    fn send(&self, id: SessionId, text: String, files: Vec<PathBuf>, delivery: Delivery, window: &mut Window, cx: &mut App) -> bool {
        // They were uploaded when they were picked: the paths are the computer's.
        let attachments = files.into_iter().map(|path| Attachment { mime: mime_for(&path), path }).collect();
        platform(cx).haptic(crate::platform::Haptic::Success);
        self.session_command(id, SessionCommand::Prompt { text, attachments, delivery }, window, cx);
        true
    }
}

/// "Share as …" and "Save as …" for each format an artifact can be had in.
pub fn export_items(mut menu: PopupMenu, hub: &Entity<Hub>, id: SessionId, entry: &str, kind: ArtifactKind, version: Option<usize>) -> PopupMenu {
    for (verb, icon_name, share) in [("Share", "share-2", true), ("Save", "download", false)] {
        for format in kind.formats() {
            let (hub, entry, format) = (hub.clone(), entry.to_string(), *format);
            menu = menu.item(mothr_ui::menus::item(format!("{verb} as {}", format.label(kind))).icon(icon(icon_name)).on_click(move |_, window, cx| {
                let answer = hub.read(cx).client.artifact(id, &entry, Some(format), version);
                hand_over(answer, share, window, cx);
            }));
        }
        if share {
            menu = menu.separator();
        }
    }
    menu
}

/// Give a file from the computer to the device, once it is here.
pub fn hand_over(answer: mothr_client::Answer<mothr_client::Download>, share: bool, window: &mut Window, cx: &mut App) {
    window
        .spawn(cx, async move |cx| {
            let answer = answer.await;
            let _ = cx.update(|window, cx| match answer {
                Ok(d) => {
                    let file = File { name: d.name, mime: d.mime, bytes: d.bytes };
                    if share { platform(cx).share_file(file) } else { platform(cx).save_file(file) }
                }
                Err(e) => hub::fail(e.to_string(), window, cx),
            });
        })
        .detach();
}
