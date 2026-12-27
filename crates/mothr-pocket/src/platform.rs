//! The device under the app. The screens never talk to Android, iOS or a browser themselves:
//! they call the [`Platform`] the shell passed to [`crate::start`], and hear about the device
//! through [`send`].
//!
//! Answers come through a [`Reply`], so a shell can take its time (a camera screen, a file
//! picker) without holding anything up. Dropping the sending half means "cancelled".

use futures::channel::oneshot;
use gpui_kit::{App, Global};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::OnceLock;

pub type Reply<T> = oneshot::Receiver<T>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Android,
    Ios,
    /// A browser, on a phone or a computer.
    Web,
    /// The app in a desktop window, for looking at it while working on it.
    Preview,
}

impl Kind {
    /// The shell keeps running in the background and shows notifications of its own.
    pub fn is_phone(self) -> bool {
        matches!(self, Self::Android | Self::Ios)
    }
}

/// A file on its way in or out.
#[derive(Debug, Clone)]
pub struct File {
    pub name: String,
    pub mime: String,
    pub bytes: Vec<u8>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Haptic {
    /// A choice was made, a menu opened.
    Tick,
    /// Something was sent or finished.
    Success,
    /// Something was refused.
    Warning,
}

/// A newer release of the app that this device can install by itself.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Update {
    pub version: String,
    pub notes: String,
    pub size: u64,
    /// It is on the device already, checked.
    pub downloaded: bool,
}

pub trait Platform: 'static {
    fn kind(&self) -> Kind;

    /// Whether it is used with a finger: nothing can be hovered, and targets are larger.
    fn touch(&self) -> bool {
        self.kind().is_phone()
    }

    /// The app's version, as the user would report it.
    fn version(&self) -> String;

    /// What [`Platform::save`] was last given. It holds pairing tokens: keep it where other apps
    /// can't read it.
    fn load(&self) -> Option<String>;
    fn save(&self, state: &str);

    /// Put text on the clipboard. Browsers don't let GPUI do it on a plain `http://` page.
    fn copy(&self, text: &str, cx: &mut App);

    fn open_url(&self, url: &str, cx: &mut App);
    fn share_text(&self, text: &str);
    fn share_file(&self, file: File);
    /// Ask where to save a file, and save it there.
    fn save_file(&self, file: File);
    /// A web page or a PDF full screen, with a way back. Its scripts run in a page of its own.
    fn show_page(&self, title: &str, file: File);

    /// The same for a page the computer serves at `route`, on a device that is in a browser on that
    /// computer's own site already. `false`: get the file and call [`Platform::show_page`].
    fn show_served(&self, _title: &str, _route: &str) -> bool {
        false
    }

    /// Read a QR code with the camera; `None` when that isn't possible here.
    fn scan_code(&self) -> Option<Reply<String>>;
    /// Pick files to send along with a message.
    fn pick_files(&self, images_only: bool) -> Reply<Vec<File>>;

    fn haptic(&self, _: Haptic) {}

    /// Whether the system's Back has somewhere to go in the app. Said on every change.
    fn can_go_back(&self, _: bool) {}
    /// How many chats wait for the user, for a badge.
    fn waiting(&self, _chats: usize) {}

    /// Whether the system lets the app show notifications.
    fn notifications_allowed(&self) -> bool {
        false
    }
    /// Ask for that. The answer comes back as [`DeviceEvent::Resumed`].
    fn ask_notifications(&self) {}
    /// Computers to stay connected to, or none, after the app leaves the screen.
    fn stay_connected(&self, _: bool) {}

    /// Look for a newer release; `None` where the app isn't updated by itself.
    fn check_update(&self) -> Option<Reply<Result<Option<Update>, String>>> {
        None
    }
    /// Download it, and check it against the release's checksums.
    fn download_update(&self, _: &Update) -> Reply<Result<(), String>> {
        oneshot::channel().1
    }
    /// Hand it to the system's installer. No answer: the user turned it down.
    fn install_update(&self, _: &Update) -> Reply<Result<(), String>> {
        oneshot::channel().1
    }
}

/// How much of each edge the system draws over, in logical pixels.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Insets {
    pub top: f32,
    pub right: f32,
    pub bottom: f32,
    pub left: f32,
    /// The on-screen keyboard's height, 0 while it's away. It covers `bottom` too.
    pub keyboard: f32,
}

/// Something the device tells the app. Shells call [`send`] with it from any thread.
#[derive(Debug, Clone, PartialEq)]
pub enum DeviceEvent {
    Insets(Insets),
    /// The system's Back; only sent while [`can_go_back`] is true.
    Back,
    /// A pairing link opened or scanned outside the app.
    Link(String),
    /// A notification was tapped: the computer's pairing link (empty: the current one), the chat.
    OpenChat { computer: String, chat: String },
    /// The app is on screen again.
    Resumed,
    /// The app left the screen.
    Paused,
    /// The user turned larger text on or off for the device (1.0 = normal).
    FontScale(f32),
}

struct Inbox {
    tx: async_channel::Sender<DeviceEvent>,
    rx: async_channel::Receiver<DeviceEvent>,
}

fn inbox() -> &'static Inbox {
    static INBOX: OnceLock<Inbox> = OnceLock::new();
    INBOX.get_or_init(|| {
        let (tx, rx) = async_channel::unbounded();
        Inbox { tx, rx }
    })
}

/// Tell the app about the device. What is sent before the app is up waits for it.
pub fn send(event: DeviceEvent) {
    let _ = inbox().tx.try_send(event);
}

pub(crate) fn events() -> async_channel::Receiver<DeviceEvent> {
    inbox().rx.clone()
}

static BACK: AtomicBool = AtomicBool::new(false);

/// Whether Back has somewhere to go inside the app. When not, the shell leaves the app itself.
pub fn can_go_back() -> bool {
    BACK.load(Ordering::Relaxed)
}

pub(crate) fn set_can_go_back(on: bool, cx: &App) {
    if BACK.swap(on, Ordering::Relaxed) != on {
        platform(cx).can_go_back(on);
    }
}

struct Current(Rc<dyn Platform>);
impl Global for Current {}

pub(crate) fn install(platform: Rc<dyn Platform>, cx: &mut App) {
    cx.set_global(Current(platform));
}

pub fn platform(cx: &App) -> Rc<dyn Platform> {
    cx.global::<Current>().0.clone()
}
