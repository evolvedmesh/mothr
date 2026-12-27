//! What a viewer and a host say to each other over their QUIC connection.
//!
//! The viewer opens one bidirectional stream for control: length-prefixed JSON messages
//! ([`ToHost`] one way, [`ToViewer`] the other), the first being a [`Hello`] with the one-time
//! token the host's hub handed out. The host then opens one unidirectional stream and writes the
//! video on it, frame after frame: a [`FrameHeader`] and the frame's H.264 (Annex B). Frames are
//! written only as fast as the viewer reads them, so a slow link drops captured frames at the
//! host instead of queueing them: the viewer acknowledges each frame ([`ToHost::Shown`]) and the
//! host keeps only as many unacknowledged as the link's round trip needs (flight.rs), so latency
//! stays bounded.

use anyhow::{Context as _, bail};
use serde::{Deserialize, Serialize};
use tokio::io::{AsyncRead, AsyncReadExt as _, AsyncWrite, AsyncWriteExt as _};

/// ALPN for Mothr's screen stream; changed when the protocol changes incompatibly.
pub const ALPN: &[u8] = b"mothr-screen/1";

/// The largest control message either side accepts.
const MAX_MESSAGE: usize = 64 * 1024;
/// The largest frame a viewer accepts (a keyframe of an 8K screen fits).
pub const MAX_FRAME: usize = 32 * 1024 * 1024;

/// The viewer's first message.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Hello {
    /// The one-time token the host's hub gave the viewer.
    pub token: String,
    /// The viewing computer's name, for the host to show.
    pub viewer: String,
}

/// From the viewer.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "t", rename_all = "snake_case")]
pub enum ToHost {
    Hello(Hello),
    Input(Input),
    /// A frame was lost or the decoder is lost: send a full frame next.
    Keyframe,
    /// The frame captured at `captured_us` was decoded (or dropped): the host keeps only
    /// what the link needs in flight, so a slow link drops pictures instead of falling behind.
    Shown { captured_us: u64 },
}

/// From the host.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "t", rename_all = "snake_case")]
pub enum ToViewer {
    /// Streaming: the size of the frames to come. `problem` says what the host can't take from
    /// the viewer (the keyboard, say); with `watch_only`, neither mouse nor keyboard.
    Welcome {
        width: u32,
        height: u32,
        name: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        problem: Option<String>,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        watch_only: bool,
    },
    Refused { why: String },
    /// Streaming stopped, and why.
    Ended { why: String },
}

/// The viewer's mouse and keyboard. Positions are fractions of the picture (0..1), so they don't
/// depend on either side's size or scale.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "i", rename_all = "snake_case")]
pub enum Input {
    Move { x: f32, y: f32 },
    Button { button: MouseButton, down: bool },
    /// In wheel clicks (lines); positive is down and right.
    Scroll { dx: f32, dy: f32 },
    /// A physical key by its W3C `code` ("KeyA", "ShiftLeft", "ArrowUp"): the same key whatever
    /// the keyboard layouts on either side.
    Key { code: String, down: bool },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MouseButton {
    Left,
    Right,
    Middle,
    Back,
    Forward,
}

/// Write one control message.
pub async fn send<W: AsyncWrite + Unpin, T: Serialize>(w: &mut W, msg: &T) -> anyhow::Result<()> {
    let body = serde_json::to_vec(msg)?;
    w.write_all(&(body.len() as u32).to_le_bytes()).await?;
    w.write_all(&body).await?;
    Ok(())
}

/// Read one control message; `None` when the stream ended cleanly.
pub async fn recv<R: AsyncRead + Unpin, T: for<'de> Deserialize<'de>>(r: &mut R) -> anyhow::Result<Option<T>> {
    let mut len = [0u8; 4];
    match r.read_exact(&mut len).await {
        Ok(_) => {}
        Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => return Ok(None),
        Err(e) => return Err(e.into()),
    }
    let len = u32::from_le_bytes(len) as usize;
    if len > MAX_MESSAGE {
        bail!("a control message of {len} bytes");
    }
    let mut body = vec![0; len];
    r.read_exact(&mut body).await?;
    Ok(Some(serde_json::from_slice(&body).context("a control message")?))
}

/// What comes before each frame on the video stream.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FrameHeader {
    pub keyframe: bool,
    pub width: u32,
    pub height: u32,
    /// When the host captured it, in microseconds since the stream began.
    pub captured_us: u64,
    pub len: u32,
}

