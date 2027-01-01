//! What the Kotlin shell and this library say to each other.
//!
//! What the shell does for the app are the foreign traits, handed over with [`install`] before
//! anything else runs (`Application.onCreate` on Android, the app delegate on iOS). What it tells
//! the app are the plain functions. Both may be called from any thread.

use crate::background;
use mothr_pocket::platform::{self, DeviceEvent, Insets};
use std::collections::HashMap;
use std::sync::{Arc, OnceLock};

/// A file on its way in or out.
#[derive(Debug, Clone, uniffi::Record)]
pub struct SharedFile {
    pub name: String,
    pub mime: String,
    pub bytes: Vec<u8>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum Buzz {
    Tick,
    Success,
    Warning,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum Permit {
    /// Showing over the lock screen.
    FullScreen,
    /// Staying connected while the phone saves battery.
    Battery,
}

/// The device. Calls return at once unless they say they wait; those are made on threads of
/// their own.
#[uniffi::export(with_foreign)]
pub trait Device: Send + Sync {
    /// The app's version, as the system knows it.
    fn version(&self) -> String;

    /// Storage other apps can't read. It holds pairing tokens.
    fn read(&self, key: String) -> Option<String>;
    fn write(&self, key: String, value: String);
    /// What the app stored before its screens were rewritten, or nothing once that is taken over.
    fn legacy(&self) -> HashMap<String, String>;
    fn forget_legacy(&self);

    /// A web page in the browser.
    fn open_url(&self, url: String);
    fn share_text(&self, text: String);
    fn share_file(&self, file: SharedFile);
    /// Ask where to save the file, save it, and say how it went.
    fn save_file(&self, file: SharedFile);
    /// A web page or a PDF full screen.
    fn show_page(&self, title: String, file: SharedFile);

    fn can_scan(&self) -> bool;
    /// Waits for a QR code; nothing when the user leaves the camera.
    fn scan(&self) -> Option<String>;
    /// Waits for the user's choice.
    fn pick_files(&self, images_only: bool) -> Vec<SharedFile>;

    fn haptic(&self, kind: Buzz);
    fn notifications_allowed(&self) -> bool;
    fn ask_notifications(&self);
    /// What the user still has to allow for a ring to come through (Android).
    fn missing_permits(&self) -> Vec<Permit>;
    /// The system's page or question for it.
    fn ask_permit(&self, permit: Permit);
    /// The system's page for the sound and vibration of a ring.
    fn choose_ringtone(&self, on_silent: bool);
    /// Keep the process alive while the app is off the screen, or stop doing so.
    fn keep_alive(&self, on: bool);
    /// Whether the system's Back has somewhere to go in the app. When not, Android leaves the app
    /// itself, and can show what is behind it while the finger moves.
    fn back_inside(&self, on: bool);
    /// Icons for the system bars over a dark or a light app.
    fn set_dark(&self, dark: bool);
}

/// A reply that can be given from the notification.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct NoticeReply {
    pub label: String,
    pub allow: bool,
    /// For [`answer`].
    pub command: String,
}

/// What a notification is about, for its icon.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum NoticeLook {
    Permission,
    Question,
    Done,
    Failed,
    News,
}

/// Ringing like a call.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Record)]
pub struct Ring {
    /// How long the notification may wait for an answer before it starts.
    pub after_secs: u32,
    /// As loud as an alarm, when the phone is silenced too.
    pub on_silent: bool,
}

/// Something the user wants to hear about. The shell keeps `key`, `computer` and `chat` for
/// [`answer`] and [`open_chat`].
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct Notice {
    /// Showing another notice with this key replaces the first.
    pub key: String,
    pub computer: String,
    /// Empty when it is about none.
    pub chat: String,
    /// The web page about it. A tap opens it when there is no chat; otherwise a button does, which
    /// says `link`.
    pub url: Option<String>,
    pub link: Option<String>,
    pub look: NoticeLook,
    /// An agent can't go on without an answer.
    pub waiting: bool,
    /// Without a sound: the user knows about it.
    pub quiet: bool,
    pub ring: Option<Ring>,
    pub title: String,
    pub body: String,
    /// "Workstation · mothr · Fix the build".
    pub context: String,
    /// The agent's color, `0xRRGGBB`.
    pub color: u32,
    pub replies: Vec<NoticeReply>,
    pub updated_ms: i64,
}

