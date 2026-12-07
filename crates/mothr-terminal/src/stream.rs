//! The raw bytes of a shell, for viewers that run their own emulator.
//!
//! The hub keeps the last few megabytes a shell wrote ([`RawStream`]) and hands them, then
//! everything that follows, to whoever attaches ([`Replay`]). A viewer that feeds them to a
//! [`crate::Mirror`] of the same size ends up with the same screen, scrollback included, as
//! the hub's own emulator. Resizes and restarts travel in the stream, in order with the bytes,
//! so the viewer's emulator always has the size the shell had when it wrote them.

use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use std::collections::VecDeque;
use tokio::sync::broadcast;

/// What the replay keeps: older output is dropped (the shell's own emulator still has its
/// scrollback; this is what a viewer that attaches later can be shown).
const RING_BYTES: usize = 4 << 20;
/// Bytes read one after another are kept as one piece up to this size.
const MERGE_BYTES: usize = 32 << 10;

/// One piece of a shell's output.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Chunk {
    /// What the shell wrote.
    Data(Vec<u8>),
    /// The shell was given a new size (columns, rows).
    Resize { cols: u16, rows: u16 },
    /// A new shell started: forget everything before this, and begin at this size.
    Reset { cols: u16, rows: u16 },
}

impl Chunk {
    /// The bytes sent over a link: a tag, then the bytes or the size (two big-endian `u16`s).
    pub fn encode(&self) -> Vec<u8> {
        match self {
            Chunk::Data(bytes) => [&[0u8][..], bytes].concat(),
            Chunk::Resize { cols, rows } => size_frame(1, *cols, *rows),
            Chunk::Reset { cols, rows } => size_frame(2, *cols, *rows),
        }
    }

    pub fn decode(frame: &[u8]) -> Option<Self> {
        let (tag, rest) = frame.split_first()?;
        let size = |rest: &[u8]| Some((u16::from_be_bytes([*rest.first()?, *rest.get(1)?]), u16::from_be_bytes([*rest.get(2)?, *rest.get(3)?])));
        match tag {
            0 => Some(Chunk::Data(rest.to_vec())),
            1 => size(rest).map(|(cols, rows)| Chunk::Resize { cols, rows }),
            2 => size(rest).map(|(cols, rows)| Chunk::Reset { cols, rows }),
            _ => None,
        }
    }
}

fn size_frame(tag: u8, cols: u16, rows: u16) -> Vec<u8> {
    let mut frame = vec![tag];
    frame.extend(cols.to_be_bytes());
    frame.extend(rows.to_be_bytes());
    frame
}

/// What a viewer is told besides the bytes (a text frame, as JSON).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct StreamStatus {
    /// Why the shell isn't running; None while it runs.
    pub exited: Option<String>,
}

/// What a viewer asks of the shell's size (a text frame, as JSON).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResizeRequest {
    pub cols: u16,
    pub rows: u16,
    /// The size of a cell in pixels, when known.
    #[serde(default)]
    pub cell: Option<(u16, u16)>,
}

/// What an attaching viewer gets: the output so far, and then what comes next, with nothing in
/// between lost or repeated.
pub struct Replay {
    /// Starts with a [`Chunk::Reset`].
    pub chunks: Vec<Chunk>,
    pub live: broadcast::Receiver<Chunk>,
}

struct Ring {
    chunks: VecDeque<Chunk>,
    bytes: usize,
    /// The size at the start of `chunks`.
    base: (u16, u16),
    /// Which run of the shell this is; bytes from an earlier run are dropped.
    run: u64,
}

pub(crate) struct RawStream {
    ring: Mutex<Ring>,
    tx: broadcast::Sender<Chunk>,
}

impl RawStream {
    pub fn new() -> Self {
        Self { ring: Mutex::new(Ring { chunks: VecDeque::new(), bytes: 0, base: (80, 24), run: 0 }), tx: broadcast::channel(1024).0 }
    }

    /// A new shell, of this size, starts: the old one's output is forgotten. Returns its run number.
    pub fn reset(&self, cols: u16, rows: u16) -> u64 {
        let mut ring = self.ring.lock();
        ring.chunks.clear();
        ring.bytes = 0;
        ring.base = (cols, rows);
        ring.run += 1;
        let _ = self.tx.send(Chunk::Reset { cols, rows });
        ring.run
    }

