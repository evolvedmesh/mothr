//! One stream, host side: what `mothr --screen-serve` runs.
//!
//! The hub starts it for a viewer that asked (`POST /api/screen/session`) and hands it the
//! viewer's one-time token on stdin. It answers on stdout with the port it listens on and its
//! certificate's fingerprint, which the hub passes to the viewer; waits for that viewer; streams
//! until the viewer leaves; and exits. A process of its own, so a capture or encoder that
//! crashes takes only the stream with it, never the hub and its chats.

use crate::capture::{self, Backend, Source};
use crate::codec::Video;
use crate::inject::Injector;
use crate::net::{self, Identity};
use crate::proto::{self, FrameHeader, Hello, Input, ToHost, ToViewer};
use anyhow::{Context as _, bail};
use crate::host::{Ready, ServeArgs};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};
use tokio::io::AsyncWriteExt as _;

/// How long a viewer has to connect.
const CONNECT_WAIT: Duration = Duration::from_secs(60);

/// Run one stream: read the arguments from stdin, answer on stdout, serve, return.
pub fn main() -> anyhow::Result<()> {
    let mut line = String::new();
    std::io::stdin().read_line(&mut line).context("no arguments on stdin")?;
    let args: ServeArgs = serde_json::from_str(line.trim()).context("the arguments")?;
    let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build()?;
    rt.block_on(serve(args))
}

async fn serve(args: ServeArgs) -> anyhow::Result<()> {
    let id = Identity::new()?;
    let endpoint = net::server(&id)?;
    let ready = Ready { port: endpoint.local_addr()?.port(), fingerprint: id.fingerprint.clone() };
    {
        let mut out = std::io::stdout().lock();
        use std::io::Write as _;
        writeln!(out, "{}", serde_json::to_string(&ready)?)?;
        out.flush()?;
    }
    // One viewer, the one with the token; anyone else gets nothing and ends the offer.
    let incoming = tokio::time::timeout(CONNECT_WAIT, endpoint.accept()).await.context("the viewer didn't connect")?.context("closed")?;
    let conn = incoming.await.context("the viewer's connection failed")?;
    tracing::info!("screen: {} connected from {}", args.viewer, conn.remote_address());
    let (mut ctl_send, mut ctl_recv) = tokio::time::timeout(Duration::from_secs(10), conn.accept_bi()).await.context("the viewer said nothing")??;
    let hello: ToHost = proto::recv(&mut ctl_recv).await?.context("the viewer said nothing")?;
    let ToHost::Hello(Hello { token, .. }) = hello else { bail!("the viewer didn't start with hello") };
    if !same(token.as_bytes(), args.token.as_bytes()) {
        let _ = proto::send(&mut ctl_send, &ToViewer::Refused { why: "That link to the screen isn't valid.".into() }).await;
        let _ = ctl_send.finish();
        conn.close(1u32.into(), b"refused");
        bail!("a viewer with the wrong token");
    }
    let result = stream(&args, &conn, &mut ctl_send, ctl_recv).await;
    let why = match &result {
        Ok(()) => "The stream ended.".to_string(),
        Err(e) => format!("{e:#}"),
    };
    let _ = proto::send(&mut ctl_send, &ToViewer::Ended { why }).await;
    let _ = ctl_send.finish();
    conn.close(0u32.into(), b"bye");
    endpoint.wait_idle().await;
    result
}

