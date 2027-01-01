//! What a chat component needs from the app it is in.

use super::options::Pick;
use gpui_kit::component::menu::PopupMenu;
use gpui_kit::{App, Image, ImageSource, Subscription, Task, Window};
use mothr_core::*;
use std::any::Any;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;

/// A picture of the chat, wherever its bytes are.
#[derive(Clone)]
pub enum Picture {
    /// A file on this device.
    File(PathBuf),
    /// Fetched into memory.
    Bytes(Arc<Image>),
    /// On its way; the host has the view redrawn when it's there.
    Loading,
    Missing,
}

impl Picture {
    pub fn source(&self) -> Option<ImageSource> {
        match self {
            Self::File(p) => Some(p.clone().into()),
            Self::Bytes(b) => Some(b.clone().into()),
            Self::Loading | Self::Missing => None,
        }
    }
}

/// Which part of a chat's transcript is here (another computer's come a page at a time).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Paging {
    /// Nothing to show yet; the newest page is on its way.
    pub loading: bool,
    /// There is more above what's here.
    pub has_earlier: bool,
    pub loading_earlier: bool,
}

/// How the user wants chats shown.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ChatStyle {
    pub thinking: bool,
    pub detail: ChatDetail,
}

/// What a component that listens to the store ([`Host::observe`]) hears.
#[derive(Debug, Clone)]
pub enum HostEvent {
    /// Anything may be different.
    Changed,
    /// The hub drafted a commit message or a pull request's text.
    PrDraft { id: SessionId, what: PrDraftKind, title: String, body: String, generated: bool, error: Option<String> },
}

/// News from a folder that is being watched, until this is dropped.
pub struct Watching {
    pub rx: async_channel::Receiver<()>,
    pub keep: Box<dyn Any>,
}

/// Told what changed, for as long as the subscription [`Host::observe`] gave is kept.
pub type Hear = Rc<dyn Fn(&HostEvent, &mut App)>;

/// Reads and changes chats for the components. Each app implements it over its own store; a
/// component keeps an `Rc` of it and is told to redraw by its owner when a chat changes.
pub trait Host: 'static {
    fn session<'a>(&self, id: SessionId, cx: &'a App) -> Option<&'a SessionState>;
    /// The chats a chat's agent started.
    fn children<'a>(&self, id: SessionId, cx: &'a App) -> Vec<&'a SessionState>;
    /// Send a command to the hub. The app says so when it is refused.
    fn dispatch(&self, command: AppCommand, window: &mut Window, cx: &mut App);

    fn chat_style(&self, cx: &App) -> ChatStyle;
    fn paging(&self, id: SessionId, cx: &App) -> Paging;
    fn load_earlier(&self, id: SessionId, cx: &mut App);

    /// The agent's commands as of last time, while a chat hasn't reported its own.
    fn known_commands(&self, agent: AgentKind, cx: &App) -> Vec<CommandInfo>;
    fn known_models(&self, agent: AgentKind, account: Option<&str>, cx: &App) -> Vec<ModelInfo>;

    /// A picture by its path on the hub's computer.
    fn picture(&self, path: &Path, cx: &App) -> Picture;

    /// Hear of changes until the subscription is dropped.
    fn observe(&self, hear: Hear, cx: &mut App) -> Subscription;

    /// Whether the hub's files are on this device, so a folder can be opened here.
    fn is_local(&self, _: &App) -> bool {
        false
    }
    /// The chat's folder is in a git repo.
    fn in_repo(&self, id: SessionId, cx: &App) -> bool;
    /// What changed in the chat's checkout, read from git.
    fn changes(&self, id: SessionId, query: ChangesQuery<'static>, cx: &mut App) -> Task<Result<GitChanges, String>>;
    /// Watch the files of the chat's checkout. Without it, they are read when the chat did something.
    fn watch_checkout(&self, _: SessionId, _: &App) -> Option<Watching> {
        None
    }
    fn worktree_status(&self, id: SessionId, cx: &mut App) -> Task<WorktreeStatus>;

    fn github<'a>(&self, cx: &'a App) -> &'a GithubSnapshot;
    /// What waits for the user in the chats, outermost chat first.
    fn attention(&self, cx: &App) -> Vec<Attention>;
    /// What the hub told about outside the chats, oldest first.
    fn alerts<'a>(&self, cx: &'a App) -> &'a [Alert];
    /// What the user wants to hear about on this device.
    fn notify_prefs(&self, cx: &App) -> NotifyPrefs;
    fn usage<'a>(&self, cx: &'a App) -> Vec<&'a ProviderUsage>;
    fn accounts<'a>(&self, cx: &'a App) -> &'a [AgentAccount];

    /// What the hub knows of a chat's pull request and checkout.
    fn pull_request<'a>(&self, id: SessionId, cx: &'a App) -> Option<&'a PrStatus>;

    /// What can be done with an artifact (export, share), added to its card's menu.
    fn artifact_menu(&self, id: SessionId, entry: &str, menu: PopupMenu, cx: &mut App) -> PopupMenu;

    /// Every file the chat and its subagents made for the user, as last read; `None` until
    /// [`Host::load_files`] was asked for them.
    fn files<'a>(&self, id: SessionId, cx: &'a App) -> Option<&'a [ChatFile]>;
    /// Read the chat's files, and again whenever the chat may have changed them.
    fn load_files(&self, id: SessionId, cx: &mut App);
    /// What this app can do with one of them: export it, save it, show its folder.
    fn file_menu(&self, file: &ChatFile, menu: PopupMenu, cx: &mut App) -> PopupMenu;
    /// Save all of the chat's files as one zip.
    fn save_files(&self, id: SessionId, window: &mut Window, cx: &mut App);
    /// The files with a public link.
    fn shares<'a>(&self, cx: &'a App) -> &'a Shares;

    /// Send a message. Returns whether the composer can let go of it. Files are named by their
    /// path where [`Host::take_pasted`] or the app's own picker put them.
    fn send(&self, id: SessionId, text: String, files: Vec<PathBuf>, delivery: Delivery, window: &mut Window, cx: &mut App) -> bool;
    /// A file waiting in the composer, as a picture.
    fn waiting_picture(&self, path: &Path, cx: &App) -> Picture {
        self.picture(path, cx)
    }
    /// Pictures and files on the clipboard, ready to attach; empty when it holds plain text.
    fn take_pasted(&self, _: &mut App) -> Vec<PathBuf> {
        vec![]
    }
    /// A run setting was picked in a chat (new chats of the agent may start with it).
    fn picked(&self, _: &SessionMeta, _: &Pick, _: &mut App) {}

    fn session_command(&self, id: SessionId, command: SessionCommand, window: &mut Window, cx: &mut App) {
        self.dispatch(AppCommand::Session { id, command }, window, cx);
    }
}

pub type HostRef = Rc<dyn Host>;
