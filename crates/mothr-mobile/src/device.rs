//! `mothr_pocket`'s [`Platform`] on top of the Kotlin shell.

use crate::bridge::{self, Buzz, Device, InstallOutcome, SharedFile, Updater, shell};
use crate::{background, saved};
use futures::channel::oneshot;
use gpui_kit::{App, ClipboardItem};
use mothr_core::NotifyStyle;
use mothr_pocket::platform::{File, Haptic, Kind, Notifications, Permit, Platform, Reply, Update};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicI8, Ordering};

impl From<File> for SharedFile {
    fn from(f: File) -> Self {
        Self { name: f.name, mime: f.mime, bytes: f.bytes }
    }
}

impl From<SharedFile> for File {
    fn from(f: SharedFile) -> Self {
        Self { name: f.name, mime: f.mime, bytes: f.bytes }
    }
}

/// Icons for the system bars over a dark or a light app; only a change reaches the shell.
pub fn set_dark(dark: bool) {
    static LAST: AtomicI8 = AtomicI8::new(-1);
    if LAST.swap(dark as i8, Ordering::Relaxed) == dark as i8 {
        return;
    }
    device().set_dark(dark);
    #[cfg(target_os = "ios")]
    gpui_mobile::set_system_chrome(&gpui_mobile::SystemChromeStyle {
        status_bar_style: if dark { gpui_mobile::StatusBarContentStyle::Light } else { gpui_mobile::StatusBarContentStyle::Dark },
        ..Default::default()
    });
}

fn device() -> &'static dyn Device {
    &*shell().device
}

/// Run something that waits for the user or the network away from the UI. `None` drops the reply,
/// which means "cancelled".
fn wait<T: Send + 'static>(work: impl FnOnce() -> Option<T> + Send + 'static) -> Reply<T> {
    let (tx, rx) = oneshot::channel();
    std::thread::spawn(move || {
        if let Some(answer) = work() {
            let _ = tx.send(answer);
        }
    });
    rx
}

pub struct Shell;

impl Platform for Shell {
    fn kind(&self) -> Kind {
        if cfg!(target_os = "ios") { Kind::Ios } else { Kind::Android }
    }

    fn version(&self) -> String {
        device().version()
    }

    fn load(&self) -> Option<String> {
        saved::read()
    }

    fn save(&self, state: &str) {
        saved::write(state);
        background::reload();
    }

    fn copy(&self, text: &str, cx: &mut App) {
        cx.write_to_clipboard(ClipboardItem::new_string(text.to_string()));
    }

    fn open_url(&self, url: &str, _: &mut App) {
        // The address may come from an agent: only web pages, never another app's scheme.
        if url.starts_with("https://") || url.starts_with("http://") {
            device().open_url(url.to_string());
        }
    }

    fn share_text(&self, text: &str) {
        device().share_text(text.to_string());
    }

    fn share_file(&self, file: File) {
        std::thread::spawn(move || device().share_file(file.into()));
    }

    fn save_file(&self, file: File) {
        std::thread::spawn(move || device().save_file(file.into()));
    }

    fn show_page(&self, title: &str, file: File) {
        let title = title.to_string();
        std::thread::spawn(move || device().show_page(title, file.into()));
    }

    fn scan_code(&self) -> Option<Reply<String>> {
        device().can_scan().then(|| wait(|| device().scan()))
    }

    fn pick_files(&self, images_only: bool) -> Reply<Vec<File>> {
        wait(move || Some(device().pick_files(images_only).into_iter().map(Into::into).collect()))
    }

    fn haptic(&self, haptic: Haptic) {
        device().haptic(match haptic {
            Haptic::Tick => Buzz::Tick,
            Haptic::Success => Buzz::Success,
            Haptic::Warning => Buzz::Warning,
        });
    }

    fn can_go_back(&self, on: bool) {
        device().back_inside(on);
    }

    fn waiting(&self, chats: usize) {
        background::badge(chats);
    }

    fn notifications(&self) -> Notifications {
        if device().notifications_allowed() { Notifications::On } else { Notifications::Off }
    }

    fn ask_notifications(&self) {
        // Asked again, the system would only show its settings.
        if !device().notifications_allowed() {
            device().ask_notifications();
        }
    }

    fn try_notification(&self, style: NotifyStyle) {
        std::thread::spawn(move || background::try_out(style));
    }

    fn missing_permits(&self) -> Vec<Permit> {
        device()
            .missing_permits()
            .into_iter()
            .map(|p| match p {
                bridge::Permit::FullScreen => Permit::FullScreen,
                bridge::Permit::Battery => Permit::Battery,
            })
            .collect()
    }

    fn ask_permit(&self, permit: Permit) {
        device().ask_permit(match permit {
            Permit::FullScreen => bridge::Permit::FullScreen,
            Permit::Battery => bridge::Permit::Battery,
        });
    }

