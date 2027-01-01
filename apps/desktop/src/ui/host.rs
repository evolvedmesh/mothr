//! The desktop's side of the shared chat components: they read and change chats through its
//! [`Store`].

use super::artifact;
use super::clip;
use super::options::Pick;
use crate::store::{Store, StoreEvent};
use gpui_kit::component::{
    WindowExt as _,
    menu::{PopupMenu, PopupMenuItem},
    notification::Notification,
};
use gpui_kit::*;
use mothr_core::*;
use mothr_ui::host::{ChatStyle, Hear, Host, HostEvent, HostRef, Paging, Picture, Watching};
use mothr_ui::kit::icon;
use mothr_ui::message::mime_for;
use std::path::{Path, PathBuf};
use std::rc::Rc;

pub struct StoreHost(Entity<Store>);

pub fn host(store: &Entity<Store>) -> HostRef {
    Rc::new(StoreHost(store.clone()))
}

/// A picture the hub names, from this disk or from the copy kept of another computer's.
pub fn picture(store: &Store, path: &Path, cx: &App) -> Picture {
    let local = crate::repo::local_path(&store.hub, path, cx);
    if crate::repo::is_fetching(&local) { Picture::Loading } else { Picture::File(local) }
}

impl Host for StoreHost {
    fn session<'a>(&self, id: SessionId, cx: &'a App) -> Option<&'a SessionState> {
        self.0.read(cx).session(id)
    }

    fn children<'a>(&self, id: SessionId, cx: &'a App) -> Vec<&'a SessionState> {
        self.0.read(cx).children(id)
    }

    fn dispatch(&self, command: AppCommand, window: &mut Window, cx: &mut App) {
        self.0.update(cx, |s, cx| {
            s.dispatch(command, window, cx);
        });
    }

    fn chat_style(&self, cx: &App) -> ChatStyle {
        let settings = self.0.read(cx).hub.settings();
        ChatStyle { thinking: settings.show_thinking, detail: settings.chat_detail }
    }

    fn paging(&self, id: SessionId, cx: &App) -> Paging {
        let s = self.0.read(cx);
        Paging { loading: s.loading(id), has_earlier: s.has_earlier(id), loading_earlier: s.loading_earlier(id) }
    }

    fn load_earlier(&self, id: SessionId, cx: &mut App) {
        self.0.update(cx, |s, _| s.load_earlier(id));
    }

    fn known_commands(&self, agent: AgentKind, cx: &App) -> Vec<CommandInfo> {
        self.0.read(cx).known_commands(agent)
    }

    fn known_models(&self, agent: AgentKind, account: Option<&str>, cx: &App) -> Vec<ModelInfo> {
        self.0.read(cx).known_models(agent, account)
    }

    fn picture(&self, path: &Path, cx: &App) -> Picture {
        picture(self.0.read(cx), path, cx)
    }

    fn observe(&self, hear: Hear, cx: &mut App) -> Subscription {
        let drafted = hear.clone();
        let changed = cx.observe(&self.0, move |_, cx| hear(&HostEvent::Changed, cx));
        let drafts = cx.subscribe(&self.0, move |_, ev, cx| {
            if let StoreEvent::PrDraft { id, what, title, body, generated, error } = ev {
                drafted(&HostEvent::PrDraft { id: *id, what: *what, title: title.clone(), body: body.clone(), generated: *generated, error: error.clone() }, cx);
            }
        });
        Subscription::join(changed, drafts)
    }

    fn is_local(&self, cx: &App) -> bool {
        self.0.read(cx).hub.is_local()
    }

    fn in_repo(&self, id: SessionId, cx: &App) -> bool {
        let s = self.0.read(cx);
        s.session(id).is_some_and(|c| crate::repo::is_repo(&s.hub, c.meta.cwd()))
    }

    fn changes(&self, id: SessionId, query: ChangesQuery<'static>, cx: &mut App) -> Task<Result<GitChanges, String>> {
        let hub = self.0.read(cx).hub.clone();
        cx.background_executor().spawn(async move { hub.chat_changes(id, query).map_err(|e| format!("{e:#}")) })
    }

    fn watch_checkout(&self, id: SessionId, cx: &App) -> Option<Watching> {
        let s = self.0.read(cx);
        let watch = crate::repo::Repo::new(s.hub.clone()).watch_tree(s.session(id)?.meta.cwd());
        Some(Watching { rx: watch.rx.clone(), keep: Box::new(watch) })
    }

    fn worktree_status(&self, id: SessionId, cx: &mut App) -> Task<WorktreeStatus> {
        let hub = self.0.read(cx).hub.clone();
        cx.background_executor().spawn(async move { hub.worktree_status(id).unwrap_or_default() })
    }

    fn github<'a>(&self, cx: &'a App) -> &'a GithubSnapshot {
        &self.0.read(cx).github
    }

    fn attention(&self, cx: &App) -> Vec<Attention> {
        self.0.read(cx).attention()
    }

    fn alerts<'a>(&self, cx: &'a App) -> &'a [Alert] {
        &self.0.read(cx).alerts
    }

    fn notify_prefs(&self, cx: &App) -> NotifyPrefs {
        self.0.read(cx).desktop.settings().notifications
    }

    fn usage<'a>(&self, cx: &'a App) -> Vec<&'a ProviderUsage> {
        self.0.read(cx).usage.values().collect()
    }

    fn accounts<'a>(&self, cx: &'a App) -> &'a [AgentAccount] {
        &self.0.read(cx).accounts
    }

    fn pull_request<'a>(&self, id: SessionId, cx: &'a App) -> Option<&'a PrStatus> {
        self.0.read(cx).pull_requests.get(&id)
    }

    fn artifact_menu(&self, id: SessionId, entry: &str, menu: PopupMenu, cx: &mut App) -> PopupMenu {
        let Some(file) = self.0.read(cx).chat_file(id, entry) else { return menu };
        let menu = artifact::export_items(menu, file.kind, artifact::Target { store: self.0.clone(), session: id, entry: entry.to_string(), version: None });
        mothr_ui::share::items(menu.separator(), &host(&self.0), &file, cx)
    }

    fn files<'a>(&self, id: SessionId, cx: &'a App) -> Option<&'a [ChatFile]> {
        self.0.read(cx).chat_files(id)
    }

    fn load_files(&self, id: SessionId, cx: &mut App) {
        self.0.update(cx, |s, cx| s.load_files(id, cx));
    }

    fn file_menu(&self, file: &ChatFile, menu: PopupMenu, cx: &mut App) -> PopupMenu {
        let target = artifact::Target { store: self.0.clone(), session: file.session, entry: file.entry.clone(), version: None };
        let hub = self.0.read(cx).hub.clone();
        let (open, reveal) = (file.path.clone(), file.path.clone());
        let local = hub.is_local();
        let menu = artifact::export_items(menu.label("Save as"), file.kind, target)
            .separator()
            .item(PopupMenuItem::new("Open in default app").icon(icon("external-link")).on_click(move |_, window, cx| artifact::open_with_system(&hub, &open, window, cx)));
        // The file is on the hub's computer: only a hub on this one can show it.
        if local { menu.item(PopupMenuItem::new("Show in folder").icon(icon("folder-open")).on_click(move |_, _, cx| cx.reveal_path(&reveal))) } else { menu }
    }

    fn save_files(&self, id: SessionId, window: &mut Window, cx: &mut App) {
        artifact::save_all(&self.0, id, window, cx);
    }

    fn shares<'a>(&self, cx: &'a App) -> &'a Shares {
        &self.0.read(cx).shares
    }

    fn send(&self, id: SessionId, text: String, files: Vec<PathBuf>, delivery: Delivery, window: &mut Window, cx: &mut App) -> bool {
        // Another computer's agent reads what it is sent there: the files go first.
        let hub = self.0.read(cx).hub.clone();
        let mut attachments = vec![];
        for path in files {
            match crate::repo::to_hub(&hub, &path) {
                Ok(sent) => attachments.push(Attachment { mime: mime_for(&path), path: sent }),
                Err(e) => {
                    window.push_notification(Notification::error(format!("Couldn't send {}: {e:#}", path.display())), cx);
                    return false;
                }
            }
        }
        self.session_command(id, SessionCommand::Prompt { text, attachments, delivery }, window, cx);
        true
    }

    /// Files wait on this computer, wherever the chat runs.
    fn waiting_picture(&self, path: &Path, _: &App) -> Picture {
        Picture::File(path.to_path_buf())
    }

    fn take_pasted(&self, cx: &mut App) -> Vec<PathBuf> {
        clip::attachments_from_clipboard(cx)
    }

    /// A pick in a chat is also what the agent's next new chat starts with.
    fn picked(&self, meta: &SessionMeta, pick: &Pick, cx: &mut App) {
        let store = self.0.read(cx);
        match pick {
            Pick::Model(Some(model)) => store.record_model(meta.agent, Some(model)),
            Pick::Effort(Some(effort)) => store.record_options(meta.agent, Some(effort), meta.context_limit.as_deref()),
            Pick::Context(Some(context)) => store.record_options(meta.agent, meta.effort.as_deref(), Some(context)),
            _ => {}
        }
    }
}
