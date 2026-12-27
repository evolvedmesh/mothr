//! Tasks on a runtime of the client's own, and the WebSocket of [`crate::socket`].

use super::{Incoming, OpenError};
use crate::socket::{self, Heard, Socket};
use futures::stream::{SplitSink, SplitStream};
use futures::{SinkExt, StreamExt};
use std::sync::LazyLock;
use std::time::{Duration, Instant};
use tokio::runtime::Runtime;
use tokio_tungstenite::tungstenite::{Error, Message, Utf8Bytes};

pub(crate) type Text = Utf8Bytes;

/// What a task may be: here it moves between threads.
pub(crate) trait Job: Send {}
impl<T: Send> Job for T {}

/// One runtime for every client. It outlives them: the connections `reqwest` keeps for the next
/// request live on it.
static RUNTIME: LazyLock<Runtime> = LazyLock::new(|| {
    tokio::runtime::Builder::new_multi_thread().worker_threads(2).thread_name("mothr-client").enable_all().build().expect("threads for the connection")
});

pub(crate) fn spawn(task: impl Future<Output = ()> + Job + 'static) {
    RUNTIME.spawn(task);
}

pub(crate) async fn sleep(time: Duration) {
    tokio::time::sleep(time).await;
}

pub(crate) struct Link {
    sink: SplitSink<Socket, Message>,
    stream: SplitStream<Socket>,
    heard: Heard,
}

impl Link {
    /// Connect to a `ws://` or `wss://` address. `_why` is for browsers, which don't say.
    pub async fn open(url: &str, _why: impl AsyncFnOnce() -> OpenError) -> Result<Self, OpenError> {
        match socket::open(url).await {
            Ok((ws, heard)) => {
                let (sink, stream) = ws.split();
                Ok(Self { sink, stream, heard })
            }
            Err(Error::Http(res)) if res.status().as_u16() == 401 => Err(OpenError::Unauthorized),
            Err(Error::Http(res)) if res.status().is_server_error() => Err(OpenError::Unreachable),
            Err(Error::Io(_)) => Err(OpenError::Unreachable),
            Err(e) => Err(OpenError::Other(e.to_string())),
        }
    }

    /// The next message. Dropping the future loses nothing.
    pub async fn next(&mut self) -> Incoming {
        loop {
            match self.stream.next().await {
                None => return Incoming::Closed("Connection closed".into()),
                Some(Err(e)) => return Incoming::Closed(e.to_string()),
                Some(Ok(Message::Close(frame))) => {
                    let reason = frame.map(|f| f.reason.to_string()).filter(|r| !r.is_empty());
                    return Incoming::Closed(reason.unwrap_or_else(|| "Mothr closed the connection".into()));
                }
                Some(Ok(Message::Text(text))) => return Incoming::Message(text),
                Some(Ok(_)) => {}
            }
        }
    }

    pub async fn send(&mut self, text: String) -> Result<(), String> {
        self.sink.send(Message::text(text)).await.map_err(|e| e.to_string())
    }

    /// When anything last arrived: a part of a large message and the server's pings count.
    pub fn heard(&self) -> Instant {
        self.heard.last()
    }
}
