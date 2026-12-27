//! One stream, host side: what `mothr --screen-serve` runs.
//!
//! The hub starts it for a viewer that asked (`POST /api/screen/session`) and hands it the
//! viewer's one-time token on stdin. It answers on stdout with the port it listens on and its
//! certificate's fingerprint, which the hub passes to the viewer; waits for that viewer; streams
//! until the viewer leaves; and exits. A process of its own, so a capture or encoder that
//! crashes takes only the stream with it, never the hub and its chats.

use crate::capture::{self, Backend, Source};
use crate::codec::Video;
use crate::flight::Flight;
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
    let problem = match &injector {
        Some(i) => i.problem(),
        None => Some(if cfg!(target_os = "macos") { "Allow Mothr under Accessibility in its Privacy & Security settings to control it." } else { "It takes no mouse or keyboard from other programs." }.to_string()),
    };
    proto::send(ctl_send, &ToViewer::Welcome { width: w, height: h, name: args.host_name.clone(), problem, watch_only: injector.is_none() }).await?;

    let source: Box<dyn Source> = Box::new(capture::Ahead::new(source)?);
    let stop = Arc::new(AtomicBool::new(false));
    let want_key = Arc::new(AtomicBool::new(false));
    let flight = Arc::new(Flight::new(fps));
    let started = Instant::now();
    // Capacity 1: the next frame is encoded only once the last one was taken for sending.
    let (frames_tx, mut frames_rx) = tokio::sync::mpsc::channel::<(FrameHeader, Vec<u8>)>(1);
    let encoder = {
        let (stop, want_key, flight) = (stop.clone(), want_key.clone(), flight.clone());
        std::thread::Builder::new().name("mothr-encode".into()).spawn(move || encode_loop(source, video, frames_tx, stop, want_key, flight, started))?
    };
    let (input_tx, input_rx) = std::sync::mpsc::channel::<Option<Input>>();
    let injector_thread = std::thread::Builder::new().name("mothr-input".into()).spawn(move || {
        let Some(mut injector) = injector else { return };
        let mut failed = false;
        while let Ok(msg) = input_rx.recv() {
            match msg {
                Some(input) => {
                    if let Err(e) = injector.play(&input) {
                        // Once where it's seen: the rest fail alike.
                        if !std::mem::replace(&mut failed, true) {
                            tracing::warn!("screen: the viewer's input didn't get through: {e:#}");
                        }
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
                Some(ToHost::Shown { captured_us }) => flight.shown(captured_us, started.elapsed()),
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

/// Once the screen stops changing, its last picture is sent again and again for a while, each
/// time better: the last frame of a scroll had one frame's share of the bitrate, and it's the one
/// that stays on screen to be read. This long after the frame before it…
const REFINE_EVERY: Duration = Duration::from_millis(100);
/// …this many times…
const REFINE_TIMES: u32 = 20;
/// …or until this many in a row were next to nothing (bytes): there's nothing left to improve.
const REFINED: (u32, usize) = (3, 1500);

fn encode_loop(mut source: Box<dyn Source>, mut video: Video, out: tokio::sync::mpsc::Sender<(FrameHeader, Vec<u8>)>, stop: Arc<AtomicBool>, want_key: Arc<AtomicBool>, flight: Arc<Flight>, started: Instant) -> anyhow::Result<()> {
    let mut last: Option<capture::Frame> = None;
    let mut window = Instant::now();
    // Frames sent in this half second.
    let mut sent = 0u32;
    // When the last frame went out, and how many times it has been refined since.
    let (mut sent_at, mut refined, mut small) = (Instant::now(), REFINE_TIMES, 0);
    // The newest picture was dropped: it still has to be sent if nothing newer comes.
    let mut owed = false;
    let mut logged = false;
    while !stop.load(Ordering::Relaxed) {
        if window.elapsed() >= Duration::from_millis(500) {
            let congested = flight.congested(started.elapsed());
            if sent > 0 || congested {
                video.adapt(congested);
            }
            (window, sent) = (Instant::now(), 0);
        }
        let keyframe = want_key.load(Ordering::Relaxed);
        let due = (refined < REFINE_TIMES).then(|| REFINE_EVERY.saturating_sub(sent_at.elapsed()));
        let wait = if owed { Duration::from_millis(4) } else { due.unwrap_or(Duration::MAX).clamp(Duration::from_millis(1), Duration::from_millis(100)) };
        let fresh = source.next(wait)?.filter(|f| !last.as_ref().is_some_and(|l| l.width == f.width && l.height == f.height && l.data == f.data));
        let changed = fresh.is_some();
        if changed {
            last = fresh;
        }
        // Nothing changed: a viewer that joined or lost a frame gets the last picture again, in
        // full, and one that just stopped moving gets it better.
        let refine = !changed && !owed && !keyframe;
        if refine && (refined >= REFINE_TIMES || sent_at.elapsed() < REFINE_EVERY) {
            continue;
        }
        let Some(frame) = last.as_ref() else { continue };
        // Encode only when the link has room: a captured picture waiting is dropped instead.
        if flight.full(started.elapsed()) {
            owed |= changed;
            continue;
        }
        let Ok(permit) = out.try_reserve() else {
            if out.is_closed() {
                break;
            }
            owed |= changed;
            continue;
        };
        if want_key.swap(false, Ordering::Relaxed) {
            video.keyframe();
        }
        let captured_us = started.elapsed().as_micros() as u64;
        let frames = if refine { video.refine(frame, captured_us, sent_at.elapsed())? } else { video.encode(frame, captured_us)? };
        if refine {
            let size: usize = frames.iter().map(|f| f.data.len()).sum();
            small = if size < REFINED.1 { small + 1 } else { 0 };
            refined = if small >= REFINED.0 { REFINE_TIMES } else { refined + 1 };
        } else {
            (refined, small) = (0, 0);
        }
        (sent_at, owed) = (Instant::now(), false);
        let mut permit = Some(permit);
        for f in frames {
            // Usually one frame for one picture; a GPU encoder may hand one over a picture late.
            let Some(p) = permit.take().or_else(|| out.try_reserve().ok()) else { break };
            sent += 1;
            let header = FrameHeader { keyframe: f.keyframe, width: f.width, height: f.height, captured_us: f.captured_us, len: f.data.len() as u32 };
            flight.sent(header.captured_us, started.elapsed());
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
