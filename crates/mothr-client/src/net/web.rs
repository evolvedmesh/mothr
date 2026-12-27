//! Tasks on the page's event loop, its timers and its WebSocket.

use super::{Incoming, OpenError};
use futures::StreamExt;
use futures::channel::{mpsc, oneshot};
use std::cell::Cell;
use std::pin::Pin;
use std::rc::Rc;
use std::task::{Context, Poll};
use std::time::Duration;
use wasm_bindgen::prelude::*;
use web_sys::{CloseEvent, Event, MessageEvent, WebSocket};
use web_time::Instant;

pub(crate) type Text = String;

/// What a task may be: a page has one thread, so it needn't be `Send`.
pub(crate) trait Job {}
impl<T> Job for T {}

pub(crate) fn spawn(task: impl Future<Output = ()> + Job + 'static) {
    wasm_bindgen_futures::spawn_local(task);
}

#[wasm_bindgen]
extern "C" {
    #[wasm_bindgen(js_name = setTimeout)]
    fn set_timeout(f: &js_sys::Function, ms: i32) -> JsValue;
    #[wasm_bindgen(js_name = clearTimeout)]
    fn clear_timeout(id: &JsValue);
}

pub(crate) struct Sleep {
    done: oneshot::Receiver<()>,
    id: JsValue,
    _run: Closure<dyn FnMut()>,
}

impl Future for Sleep {
    type Output = ();
    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<()> {
        Pin::new(&mut self.done).poll(cx).map(|_| ())
    }
}

impl Drop for Sleep {
    fn drop(&mut self) {
        clear_timeout(&self.id);
    }
}

pub(crate) fn sleep(time: Duration) -> Sleep {
    let (tx, done) = oneshot::channel();
    let run = Closure::once(move || {
        let _ = tx.send(());
    });
    let id = set_timeout(run.as_ref().unchecked_ref(), time.as_millis().try_into().unwrap_or(i32::MAX));
    Sleep { done, id, _run: run }
}

pub(crate) struct Link {
    ws: WebSocket,
    incoming: mpsc::UnboundedReceiver<Incoming>,
    heard: Rc<Cell<Instant>>,
    // The socket calls these; they live as long as it is listened to.
    _on_message: Closure<dyn FnMut(MessageEvent)>,
    _on_close: Closure<dyn FnMut(CloseEvent)>,
    _on_open: Closure<dyn FnMut(Event)>,
}

impl Link {
    /// Connect to a `ws://` or `wss://` address. A browser doesn't say why that failed, so `why`
    /// is asked.
    pub async fn open(url: &str, why: impl AsyncFnOnce() -> OpenError) -> Result<Self, OpenError> {
        // Refused outright: an address it won't take, or a ws:// one on a page from https://.
        let ws = WebSocket::new(url).map_err(|e| OpenError::Other(e.as_string().unwrap_or_else(|| "This browser refused the connection".into())))?;
        let (tx, incoming) = mpsc::unbounded();
        let heard = Rc::new(Cell::new(Instant::now()));
        let (opened, open) = oneshot::channel();
        let mut opened = Some(opened);

        let on_open = Closure::<dyn FnMut(Event)>::new(move |_| {
            if let Some(opened) = opened.take() {
                let _ = opened.send(());
            }
        });
        let on_message = {
            let (tx, heard) = (tx.clone(), heard.clone());
            Closure::<dyn FnMut(MessageEvent)>::new(move |e: MessageEvent| {
                heard.set(Instant::now());
                if let Some(text) = e.data().as_string() {
                    let _ = tx.unbounded_send(Incoming::Message(text));
                }
            })
        };
        let on_close = Closure::<dyn FnMut(CloseEvent)>::new(move |e: CloseEvent| {
            let reason = Some(e.reason()).filter(|r| !r.is_empty()).unwrap_or_else(|| "Connection closed".into());
            let _ = tx.unbounded_send(Incoming::Closed(reason));
        });
        ws.set_onopen(Some(on_open.as_ref().unchecked_ref()));
        ws.set_onmessage(Some(on_message.as_ref().unchecked_ref()));
        ws.set_onclose(Some(on_close.as_ref().unchecked_ref()));
        let mut link = Self { ws, incoming, heard, _on_message: on_message, _on_close: on_close, _on_open: on_open };

        // Nothing arrives before it is open, so what comes first here is it closing.
        match futures::future::select(open, link.incoming.next()).await {
            futures::future::Either::Left((Ok(()), _)) => {}
            _ => return Err(why().await),
        }
        Ok(link)
    }

    /// The next message. Dropping the future loses nothing.
    pub async fn next(&mut self) -> Incoming {
        self.incoming.next().await.unwrap_or_else(|| Incoming::Closed("Connection closed".into()))
    }

    pub async fn send(&mut self, text: String) -> Result<(), String> {
        self.ws.send_with_str(&text).map_err(|_| "Connection closed".to_string())
    }

    /// When a message last arrived. Pages don't see the server's pings.
    pub fn heard(&self) -> Instant {
        self.heard.get()
    }
}

impl Drop for Link {
    fn drop(&mut self) {
        self.ws.set_onopen(None);
        self.ws.set_onmessage(None);
        self.ws.set_onclose(None);
        let _ = self.ws.close();
    }
}
