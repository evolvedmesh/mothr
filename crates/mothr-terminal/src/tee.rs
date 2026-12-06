//! A pty that tells someone what it reads.
//!
//! `alacritty_terminal` reads the shell's output and parses it into its grid, and keeps the bytes
//! to itself. [`Tee`] wraps the pty it is given, so every chunk read on its way to the emulator
//! is also handed to a callback: the raw stream the hub replays to viewers.

use alacritty_terminal::event::{OnResize, WindowSize};
use alacritty_terminal::tty::{ChildEvent, EventedPty, EventedReadWrite};
use parking_lot::Mutex;
use polling::{Event, PollMode, Poller};
use std::io::{self, Read, Write};
use std::sync::Arc;

/// Called with each chunk read from the shell.
pub type Tap = Arc<dyn Fn(&[u8]) + Send + Sync>;

/// The pty `P`, with a tap on what is read from it.
pub struct Tee<P: EventedReadWrite> {
    inner: Arc<Mutex<P>>,
    reader: TeeReader<P>,
    writer: TeeWriter<P>,
}

pub struct TeeReader<P: EventedReadWrite> {
    inner: Arc<Mutex<P>>,
    tap: Tap,
}

pub struct TeeWriter<P: EventedReadWrite> {
    inner: Arc<Mutex<P>>,
}

impl<P: EventedReadWrite> Tee<P> {
    pub fn new(pty: P, tap: Tap) -> Self {
        let inner = Arc::new(Mutex::new(pty));
        Self { reader: TeeReader { inner: inner.clone(), tap }, writer: TeeWriter { inner: inner.clone() }, inner }
    }
}

impl<P: EventedReadWrite> Read for TeeReader<P> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let n = self.inner.lock().reader().read(buf)?;
        if n > 0 {
            (self.tap)(&buf[..n]);
        }
        Ok(n)
    }
}

impl<P: EventedReadWrite> Write for TeeWriter<P> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.inner.lock().writer().write(buf)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.inner.lock().writer().flush()
    }
}

impl<P: EventedReadWrite> EventedReadWrite for Tee<P> {
    type Reader = TeeReader<P>;
    type Writer = TeeWriter<P>;

    unsafe fn register(&mut self, poll: &Arc<Poller>, interest: Event, mode: PollMode) -> io::Result<()> {
        // SAFETY: the caller's promise (the pty outlives its registration) holds for the inner one too.
        unsafe { self.inner.lock().register(poll, interest, mode) }
    }

    fn reregister(&mut self, poll: &Arc<Poller>, interest: Event, mode: PollMode) -> io::Result<()> {
        self.inner.lock().reregister(poll, interest, mode)
    }

    fn deregister(&mut self, poll: &Arc<Poller>) -> io::Result<()> {
        self.inner.lock().deregister(poll)
    }

    fn reader(&mut self) -> &mut Self::Reader {
        &mut self.reader
    }

    fn writer(&mut self) -> &mut Self::Writer {
        &mut self.writer
    }
}

impl<P: EventedPty> EventedPty for Tee<P> {
    fn next_child_event(&mut self) -> Option<ChildEvent> {
        self.inner.lock().next_child_event()
    }
}

impl<P: EventedReadWrite + OnResize> OnResize for Tee<P> {
    fn on_resize(&mut self, size: WindowSize) {
        self.inner.lock().on_resize(size);
    }
}