    pub fn resize(&self, cols: u16, rows: u16) {
        self.push(None, Chunk::Resize { cols, rows });
    }

    /// Bytes the shell of `run` wrote.
    pub fn write(&self, run: u64, bytes: &[u8]) {
        self.push(Some(run), Chunk::Data(bytes.to_vec()));
    }

    fn push(&self, run: Option<u64>, chunk: Chunk) {
        let mut ring = self.ring.lock();
        if run.is_some_and(|r| r != ring.run) {
            return;
        }
        // Sent under the lock, so a viewer that attaches sees each chunk exactly once.
        let _ = self.tx.send(chunk.clone());
        let ring = &mut *ring;
        if let Chunk::Data(d) = &chunk {
            ring.bytes += d.len();
        }
        match (chunk, ring.chunks.back_mut()) {
            (Chunk::Data(more), Some(Chunk::Data(last))) if last.len() < MERGE_BYTES => last.extend(more),
            (chunk, _) => ring.chunks.push_back(chunk),
        }
        while ring.bytes > RING_BYTES && ring.chunks.len() > 1 {
            match ring.chunks.pop_front() {
                Some(Chunk::Data(d)) => ring.bytes -= d.len(),
                Some(Chunk::Resize { cols, rows } | Chunk::Reset { cols, rows }) => ring.base = (cols, rows),
                None => break,
            }
        }
    }

    pub fn attach(&self) -> Replay {
        let ring = self.ring.lock();
        let live = self.tx.subscribe();
        let mut chunks = Vec::with_capacity(ring.chunks.len() + 1);
        chunks.push(Chunk::Reset { cols: ring.base.0, rows: ring.base.1 });
        chunks.extend(ring.chunks.iter().cloned());
        Replay { chunks, live }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chunks_survive_the_wire() {
        for chunk in [Chunk::Data(b"ls\r\n".to_vec()), Chunk::Data(vec![]), Chunk::Resize { cols: 120, rows: 40 }, Chunk::Reset { cols: 80, rows: 24 }] {
            assert_eq!(Chunk::decode(&chunk.encode()), Some(chunk));
        }
        assert_eq!(Chunk::decode(&[]), None);
        assert_eq!(Chunk::decode(&[1, 0, 80]), None);
        assert_eq!(Chunk::decode(&[9, 1]), None);
    }

    #[test]
    fn a_late_viewer_gets_the_output_and_then_only_what_is_new() {
        let s = RawStream::new();
        let run = s.reset(100, 30);
        s.write(run, b"one ");
        s.resize(90, 20);
        s.write(run, b"two");
        let mut late = s.attach();
        assert_eq!(late.chunks, vec![Chunk::Reset { cols: 100, rows: 30 }, Chunk::Data(b"one ".to_vec()), Chunk::Resize { cols: 90, rows: 20 }, Chunk::Data(b"two".to_vec())]);
        s.write(run, b"three");
        assert_eq!(late.live.try_recv().unwrap(), Chunk::Data(b"three".to_vec()));
        assert!(late.live.try_recv().is_err());
    }

    #[test]
    fn a_restart_forgets_the_old_shell_and_ignores_its_last_words() {
        let s = RawStream::new();
        let old = s.reset(80, 24);
        s.write(old, b"old");
        let new = s.reset(50, 10);
        s.write(old, b"stray");
        s.write(new, b"new");
        assert_eq!(s.attach().chunks, vec![Chunk::Reset { cols: 50, rows: 10 }, Chunk::Data(b"new".to_vec())]);
    }

    #[test]
    fn old_output_is_dropped_and_the_size_it_had_is_kept() {
        let s = RawStream::new();
        let run = s.reset(80, 24);
        s.write(run, &vec![b'a'; RING_BYTES]);
        s.resize(100, 40);
        s.write(run, &vec![b'b'; MERGE_BYTES * 2]);
        let replay = s.attach();
        // The first big write went; the resize after it, and everything following, stays.
        assert_eq!(replay.chunks[0], Chunk::Reset { cols: 80, rows: 24 });
        assert!(replay.chunks.iter().any(|c| matches!(c, Chunk::Resize { cols: 100, rows: 40 })));
        let kept: usize = replay.chunks.iter().map(|c| if let Chunk::Data(d) = c { d.len() } else { 0 }).sum();
        assert!((MERGE_BYTES * 2..=RING_BYTES).contains(&kept), "kept {kept}");
    }
}
