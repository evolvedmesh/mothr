//! Notifications in the system's own notification center.
//!
//! On Windows and macOS through GPUI. On Linux over D-Bus from here: GPUI can't take a notification
//! back there, and a request that was answered on the phone shouldn't stay up.

use gpui_kit::*;

pub struct Note {
    /// A newer note with the same tag takes its place.
    pub tag: String,
    pub title: String,
    pub body: String,
    /// The id and label of each button.
    pub actions: Vec<(String, String)>,
    /// Someone waits for an answer: it stays until it is dealt with. Only Linux can be told.
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    pub stays: bool,
}

/// A note was clicked, or one of its buttons.
pub struct Clicked {
    pub tag: String,
    pub action: Option<String>,
}

pub struct SystemNotes {
    #[cfg(target_os = "linux")]
    tx: async_channel::Sender<linux::Do>,
}

impl SystemNotes {
    /// The notes of this app, and what becomes of them. Once per app.
    pub fn new(cx: &mut App) -> (Self, async_channel::Receiver<Clicked>) {
        let (clicked, clicks) = async_channel::unbounded();
        #[cfg(target_os = "linux")]
        {
            let (tx, rx) = async_channel::unbounded();
            cx.background_executor()
                .spawn(async move {
                    if let Err(e) = linux::run(rx, clicked).await {
                        tracing::warn!("no system notifications: {e}");
                    }
                })
                .detach();
            (Self { tx }, clicks)
        }
        #[cfg(not(target_os = "linux"))]
        {
            // The component library listens for its own system notifications, which Mothr has none of.
            cx.on_system_notification_response(move |r, _| _ = clicked.try_send(Clicked { tag: r.tag.to_string(), action: r.action_id.map(|a| a.to_string()) }));
            (Self {}, clicks)
        }
    }

    pub fn show(&self, note: Note, cx: &App) {
        #[cfg(target_os = "linux")]
        {
            let _ = (self.tx.try_send(linux::Do::Show(note)), cx);
        }
        #[cfg(not(target_os = "linux"))]
        cx.show_system_notification(SystemNotification {
            tag: note.tag.into(),
            title: note.title.into(),
            body: note.body.into(),
            actions: note.actions.into_iter().map(|(id, label)| SystemNotificationAction { id: id.into(), label: label.into() }).collect(),
        });
    }

    pub fn withdraw(&self, tag: &str, cx: &App) {
        #[cfg(target_os = "linux")]
        {
            let _ = (self.tx.try_send(linux::Do::Withdraw(tag.to_string())), cx);
        }
        #[cfg(not(target_os = "linux"))]
        cx.dismiss_system_notification(tag);
    }
}

/// The freedesktop.org notifications interface.
#[cfg(target_os = "linux")]
mod linux {
    use super::{Clicked, Note};
    use futures::StreamExt as _;
    use std::collections::HashMap;
    use zbus::wire::Variant;
    use zbus::{Connection, Proxy};

    pub enum Do {
        Show(Note),
        Withdraw(String),
    }

    const NAME: &str = "org.freedesktop.Notifications";
    /// The button that is the note itself.
    const OPEN: &str = "default";
    /// Waits for the user, or as long as the desktop likes.
    const NEVER: i32 = 0;
    const USUAL: i32 = -1;

    /// The body may hold markup where the desktop says so; an agent's text is never meant as such.
    pub fn escape(text: &str) -> String {
        text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
    }

    pub async fn run(asked: async_channel::Receiver<Do>, clicked: async_channel::Sender<Clicked>) -> zbus::Result<()> {
        // Nothing connects before there is something to show.
        let Ok(mut first) = asked.recv().await.map(Some) else { return Ok(()) };
        let bus = Connection::session().await?;
        let notes = Proxy::new(&bus, NAME, "/org/freedesktop/Notifications", NAME).await?;
        // One stream for both: a click is followed at once by the note closing, and only in that
        // order is it still known which one was clicked.
        let mut signals = notes.receive_all_signals().await?.fuse();
        let able: Vec<String> = notes.call("GetCapabilities", &()).await.unwrap_or_default();
        let (markup, buttons) = (able.iter().any(|a| a == "body-markup"), able.iter().any(|a| a == "actions"));
        let mut up: HashMap<String, u32> = HashMap::new();
        let mut asked = Box::pin(asked).fuse();
        loop {
            let next = match first.take() {
                Some(ask) => Some(ask),
                None => futures::select! {
                    ask = asked.next() => match ask {
                        Some(ask) => Some(ask),
                        None => return Ok(()),
                    },
                    signal = signals.select_next_some() => {
                        let header = signal.header();
                        match header.member().map(|m| m.as_str()) {
                            Some("ActionInvoked") => {
                                if let Ok((id, action)) = signal.body().deserialize::<(u32, String)>()
                                    && let Some(tag) = up.iter().find(|(_, i)| **i == id).map(|(t, _)| t.clone())
                                {
                                    let _ = clicked.try_send(Clicked { tag, action: (action != OPEN).then_some(action) });
                                }
                            }
                            Some("NotificationClosed") => {
                                if let Ok((id, _why)) = signal.body().deserialize::<(u32, u32)>() {
                                    up.retain(|_, i| *i != id);
                                }
                            }
                            _ => {}
                        }
                        None
                    },
                },
            };
            match next {
                Some(Do::Show(note)) => {
                    let body = if markup { escape(&note.body) } else { note.body };
                    let mut actions = vec![OPEN, "Open"];
                    if buttons {
                        actions.extend(note.actions.iter().flat_map(|(id, label)| [id.as_str(), label.as_str()]));
                    } else {
                        actions.clear();
                    }
                    let mut hints = HashMap::from([("desktop-entry", Variant::from("dev.mothr.Mothr"))]);
                    if note.stays {
                        hints.insert("sound-name", Variant::from("message-new-instant"));
                    }
                    let replaces = up.get(&note.tag).copied().unwrap_or(0);
                    let wait = if note.stays { NEVER } else { USUAL };
                    let id = notes.call("Notify", &("Mothr", replaces, "dev.mothr.Mothr", note.title.as_str(), body.as_str(), actions, hints, wait)).await;
                    match id {
                        Ok(id) => _ = up.insert(note.tag, id),
                        Err(e) => tracing::warn!("couldn't show a notification: {e}"),
                    }
                }
                Some(Do::Withdraw(tag)) => {
                    if let Some(id) = up.remove(&tag)
                        && let Err(e) = notes.call::<_, _, ()>("CloseNotification", &(id,)).await
                    {
                        tracing::debug!("couldn't take a notification back: {e}");
                    }
                }
                None => {}
            }
        }
    }

    #[cfg(test)]
    mod tests {
        #[test]
        fn what_an_agent_says_is_never_markup() {
            assert_eq!(super::escape("Run `a && b <c>`?"), "Run `a &amp;&amp; b &lt;c&gt;`?");
        }
    }
}