    fn choose_ringtone(&self, on_silent: bool) {
        device().choose_ringtone(on_silent);
    }

    fn stay_connected(&self, on: bool) {
        background::set_enabled(on);
    }

    fn check_update(&self) -> Option<Reply<Result<Option<Update>, String>>> {
        let updater = shell().updater.as_deref()?;
        Some(wait(move || Some(check(updater).map_err(|e| format!("{e:#}")))))
    }

    fn download_update(&self, update: &Update) -> Reply<Result<(), String>> {
        let version = update.version.clone();
        wait(move || Some(download(shell().updater.as_deref()?, &version).map(|_| ()).map_err(|e| format!("{e:#}"))))
    }

    fn install_update(&self, update: &Update) -> Reply<Result<(), String>> {
        let version = update.version.clone();
        wait(move || {
            let updater = shell().updater.as_deref()?;
            // Here already, unless the system cleared the cache since.
            match download(updater, &version).map(|apk| updater.install(apk)) {
                Ok(InstallOutcome::Installed) => Some(Ok(())),
                Ok(InstallOutcome::Cancelled) => None,
                Ok(InstallOutcome::Failed { reason }) => Some(Err(reason)),
                Err(e) => Some(Err(format!("{e:#}"))),
            }
        })
    }
}

fn releases<T>(updater: &dyn Updater, ask: impl AsyncFnOnce(mothr_update::Client) -> anyhow::Result<T>) -> anyhow::Result<T> {
    let agent = format!("mothr-android/{}", env!("CARGO_PKG_VERSION"));
    let client = match updater.api() {
        Some(api) => mothr_update::Client::with_api(&agent, api),
        None => mothr_update::Client::new(&agent),
    }?;
    tokio::runtime::Builder::new_current_thread().enable_all().build()?.block_on(ask(client))
}

/// The newest stable release, if it is newer than this app and has a build for this device.
fn check(updater: &dyn Updater) -> anyhow::Result<Option<Update>> {
    let current = device().version();
    clear_installed(&PathBuf::from(updater.folder()), &current);
    let release = releases(updater, async |c| c.latest().await)?;
    if !release.is_newer_than(&current) {
        return Ok(None);
    }
    Ok(release.asset(&mothr_update::android_asset(&release.version, &updater.abi())).map(|apk| Update {
        version: release.version.to_string(),
        notes: release.url.clone(),
        size: apk.size,
        downloaded: apk_path(updater, &release.version).is_file(),
    }))
}

fn apk_path(updater: &dyn Updater, version: &semver::Version) -> PathBuf {
    PathBuf::from(updater.folder()).join(format!("mothr-{version}.apk"))
}

/// Delete the downloads that aren't newer than the app: they are installed.
fn clear_installed(folder: &Path, current: &str) {
    let Ok(current) = semver::Version::parse(current) else { return };
    for file in std::fs::read_dir(folder).into_iter().flatten().flatten() {
        let name = file.file_name().to_string_lossy().into_owned();
        let version = name.strip_prefix("mothr-").and_then(|n| n.strip_suffix(".apk")).and_then(|v| semver::Version::parse(v).ok());
        if version.is_none_or(|v| v <= current) {
            let _ = std::fs::remove_file(file.path());
        }
    }
}

/// The release's APK, checked against its checksums. One that is there already was checked then.
fn download(updater: &dyn Updater, version: &str) -> anyhow::Result<String> {
    let folder = PathBuf::from(updater.folder());
    let apk = apk_path(updater, &semver::Version::parse(version)?);
    if !apk.is_file() {
        // Only the newest download is worth keeping.
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(&folder)?;
        releases(updater, async |c| {
            let release = c.latest().await?;
            anyhow::ensure!(release.version.to_string() == version, "Mothr {version} is no longer the newest release");
            c.download_verified(&release, &mothr_update::android_asset(&release.version, &updater.abi()), &apk).await
        })?;
    }
    Ok(apk.to_string_lossy().into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_newer_downloads_are_kept() {
        let folder = std::env::temp_dir().join(format!("mothr-updates-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        for name in ["mothr-0.6.0.apk", "mothr-0.7.0.apk", "mothr-0.7.0-dev.2.apk", "mothr-0.8.0.apk", "mothr-0.8.0.part"] {
            std::fs::write(folder.join(name), "x").unwrap();
        }
        clear_installed(&folder, "0.7.0");
        let left: Vec<_> = std::fs::read_dir(&folder).unwrap().map(|f| f.unwrap().file_name().into_string().unwrap()).collect();
        std::fs::remove_dir_all(&folder).unwrap();
        assert_eq!(left, ["mothr-0.8.0.apk"]);
    }
}
