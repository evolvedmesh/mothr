//! Getting the screen's pixels, as each system lets a program have them:
//!
//! | | how | asks the user |
//! | --- | --- | --- |
//! | Windows | DXGI desktop duplication (xcap) | no |
//! | macOS | ScreenCaptureKit (xcap) | Screen Recording, once |
//! | X11 | the X server's image of the root window (xcap) | no |
//! | Hyprland, sway and other wlroots compositors | wlr-screencopy ([`crate::wlr`]) | no |
//! | GNOME, KDE and other Wayland desktops | the desktop portal over PipeWire ([`crate::portal`]) | once (then a restore token) |

use std::time::Duration;

#[cfg(feature = "capture")]
pub use sources::{displays, open};

/// One captured picture, tightly packed, four bytes a pixel.
pub struct Frame {
    pub width: u32,
    pub height: u32,
    pub data: Vec<u8>,
    /// Blue first (BGRA) rather than red first (RGBA).
    pub bgra: bool,
}

/// Where the captured picture is on the host's desktop, in the units the system's pointer uses:
/// the viewer's mouse lands at `x + fx * width`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Area {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
}

/// A running capture.
pub trait Source: Send {
    /// The next picture, waiting at most `timeout`; `None` when nothing changed in that time.
    fn next(&mut self, timeout: Duration) -> anyhow::Result<Option<Frame>>;
    fn area(&self) -> Area;
}

/// How screens are captured here, or why they can't be.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Backend {
    Xcap,
    #[cfg(target_os = "linux")]
    Wlroots,
    #[cfg(target_os = "linux")]
    Portal,
}

impl Backend {
    /// The one for this session.
    pub fn current() -> Result<Self, String> {
        #[cfg(target_os = "linux")]
        {
            let wayland = std::env::var_os("WAYLAND_DISPLAY").is_some_and(|v| !v.is_empty()) || std::env::var("XDG_SESSION_TYPE").is_ok_and(|t| t == "wayland");
            if wayland {
                return Ok(if crate::wlr::available() { Backend::Wlroots } else { Backend::Portal });
            }
            if std::env::var_os("DISPLAY").is_none_or(|v| v.is_empty()) {
                return Err("No display to share: this computer has no graphical session (start Mothr from its desktop).".into());
            }
        }
        Ok(Backend::Xcap)
    }

    /// What the settings say about it.
    pub fn describe(self) -> String {
        match self {
            Backend::Xcap if cfg!(windows) => "Windows desktop duplication".into(),
            Backend::Xcap if cfg!(target_os = "macos") => "ScreenCaptureKit".into(),
            Backend::Xcap => "X11".into(),
            #[cfg(target_os = "linux")]
            Backend::Wlroots => match crate::display::Compositor::current() {
                Some(c) => format!("{} screencopy", c.name()),
                None => "wlroots screencopy".into(),
            },
            #[cfg(target_os = "linux")]
            Backend::Portal => {
                let desktop = std::env::var("XDG_CURRENT_DESKTOP").unwrap_or_default();
                if desktop.is_empty() { "the desktop portal".into() } else { format!("the desktop portal ({desktop})") }
            }
        }
    }
}

/// The capturing itself, in the desktop app's stream process.
#[cfg(feature = "capture")]
mod sources {
    use super::*;
    use anyhow::{Context as _, bail};
    #[cfg(not(any(windows, target_os = "macos")))]
    use std::time::Instant;

    /// Start capturing the display named `display` (the first, or the primary, when `None`),
    /// at up to `fps` pictures a second.
    pub fn open(backend: Backend, display: Option<&str>, fps: u32) -> anyhow::Result<Box<dyn Source>> {
        match backend {
            Backend::Xcap => xcap_source(display, fps),
            #[cfg(target_os = "linux")]
            Backend::Wlroots => Ok(Box::new(crate::wlr::Screencopy::open(display, fps)?)),
            #[cfg(target_os = "linux")]
            Backend::Portal => bail!("the portal is opened with its input (portal::Session)"),
        }
    }