/// Constant-time comparison.
fn same(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

/// A display made for this stream, removed when it ends.
struct Made(std::path::PathBuf);

impl Drop for Made {
    fn drop(&mut self) {
        if let Err(e) = crate::display::down(&self.0) {
            tracing::warn!("screen: couldn't remove the virtual display: {e:#}");
        }
    }
}

async fn stream(args: &ServeArgs, conn: &quinn::Connection, ctl_send: &mut quinn::SendStream, mut ctl_recv: quinn::RecvStream) -> anyhow::Result<()> {
    let backend = Backend::current().map_err(anyhow::Error::msg)?;
    let fps = args.fps.clamp(10, 240);
    let max = (args.width.clamp(320, 7680), args.height.clamp(240, 4320));
    let dir = crate::screen_dir();

    // A display of the viewer's size, where the system can make one.
    let mut display = args.display.clone();
    let mut _made = None;
    if args.virtual_display && crate::display::support().supported() {
        match crate::display::up(&dir, max.0, max.1, fps) {
            Ok(name) => {
                display = Some(name);
                _made = Some(Made(dir.clone()));
                // Give the compositor a moment to show it.
                tokio::time::sleep(Duration::from_millis(300)).await;
            }
            Err(e) => tracing::warn!("screen: no virtual display, streaming the real one: {e:#}"),
        }
    }

    let (source, injector) = open(backend, display.as_deref(), fps).await?;
    let area = source.area();
    let video = Video::new(max, fps, args.bitrate_kbps.saturating_mul(1000));
    let (w, h) = video.size_for(area.width.max(1), area.height.max(1));
    proto::send(ctl_send, &ToViewer::Welcome { width: w, height: h, name: args.host_name.clone() }).await?;

    let stop = Arc::new(AtomicBool::new(false));
    let want_key = Arc::new(AtomicBool::new(false));
    let flight = Arc::new(Flight::default());
    // Capacity 1: the next frame is encoded only once the last one was taken for sending.
    let (frames_tx, mut frames_rx) = tokio::sync::mpsc::channel::<(FrameHeader, Vec<u8>)>(1);
    let encoder = {
        let (stop, want_key, flight) = (stop.clone(), want_key.clone(), flight.clone());
        std::thread::Builder::new().name("mothr-encode".into()).spawn(move || encode_loop(source, video, frames_tx, stop, want_key, flight))?
    };
    let (input_tx, input_rx) = std::sync::mpsc::channel::<Option<Input>>();
    let injector_thread = std::thread::Builder::new().name("mothr-input".into()).spawn(move || {
        let Some(mut injector) = injector else { return };
        while let Ok(msg) = input_rx.recv() {
            match msg {
                Some(input) => {
                    if let Err(e) = injector.play(&input) {
                        tracing::debug!("screen: {e:#}");
                    }
                }
                None => injector.release_all(),
            }
        }
    })?;

    let send_video = async {
        let mut video_out = conn.open_uni().await?;
        while let Some((header, bytes)) = frames_rx.recv().await {
            video_out.write_all(&header.encode()).await?;
            video_out.write_all(&bytes).await?;
        }
        video_out.flush().await?;
        anyhow::Ok(())
    };
    let read_control = async {
        loop {
            match proto::recv::<_, ToHost>(&mut ctl_recv).await? {
                Some(ToHost::Input(input)) => {
                    let _ = input_tx.send(Some(input));
                }
                Some(ToHost::Keyframe) => want_key.store(true, Ordering::Relaxed),
                Some(ToHost::Shown { captured_us }) => flight.shown(captured_us),
                Some(ToHost::Hello(_)) => {}
                None => return anyhow::Ok(()),
            }
        }
    };
    let result = tokio::select! {
        r = send_video => r.context("sending the picture"),
        r = read_control => r,
        _ = conn.closed() => Ok(()),
    };
    stop.store(true, Ordering::Relaxed);
    let _ = input_tx.send(None);
    drop(input_tx);
    let encoded = tokio::task::spawn_blocking(move || encoder.join()).await;
    let _ = injector_thread.join();
    if let Ok(Ok(Err(e))) = encoded {
        return Err(e);
    }
    result
}

/// The capture, and the input that goes with it.
async fn open(backend: Backend, display: Option<&str>, fps: u32) -> anyhow::Result<(Box<dyn Source>, Option<Injector>)> {
    #[cfg(target_os = "linux")]
    if backend == Backend::Portal {
        let (session, fd) = crate::portal::open(&crate::screen_dir()).await?;
        let capture = crate::portal::Capture::start(session.clone(), fd)?;
        let area = capture.area();
        return Ok((Box::new(capture), Some(Injector::portal(session, area))));
    }
    let display = display.map(str::to_string);
    tokio::task::spawn_blocking(move || {
        let source = capture::open(backend, display.as_deref(), fps)?;
        let area = source.area();
        #[cfg(target_os = "linux")]
        let injector = if backend == Backend::Wlroots { Injector::wlroots(display.as_deref(), area) } else { Injector::system(area) };
        #[cfg(not(target_os = "linux"))]
        let injector = Injector::system(area);
        let injector = injector.map_err(|e| tracing::warn!("screen: view only: {e:#}")).ok();
        Ok((source, injector))
    })
    .await?
}

/// Frames sent and not yet acknowledged by the viewer.
#[derive(Default)]
struct Flight(std::sync::Mutex<std::collections::VecDeque<u64>>);

/// At most this many frames on their way: about 50 ms at 60 frames a second.
const MAX_IN_FLIGHT: usize = 3;

impl Flight {
    fn sent(&self, captured_us: u64) {
        if let Ok(mut q) = self.0.lock() {
            q.push_back(captured_us);
        }
    }

    fn shown(&self, captured_us: u64) {
        if let Ok(mut q) = self.0.lock() {
            while q.front().is_some_and(|&c| c <= captured_us) {
                q.pop_front();
            }
        }
    }

    fn full(&self) -> bool {
        self.0.lock().map(|q| q.len() >= MAX_IN_FLIGHT).unwrap_or(false)
    }
}

fn encode_loop(mut source: Box<dyn Source>, mut video: Video, out: tokio::sync::mpsc::Sender<(FrameHeader, Vec<u8>)>, stop: Arc<AtomicBool>, want_key: Arc<AtomicBool>, flight: Arc<Flight>) -> anyhow::Result<()> {
    let started = Instant::now();
    let mut last: Option<capture::Frame> = None;
    // Pictures dropped because the last frame was still being sent, in this half second.
    let (mut window, mut dropped, mut sent) = (Instant::now(), 0u32, 0u32);
    let mut logged = false;
    while !stop.load(Ordering::Relaxed) {
        if window.elapsed() >= Duration::from_millis(500) {
            // More than one in ten dropped: the link is the limit. None: try for more.
            if sent + dropped > 0 {
                video.adapt(dropped * 10 > sent + dropped);
            }
            (window, dropped, sent) = (Instant::now(), 0, 0);
        }
        let keyframe = want_key.load(Ordering::Relaxed);
        let fresh = source.next(Duration::from_millis(100))?;
        let frame = match fresh {
            // Nothing changed on screen: nothing to send.
            Some(f) if !keyframe && last.as_ref().is_some_and(|l| l.width == f.width && l.height == f.height && l.data == f.data) => continue,
            Some(f) => {
                last = Some(f);
                last.as_ref()
            }
            // A viewer that joined or lost a frame gets the last picture again, in full.
            None if keyframe => last.as_ref(),
            None => None,
        };
        let Some(frame) = frame else { continue };
        // Encode only when the link has room: a captured picture waiting is dropped instead.
        if flight.full() {
            dropped += 1;
            continue;
        }
        let Ok(permit) = out.try_reserve() else {
            if out.is_closed() {
                break;
            }
            dropped += 1;
            continue;
        };
        if want_key.swap(false, Ordering::Relaxed) {
            video.keyframe();
        }
        let captured_us = started.elapsed().as_micros() as u64;
        let mut permit = Some(permit);
        for f in video.encode(frame, captured_us)? {
            // Usually one frame for one picture; a GPU encoder may hand one over a picture late.
            let Some(p) = permit.take().or_else(|| out.try_reserve().ok()) else { break };
            sent += 1;
            let header = FrameHeader { keyframe: f.keyframe, width: f.width, height: f.height, captured_us: f.captured_us, len: f.data.len() as u32 };
            flight.sent(header.captured_us);
            p.send((header, f.data));
        }
        if !logged {
            logged = true;
            tracing::info!("screen: encoding on {}", video.encoder());
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    #[test]
    fn tokens_compare_whole() {
        assert!(super::same(b"abc", b"abc"));
        assert!(!super::same(b"abc", b"abd"));
        assert!(!super::same(b"abc", b"ab"));
    }
}
