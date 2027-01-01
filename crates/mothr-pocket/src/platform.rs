//! The device under the app. The screens never talk to Android, iOS or a browser themselves:
//! they call the [`Platform`] the shell passed to [`crate::start`], and hear about the device
//! through [`send`].
//!
//! Answers come through a [`Reply`], so a shell can take its time (a camera screen, a file
//! picker) without holding anything up. Dropping the sending half means "cancelled".

use futures::channel::oneshot;
use gpui_kit::{App, Global};
use mothr_core::NotifyStyle;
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

    /// A notification can ring like a call here. The preview shows the phone's screens.
    pub fn can_ring(self) -> bool {
        matches!(self, Self::Android | Self::Preview)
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

/// Whether the device shows the app's notifications.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Notifications {
    On,
    /// Not asked for, or turned off.
    Off,
    /// The user refused them, and only the browser's own settings can change that.
    Blocked,
    /// Not possible here, and why.
    Unavailable(&'static str),
}

/// What the system may keep from a ring (Android).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Permit {
    /// Showing over the lock screen.
    FullScreen,
    /// Staying connected while the phone saves battery.
    Battery,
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
    /// Whether the user has the app in front of them, and so reads what a chat on screen says.
    fn watched(&self) -> bool {
        true
    }
    /// How many chats wait for the user, for a badge.
    fn waiting(&self, _chats: usize) {}

    fn notifications(&self) -> Notifications {
        Notifications::Unavailable("This window shows no notifications.")
    }
    /// Turn them on, asking the user where the system wants that. How it went is in
    /// [`Platform::notifications`] once [`DeviceEvent::Resumed`] or [`DeviceEvent::Notifications`]
    /// comes.
    fn ask_notifications(&self) {}
    /// Turn them off again, where the app can (a browser).
    fn stop_notifications(&self) {}
    /// Show one now, to see and hear what it is like.
    fn try_notification(&self, _: NotifyStyle) {}
    /// What the user still has to allow for a ring to come through.
    fn missing_permits(&self) -> Vec<Permit> {
        vec![]
    }
    fn ask_permit(&self, _: Permit) {}
    /// The system's page where the ringtone is chosen.
    fn choose_ringtone(&self, _on_silent: bool) {}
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
    /// [`Platform::watched`] says yes again.
    Watched,
    /// The app left the screen.
    Paused,
    /// [`Platform::notifications`] says something else than before.
    Notifications,
    /// Something the user asked the device for didn't work.
    Failed(String),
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