impl FrameHeader {
    pub const SIZE: usize = 1 + 4 + 4 + 8 + 4;

    pub fn encode(&self) -> [u8; Self::SIZE] {
        let mut out = [0u8; Self::SIZE];
        out[0] = self.keyframe as u8;
        out[1..5].copy_from_slice(&self.width.to_le_bytes());
        out[5..9].copy_from_slice(&self.height.to_le_bytes());
        out[9..17].copy_from_slice(&self.captured_us.to_le_bytes());
        out[17..21].copy_from_slice(&self.len.to_le_bytes());
        out
    }

    pub fn decode(b: &[u8; Self::SIZE]) -> Self {
        let u32_at = |i: usize| u32::from_le_bytes([b[i], b[i + 1], b[i + 2], b[i + 3]]);
        let mut ts = [0u8; 8];
        ts.copy_from_slice(&b[9..17]);
        Self { keyframe: b[0] & 1 == 1, width: u32_at(1), height: u32_at(5), captured_us: u64::from_le_bytes(ts), len: u32_at(17) }
    }
}

/// Read the next frame from the video stream; `None` at its end.
pub async fn read_frame<R: AsyncRead + Unpin>(r: &mut R, buf: &mut Vec<u8>) -> anyhow::Result<Option<FrameHeader>> {
    let mut head = [0u8; FrameHeader::SIZE];
    match r.read_exact(&mut head).await {
        Ok(_) => {}
        Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => return Ok(None),
        Err(e) => return Err(e.into()),
    }
    let header = FrameHeader::decode(&head);
    if header.len as usize > MAX_FRAME {
        bail!("a frame of {} bytes", header.len);
    }
    buf.resize(header.len as usize, 0);
    r.read_exact(buf).await?;
    Ok(Some(header))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_older_hosts_welcome_still_reads() {
        let w: ToViewer = serde_json::from_str(r#"{"t":"welcome","width":1,"height":2,"name":"box"}"#).unwrap();
        assert_eq!(w, ToViewer::Welcome { width: 1, height: 2, name: "box".into(), problem: None, watch_only: false });
    }

    #[test]
    fn frame_headers_round_trip() {
        let h = FrameHeader { keyframe: true, width: 2560, height: 1440, captured_us: 123_456_789, len: 99_000 };
        assert_eq!(FrameHeader::decode(&h.encode()), h);
    }

    #[tokio::test]
    async fn messages_round_trip() {
        let (mut a, mut b) = tokio::io::duplex(1024);
        let msgs = [
            ToHost::Hello(Hello { token: "t".into(), viewer: "laptop".into() }),
            ToHost::Input(Input::Key { code: "KeyA".into(), down: true }),
            ToHost::Input(Input::Move { x: 0.5, y: 0.25 }),
            ToHost::Keyframe,
        ];
        for m in &msgs {
            send(&mut a, m).await.unwrap();
        }
        drop(a);
        for m in &msgs {
            assert_eq!(&recv::<_, ToHost>(&mut b).await.unwrap().unwrap(), m);
        }
        assert!(recv::<_, ToHost>(&mut b).await.unwrap().is_none());
    }

    #[tokio::test]
    async fn oversized_messages_are_refused() {
        let (mut a, mut b) = tokio::io::duplex(64);
        tokio::spawn(async move { a.write_all(&(1u32 << 30).to_le_bytes()).await });
        assert!(recv::<_, ToHost>(&mut b).await.is_err());
    }
}
