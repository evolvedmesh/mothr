//! A viewer's own copy of a shell's screen, fed with the shell's raw output.
//!
//! The desktop runs its terminal view on a [`Mirror`]: it paints the emulator exactly as it did
//! when the shell ran in the same process, and a link to the hub (see `apps/desktop`) feeds it
//! the bytes the hub's emulator was fed. Answers to what programs ask the terminal (cursor
//! position, colors) are the hub's job, so the mirror ignores those requests; so it does text
//! a program put on the clipboard while the replay catches up.

use crate::stream::Chunk;
use crate::{Events, Listener, SharedTerm, Size};
use alacritty_terminal::event::Event as TermEvent;
use alacritty_terminal::sync::FairMutex;
use alacritty_terminal::term::{Config, Term};
use alacritty_terminal::vte::ansi::Processor;
use parking_lot::Mutex;
use std::sync::Arc;
use tokio::sync::{broadcast, watch};

const SCROLLBACK: usize = 10_000;

struct Inner {
    term: Option<SharedTerm>,
    size: Option<(u16, u16)>,
    title: Option<String>,
    exited: Option<String>,
    /// Catching up with a replay: old clipboard requests must not reach the clipboard.
    replaying: bool,
}

/// The emulator a viewer paints from.
pub struct Mirror {
    inner: Mutex<Inner>,
    /// Apart from `inner`: the emulator reports to `on_event` while it parses.
    parser: Mutex<Processor>,
    changed: watch::Sender<u64>,
    clipboard: broadcast::Sender<String>,
}

impl Events for Mirror {
    fn on_event(&self, _run: u64, event: TermEvent) {
        // Runs on whoever feeds the mirror, with the emulator locked: it only notes things.
        match event {
            TermEvent::Title(t) => self.inner.lock().title = Some(t).filter(|t| !t.trim().is_empty()),
            TermEvent::ResetTitle => self.inner.lock().title = None,
            TermEvent::ClipboardStore(_, text) if !self.inner.lock().replaying => {
                let _ = self.clipboard.send(text);
            }
            _ => {}
        }
    }
}

impl Mirror {
    pub fn new() -> Arc<Self> {
        Arc::new(Self {
            inner: Mutex::new(Inner { term: None, size: None, title: None, exited: None, replaying: false }),
            parser: Mutex::new(Processor::default()),
            changed: watch::channel(0).0,
            clipboard: broadcast::channel(8).0,
        })
    }

    /// The emulator, once the shell has started.
    pub fn term(&self) -> Option<SharedTerm> {
        self.inner.lock().term.clone()
    }

    pub fn title(&self) -> Option<String> {
        self.inner.lock().title.clone()
    }

    /// Why the shell isn't running; None while it runs.
    pub fn exited(&self) -> Option<String> {
        self.inner.lock().exited.clone()
    }

    pub fn set_exited(&self, exited: Option<String>) {
        let mut inner = self.inner.lock();
        if inner.exited != exited {
            inner.exited = exited;
            drop(inner);
            self.touch();
        }
    }

    /// The grid size the shell has now.
    pub fn size(&self) -> Option<(u16, u16)> {
        self.inner.lock().size
    }

    /// Wakes whenever the screen, the title or the running state changes.
    pub fn subscribe(&self) -> watch::Receiver<u64> {
        self.changed.subscribe()
    }

    pub fn clipboard_requests(&self) -> broadcast::Receiver<String> {
        self.clipboard.subscribe()
    }

    fn touch(&self) {
        self.changed.send_modify(|n| *n = n.wrapping_add(1));
    }

    /// Feed what the hub sent. `replay` is the catch-up on attaching: it ends with one wake-up
    /// instead of one per piece.
    pub fn apply_all(self: &Arc<Self>, chunks: impl IntoIterator<Item = Chunk>, replay: bool) {
        self.inner.lock().replaying = replay;
        for chunk in chunks {
            self.apply_one(chunk);
            if !replay {
                self.touch();
            }
        }
        self.inner.lock().replaying = false;
        if replay {
            self.touch();
        }
    }

    pub fn apply(self: &Arc<Self>, chunk: Chunk) {
        self.apply_all([chunk], false);
    }

    fn apply_one(self: &Arc<Self>, chunk: Chunk) {
        let mut inner = self.inner.lock();
        match chunk {
            Chunk::Reset { cols, rows } => {
                let sink: Arc<dyn Events> = self.clone();
                let listener = Listener::new(Arc::downgrade(&sink), 0);
                let size = Size { cols: cols as usize, rows: rows as usize };
                let config = Config { scrolling_history: SCROLLBACK, ..Default::default() };
                inner.term = Some(Arc::new(FairMutex::new(Term::new(config, &size, listener))));
                *self.parser.lock() = Processor::default();
                inner.size = Some((cols, rows));
                inner.title = None;
                inner.exited = None;
            }
            Chunk::Resize { cols, rows } => {
                if let Some(term) = &inner.term {
                    term.lock().resize(Size { cols: cols as usize, rows: rows as usize });
                    inner.size = Some((cols, rows));
                }
            }
            Chunk::Data(bytes) => {
                let Some(term) = inner.term.clone() else { return };
                drop(inner);
                self.parser.lock().advance(&mut *term.lock(), &bytes);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alacritty_terminal::grid::Dimensions as _;
    use alacritty_terminal::index::{Column, Line};

    fn row(mirror: &Mirror, line: i32) -> String {
        let term = mirror.term().unwrap();
        let term = term.lock();
        (0..term.columns()).map(|c| term.grid()[Line(line)][Column(c)].c).collect::<String>().trim_end().to_string()
    }

    #[test]
    fn it_shows_what_the_shell_wrote() {
        let m = Mirror::new();
        m.apply_all([Chunk::Reset { cols: 20, rows: 4 }, Chunk::Data(b"hello\r\n\x1b[1mworld\x1b[0m".to_vec())], true);
        assert_eq!((row(&m, 0), row(&m, 1)), ("hello".to_string(), "world".to_string()));
        assert_eq!(m.size(), Some((20, 4)));
        m.apply(Chunk::Resize { cols: 30, rows: 6 });
        assert_eq!(m.size(), Some((30, 6)));
        assert_eq!(m.term().unwrap().lock().screen_lines(), 6);
    }

    #[test]
    fn scrollback_is_kept_and_a_restart_clears_it() {
        let m = Mirror::new();
        let lines: String = (0..50).map(|i| format!("line {i}\r\n")).collect();
        m.apply_all([Chunk::Reset { cols: 20, rows: 5 }, Chunk::Data(lines.into_bytes())], true);
        assert_eq!(m.term().unwrap().lock().history_size(), 46);
        m.apply(Chunk::Reset { cols: 20, rows: 5 });
        assert_eq!(m.term().unwrap().lock().history_size(), 0);
    }

    #[test]
    fn the_title_follows_the_shell_and_old_clipboard_requests_stay_put() {
        let m = Mirror::new();
        let mut clipboard = m.clipboard_requests();
        // OSC 0 sets the title; OSC 52 asks for text to go on the clipboard ("hi").
        let osc = b"\x1b]0;my shell\x07\x1b]52;c;aGk=\x07".to_vec();
        m.apply_all([Chunk::Reset { cols: 20, rows: 4 }, Chunk::Data(osc.clone())], true);
        assert_eq!(m.title().as_deref(), Some("my shell"));
        assert!(clipboard.try_recv().is_err(), "a replayed request is stale");
        m.apply(Chunk::Data(osc));
        assert_eq!(clipboard.try_recv().unwrap(), "hi");
    }
}
