//! A shell that runs in the background hub, as the terminal view sees it.
//!
//! The hub owns the shell (so it survives the app closing, and the phone and web client see the
//! same one) and streams the bytes it writes. This keeps a [`Mirror`], the view's own emulator,
//! fed from that stream, so the view paints exactly as it would from a shell in this process.
//! Keystrokes and the size the view has room for go back over the same connection. When the
//! connection drops (the hub restarted, say) it attaches again and gets the replay.

use mothr_client::local::{Frame, HubClient};
use mothr_core::{AppCommand, TerminalId};
use mothr_terminal::{Chunk, Mirror, ResizeRequest, SharedTerm, StreamStatus};
use parking_lot::Mutex;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::{broadcast, mpsc, watch};

/// A new size isn't asked for again within this long: the hub's answer is on its way.
const ASK_AGAIN_AFTER: Duration = Duration::from_millis(400);

enum Out {
    Input(Vec<u8>),
    Resize(ResizeRequest),
}

pub struct RemoteTerminal {
    hub: Arc<HubClient>,
    id: Mutex<TerminalId>,
    cwd: PathBuf,
    mirror: Arc<Mirror>,
    out: mpsc::UnboundedSender<Out>,
    asked: Mutex<Option<((u16, u16), Instant)>>,
    task: tokio::task::JoinHandle<()>,
}

impl Drop for RemoteTerminal {
    fn drop(&mut self) {
        self.task.abort();
    }
}

impl RemoteTerminal {
    /// The terminal `id`, started in `cwd` if the hub doesn't have it running yet (an exited
    /// one starts again).
    pub fn open(hub: Arc<HubClient>, id: TerminalId, cwd: PathBuf) -> Arc<Self> {
        let mirror = Mirror::new();
        if let Err(e) = hub.dispatch(AppCommand::TerminalOpen { id, cwd: Some(cwd.clone()) }) {
            mirror.set_exited(Some(format!("Couldn't start a shell: {e:#}")));
        }
        let (out, out_rx) = mpsc::unbounded_channel();
        Arc::new_cyclic(|me| {
            let task = hub.runtime().spawn(follow(me.clone(), out_rx));
            Self { hub, id: Mutex::new(id), cwd, mirror, out, asked: Mutex::new(None), task }
        })
    }

    pub fn id(&self) -> TerminalId {
        *self.id.lock()
    }

    /// The draft this terminal was opened for became a chat: it's filed under the chat now.
    pub fn rekey(&self, chat: TerminalId) {
        let draft = std::mem::replace(&mut *self.id.lock(), chat);
        self.hub.rekey_terminal(draft, chat);
    }

    pub fn cwd(&self) -> &Path {
        &self.cwd
    }

    pub fn title(&self) -> Option<String> {
        self.mirror.title()
    }

    /// Why the shell isn't running; None while it runs.
    pub fn exited(&self) -> Option<String> {
        self.mirror.exited()
    }

    /// The emulator the shell's output is fed to.
    pub fn term(&self) -> Option<SharedTerm> {
        self.mirror.term()
    }

    pub fn size(&self) -> Option<(u16, u16)> {
        self.mirror.size()
    }

    /// Wakes whenever the screen, the title or the running state changes.
    pub fn subscribe(&self) -> watch::Receiver<u64> {
        self.mirror.subscribe()
    }

    pub fn clipboard_requests(&self) -> broadcast::Receiver<String> {
        self.mirror.clipboard_requests()
    }

    /// Start the shell again.
    pub fn restart(&self) {
        if let Err(e) = self.hub.dispatch(AppCommand::TerminalRestart { id: self.id() }) {
            self.mirror.set_exited(Some(format!("Couldn't start a shell: {e:#}")));
        }
    }

    /// End the shell and forget the terminal.
    pub fn close(&self) {
        let _ = self.hub.dispatch(AppCommand::TerminalClose { id: self.id() });
    }

    /// Type into the shell (text, or the escape sequences keys send).
    pub fn write(&self, bytes: impl Into<Vec<u8>>) {
        let _ = self.out.send(Out::Input(bytes.into()));
    }

    /// Fit the shell to the room this view has (`cell` is a cell's size in pixels, when known).
    pub fn resize(&self, cols: u16, rows: u16, cell: Option<(u16, u16)>) {
        let mut asked = self.asked.lock();
        if asked.is_some_and(|(size, at)| size == (cols, rows) && at.elapsed() < ASK_AGAIN_AFTER) {
            return;
        }
        *asked = Some(((cols, rows), Instant::now()));
        let _ = self.out.send(Out::Resize(ResizeRequest { cols, rows, cell }));
    }
}

/// Keep the mirror fed from the hub's stream, and send what the view says.
async fn follow(this: std::sync::Weak<RemoteTerminal>, mut out: mpsc::UnboundedReceiver<Out>) {
    let mut backoff = Duration::from_millis(200);
    loop {
        let Some(me) = this.upgrade() else { return };
        let (hub, mirror, route) = (me.hub.clone(), me.mirror.clone(), format!("/api/terminals/{}/stream", me.id()));
        drop(me);
        match hub.open_stream(&route).await {
            Ok(stream) => {
                backoff = Duration::from_millis(200);
                let (mut tx, mut rx) = stream.split();
                // The replay is binary frames up to the first text frame (the status).
                let (mut replay, mut replaying) = (Vec::new(), true);
                loop {
                    tokio::select! {
                        frame = rx.next() => match frame {
                            Some(Frame::Binary(bytes)) => match Chunk::decode(&bytes) {
                                Some(chunk) if replaying => replay.push(chunk),
                                Some(chunk) => mirror.apply(chunk),
                                None => {}
                            },
                            Some(Frame::Text(text)) => {
                                if replaying {
                                    replaying = false;
                                    mirror.apply_all(std::mem::take(&mut replay), true);
                                }
                                if let Ok(status) = serde_json::from_str::<StreamStatus>(&text) {
                                    mirror.set_exited(status.exited);
                                }
                            }
                            None => break,
                        },
                        sent = out.recv() => match sent {
                            Some(Out::Input(bytes)) => {
                                if !tx.binary(bytes).await {
                                    break;
                                }
                            }
                            Some(Out::Resize(r)) => {
                                if !tx.text(serde_json::to_string(&r).unwrap_or_default()).await {
                                    break;
                                }
                            }
                            None => return,
                        },
                    }
                }
            }
            Err(e) => tracing::debug!("terminal stream: {e:#}"),
        }
        if this.upgrade().is_none() {
            return;
        }
        tokio::time::sleep(backoff).await;
        backoff = (backoff * 2).min(Duration::from_secs(3));
    }
}
