//! Whether the user is here: Mothr is in front, they used it a moment ago, and the computer isn't
//! locked. While they are, phones and browsers keep quiet ([`mothr_core::Desk`]), and the hubs hear
//! of it from [`crate::alerts`].

use gpui_kit::App;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

/// A look at another app isn't leaving.
const GLANCE: Duration = Duration::from_secs(10);

pub struct Presence {
    /// The last key or mouse movement in Mothr.
    used: Instant,
    /// When Mothr was last the app in front.
    front: Instant,
    locked: Arc<AtomicBool>,
    /// MOTHR_DEV_AWAY: as if the user were always in another app.
    dev_away: bool,
}

/// Where the user is, or how long ago they were last here.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Whereabouts {
    Here,
    Away(Duration),
}

impl Presence {
    pub fn new(cx: &App) -> Self {
        let locked = Arc::new(AtomicBool::new(false));
        #[cfg(target_os = "linux")]
        cx.background_executor()
            .spawn({
                let locked = locked.clone();
                async move {
                    if let Err(e) = linux::watch_lock(&locked).await {
                        tracing::debug!("can't tell whether the screen is locked: {e}");
                    }
                }
            })
            .detach();
        // Elsewhere the lock screen takes the focus, as it does here on Wayland.
        #[cfg(not(target_os = "linux"))]
        let _ = cx;
        let now = Instant::now();
        Self { used: now, front: now, locked, dev_away: std::env::var_os("MOTHR_DEV_AWAY").is_some() }
    }

    pub fn used(&mut self) {
        self.used = Instant::now();
    }

    /// Mothr is the app in front of the user now.
    pub fn in_front(&self, cx: &App) -> bool {
        !self.dev_away && cx.active_window().is_some() && !self.locked.load(Ordering::Relaxed)
    }

    pub fn look(&mut self, idle_after: Duration, cx: &App) -> Whereabouts {
        let now = Instant::now();
        if self.dev_away {
            return Whereabouts::Away(Duration::ZERO);
        }
        if cx.active_window().is_some() {
            self.front = now;
        }
        whereabouts(now - self.used, now - self.front, self.locked.load(Ordering::Relaxed), idle_after)
    }
}

fn whereabouts(unused: Duration, behind: Duration, locked: bool, idle_after: Duration) -> Whereabouts {
    if unused >= idle_after {
        Whereabouts::Away(unused)
    } else if locked || behind >= GLANCE {
        Whereabouts::Away(behind)
    } else {
        Whereabouts::Here
    }
}

#[cfg(target_os = "linux")]
mod linux {
    use futures::StreamExt as _;
    use std::sync::atomic::{AtomicBool, Ordering};
    use zbus::{Connection, Proxy};

    /// logind knows, when the desktop tells it, which GNOME, KDE and most lock screens do.
    pub async fn watch_lock(locked: &AtomicBool) -> zbus::Result<()> {
        let bus = Connection::system().await?;
        // "auto": the user's session on the screen, also for an app started outside of it.
        let session = Proxy::new(&bus, "org.freedesktop.login1", "/org/freedesktop/login1/session/auto", "org.freedesktop.login1.Session").await?;
        // Its signals come from the session's own path.
        let id: String = session.get_property("Id").await?;
        let manager = Proxy::new(&bus, "org.freedesktop.login1", "/org/freedesktop/login1", "org.freedesktop.login1.Manager").await?;
        let path: zbus::wire::OwnedObjectPath = manager.call("GetSession", &(id,)).await?;
        let session = Proxy::new(&bus, "org.freedesktop.login1", path, "org.freedesktop.login1.Session").await?;
        let mut changes = session.receive_property_changed::<bool>("LockedHint").await;
        while let Some(change) = changes.next().await {
            if let Ok(on) = change.get().await {
                locked.store(on, Ordering::Relaxed);
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::{Whereabouts::*, whereabouts};
    use std::time::Duration;

    #[test]
    fn here_means_in_front_used_and_unlocked() {
        let s = Duration::from_secs;
        let at = |unused, behind, locked| whereabouts(s(unused), s(behind), locked, s(120));
        assert_eq!(at(30, 0, false), Here);
        // A glance at another app, and staying there.
        assert_eq!(at(30, 5, false), Here);
        assert_eq!(at(30, 12, false), Away(s(12)));
        // Locked counts at once, and so does nobody touching anything.
        assert_eq!(at(5, 0, true), Away(s(0)));
        assert_eq!(at(130, 0, false), Away(s(130)));
    }
}