#[uniffi::export(with_foreign)]
pub trait Notifier: Send + Sync {
    fn show(&self, notice: Notice);
    fn withdraw(&self, key: String);
    /// An answer given from a notification didn't arrive.
    fn failed(&self, reason: String);
    /// How many chats wait for the user, for the app's icon (iOS; Android counts notifications).
    fn badge(&self, chats: u32);
    /// One line for the "connected" notification (Android).
    fn status(&self, text: String);
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum InstallOutcome {
    /// Installed; the system replaces the running app.
    Installed,
    Cancelled,
    Failed { reason: String },
}

/// Installing Mothr's own releases, where no store does it (Android).
#[uniffi::export(with_foreign)]
pub trait Updater: Send + Sync {
    /// The device's ABI, as releases name their APKs.
    fn abi(&self) -> String;
    /// Another releases API to ask, for testing (debug builds only).
    fn api(&self) -> Option<String>;
    /// A folder to download to.
    fn folder(&self) -> String;
    /// Hand an APK to the system's installer and wait for the outcome.
    fn install(&self, apk: String) -> InstallOutcome;
}

pub(crate) struct Installed {
    pub device: Arc<dyn Device>,
    pub notifier: Arc<dyn Notifier>,
    pub updater: Option<Arc<dyn Updater>>,
}

static SHELL: OnceLock<Installed> = OnceLock::new();

pub(crate) fn shell() -> &'static Installed {
    SHELL.get().expect("the shell calls install first")
}

/// Hand over the device, then connect to the paired computers. Call once, before anything else.
#[uniffi::export]
pub fn install(device: Arc<dyn Device>, notifier: Arc<dyn Notifier>, updater: Option<Arc<dyn Updater>>) {
    #[cfg(target_os = "android")]
    android_logger::init_once(android_logger::Config::default().with_max_level(log::LevelFilter::Info).with_tag("mothr"));
    let _ = rustls::crypto::ring::default_provider().install_default();
    if SHELL.set(Installed { device, notifier, updater }).is_ok() {
        background::start();
    }
}

/// How much of each edge the system draws over, and the keyboard's height, in logical pixels.
#[uniffi::export]
pub fn set_insets(top: f32, right: f32, bottom: f32, left: f32, keyboard: f32) {
    platform::send(DeviceEvent::Insets(Insets { top, right, bottom, left, keyboard }));
}

/// The system's Back. `false`: nothing to go back to, leave the app.
#[uniffi::export]
pub fn back() -> bool {
    let inside = platform::can_go_back();
    if inside {
        platform::send(DeviceEvent::Back);
    }
    inside
}

#[uniffi::export]
pub fn open_link(link: String) {
    platform::send(DeviceEvent::Link(link));
}

/// A notification was tapped.
#[uniffi::export]
pub fn open_chat(computer: String, chat: String) {
    // Notifications name a computer without its token; the app knows it by its link.
    if let Some(link) = crate::saved::load().link_of(&computer) {
        platform::send(DeviceEvent::OpenChat { computer: link, chat });
    }
}

/// The app is on screen (again).
#[uniffi::export]
pub fn resumed() {
    background::screen(true);
    platform::send(DeviceEvent::Resumed);
}

/// Nothing of the app is on screen anymore.
#[uniffi::export]
pub fn paused() {
    platform::send(DeviceEvent::Paused);
    background::screen(false);
}

#[uniffi::export]
pub fn set_font_scale(scale: f32) {
    platform::send(DeviceEvent::FontScale(scale));
}

/// A reply was given from a notification. Waits until the computer has it; when that fails, the
/// [`Notifier`] says so.
#[uniffi::export]
pub fn answer(notice_key: String, computer: String, chat: String, command: String) {
    background::answer(&notice_key, &computer, &chat, &command);
}

/// The user went to see what a notification is about: it is read on every device. Waits for the
/// computer, as [`answer`] does.
#[uniffi::export]
pub fn seen(notice_key: String, computer: String) {
    background::seen(&notice_key, &computer);
}

/// "Disconnect" on the ongoing notification: stay away until the app is opened again.
#[uniffi::export]
pub fn disconnect_until_opened() {
    background::disconnect();
}

/// Look once for what needs the user (iOS background refresh). Waits up to `timeout_ms`.
#[uniffi::export]
pub fn check_once(timeout_ms: u64) {
    background::check_once(std::time::Duration::from_millis(timeout_ms));
}