    /// The names of the displays here, for the settings.
    pub fn displays() -> Vec<String> {
        match Backend::current() {
            #[cfg(target_os = "linux")]
            Ok(Backend::Wlroots) => crate::wlr::outputs().unwrap_or_default(),
            Ok(Backend::Xcap) => xcap::Monitor::all().map(|ms| ms.iter().filter_map(|m| m.name().ok()).collect()).unwrap_or_default(),
            _ => vec![],
        }
    }

    fn pick_monitor(display: Option<&str>) -> anyhow::Result<xcap::Monitor> {
        let all = xcap::Monitor::all().context("couldn't list the displays")?;
        if let Some(name) = display
            && let Some(m) = all.iter().find(|m| m.name().is_ok_and(|n| n == name) || m.friendly_name().is_ok_and(|n| n == name))
        {
            return Ok(m.clone());
        }
        let primary = all.iter().find(|m| m.is_primary().unwrap_or(false)).cloned();
        primary.or_else(|| all.into_iter().next()).context("this computer has no display to share")
    }

    fn monitor_area(m: &xcap::Monitor) -> anyhow::Result<Area> {
        Ok(Area { x: m.x()?, y: m.y()?, width: m.width()?, height: m.height()? })
    }

    #[cfg(any(windows, target_os = "macos"))]
    fn xcap_source(display: Option<&str>, fps: u32) -> anyhow::Result<Box<dyn Source>> {
        use xcap::{FrameReceiver, VideoRecorderOptions};
        struct Recorder {
            recorder: xcap::VideoRecorder,
            frames: FrameReceiver,
            area: Area,
        }
        // xcap's types hold OS handles that are only used from the capture thread.
        unsafe impl Send for Recorder {}
        impl Source for Recorder {
            fn next(&mut self, timeout: Duration) -> anyhow::Result<Option<Frame>> {
                use std::sync::mpsc::RecvTimeoutError;
                match self.frames.recv_timeout(timeout) {
                    Ok(f) if !f.raw.is_empty() => Ok(Some(Frame { width: f.width, height: f.height, data: f.raw, bgra: false })),
                    Ok(_) | Err(RecvTimeoutError::Timeout) => Ok(None),
                    Err(RecvTimeoutError::Disconnected) => bail!("the system stopped the capture"),
                }
            }
            fn area(&self) -> Area {
                self.area
            }
        }
        impl Drop for Recorder {
            fn drop(&mut self) {
                let _ = self.recorder.stop();
            }
        }
        let monitor = pick_monitor(display)?;
        let area = monitor_area(&monitor)?;
        let options = VideoRecorderOptions::default().fps(fps).captures_cursor(true).excludes_own_windows(false).channel_capacity(1);
        let (recorder, frames) = monitor.video_recorder_with_options(options).map_err(|e| anyhow::anyhow!("couldn't capture the screen: {e}"))?;
        recorder.start().map_err(|e| anyhow::anyhow!("couldn't capture the screen: {e}"))?;
        Ok(Box::new(Recorder { recorder, frames, area }))
    }

    /// X11: the root window's image, as often as asked.
    #[cfg(not(any(windows, target_os = "macos")))]
    fn xcap_source(display: Option<&str>, fps: u32) -> anyhow::Result<Box<dyn Source>> {
        struct Poll {
            monitor: xcap::Monitor,
            area: Area,
            every: Duration,
            last: Option<Instant>,
        }
        impl Source for Poll {
            fn next(&mut self, timeout: Duration) -> anyhow::Result<Option<Frame>> {
                if let Some(last) = self.last {
                    let due = last + self.every;
                    let now = Instant::now();
                    if due > now {
                        if due - now > timeout {
                            std::thread::sleep(timeout);
                            return Ok(None);
                        }
                        std::thread::sleep(due - now);
                    }
                }
                self.last = Some(Instant::now());
                let image = self.monitor.capture_image().map_err(|e| anyhow::anyhow!("couldn't capture the screen: {e}"))?;
                let (width, height) = image.dimensions();
                Ok(Some(Frame { width, height, data: image.into_raw(), bgra: false }))
            }
            fn area(&self) -> Area {
                self.area
            }
        }
        let monitor = pick_monitor(display)?;
        let area = monitor_area(&monitor)?;
        Ok(Box::new(Poll { monitor, area, every: Duration::from_secs_f64(1.0 / fps.clamp(1, 240) as f64), last: None }))
    }
}
