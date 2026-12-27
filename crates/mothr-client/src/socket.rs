//! The live connection's WebSocket.
//!
//! Transcripts arrive in small parts, as chats are opened. Two things can still be large: one
//! huge entry (a big file's diff), and the snapshot of an older desktop, which holds every
//! transcript at once. So messages may exceed the library's default (16 MiB a frame), and the
//! link counts as alive while bytes arrive, not only when a message completes.

use futures::{Stream, StreamExt};
use parking_lot::Mutex;
use std::io;
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll};
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio::net::TcpStream;
use tokio::time::Instant;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::error::UrlError;
use tokio_tungstenite::tungstenite::protocol::WebSocketConfig;
use tokio_tungstenite::tungstenite::Error;
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream};

/// The largest message taken from the desktop: a ceiling against a runaway peer, well above any
/// real snapshot.
const MAX_MESSAGE: usize = 256 << 20;

pub(crate) type Socket = WebSocketStream<MaybeTlsStream<Tracked<TcpStream>>>;

/// When bytes last arrived on a connection.
#[derive(Clone)]
pub(crate) struct Heard(Arc<Mutex<Instant>>);

impl Heard {
    fn now() -> Self {
        Self(Arc::new(Mutex::new(Instant::now())))
    }

    pub(crate) fn last(&self) -> std::time::Instant {
        self.0.lock().into_std()
    }
}

/// A stream that notes in [`Heard`] every time it reads something.
pub(crate) struct Tracked<S> {
    inner: S,
    heard: Heard,
}

impl<S: AsyncRead + Unpin> AsyncRead for Tracked<S> {
    fn poll_read(mut self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &mut ReadBuf<'_>) -> Poll<io::Result<()>> {
        let before = buf.filled().len();
        let read = Pin::new(&mut self.inner).poll_read(cx, buf);
        if buf.filled().len() > before {
            *self.heard.0.lock() = Instant::now();
        }
        read
    }
}

impl<S: AsyncWrite + Unpin> AsyncWrite for Tracked<S> {
    fn poll_write(mut self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &[u8]) -> Poll<io::Result<usize>> {
        Pin::new(&mut self.inner).poll_write(cx, buf)
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.inner).poll_flush(cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.inner).poll_shutdown(cx)
    }
}

fn config() -> WebSocketConfig {
    WebSocketConfig::default().max_frame_size(Some(MAX_MESSAGE)).max_message_size(Some(MAX_MESSAGE))
}

/// Connect to a `ws://` or `wss://` address.
pub(crate) async fn open(url: &str) -> Result<(Socket, Heard), Error> {
    let request = url.into_client_request()?;
    let uri = request.uri();
    let host = uri.host().ok_or(Error::Url(UrlError::NoHostName))?;
    let port = uri.port_u16().unwrap_or(if uri.scheme_str() == Some("wss") { 443 } else { 80 });
    // An IPv6 address is bracketed in a URL, not when resolving it.
    let tcp = TcpStream::connect((host.trim_start_matches('[').trim_end_matches(']'), port)).await?;
    let heard = Heard::now();
    let stream = Tracked { inner: tcp, heard: heard.clone() };
    let (ws, _) = tokio_tungstenite::client_async_tls_with_config(request, stream, Some(config()), None).await?;
    Ok((ws, heard))
}

/// The stream's next item, or `None` once nothing at all has arrived for `limit`. A large
/// message that is still coming in doesn't count as silence.
pub(crate) async fn next_unless_silent<S: Stream + Unpin>(stream: &mut S, heard: &Heard, limit: Duration) -> Option<Option<S::Item>> {
    loop {
        let deadline = *heard.0.lock() + limit;
        // Dropping `next()` loses nothing: the stream keeps what it has read so far.
        if let Ok(item) = tokio::time::timeout_at(deadline, stream.next()).await {
            return Some(item);
        }
        if heard.0.lock().elapsed() >= limit {
            return None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::AsyncWriteExt;
    use tokio_tungstenite::tungstenite::Message;
    use tokio_tungstenite::tungstenite::protocol::Role;

    #[tokio::test]
    async fn a_slow_message_is_not_silence() {
        let limit = Duration::from_millis(500);
        let (near, mut far) = tokio::io::duplex(64);
        let heard = Heard::now();
        let mut ws = WebSocketStream::from_raw_socket(Tracked { inner: near, heard: heard.clone() }, Role::Client, Some(config())).await;
        let sender = tokio::spawn(async move {
            // One unmasked text frame of 100 bytes, trickling in for twice the limit.
            far.write_all(&[0x81, 100]).await.unwrap();
            for _ in 0..10 {
                tokio::time::sleep(Duration::from_millis(100)).await;
                far.write_all(&[b'x'; 10]).await.unwrap();
            }
            far
        });
        let got = next_unless_silent(&mut ws, &heard, limit).await;
        assert!(matches!(got, Some(Some(Ok(Message::Text(t)))) if t.len() == 100));
        // The sender stays open and says nothing more.
        let _far = sender.await.unwrap();
        assert!(next_unless_silent(&mut ws, &heard, limit).await.is_none());
    }
}
