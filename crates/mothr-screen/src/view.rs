//! The viewer: another computer's screen in a window of its own, the mouse and keyboard sent
//! back. The desktop app runs it as a process of its own (`mothr --screen-view`, the arguments
//! as a JSON line on stdin), so a stream that fails never takes the app with it. It prints
//! `connected` on stdout once the host streams, and why it stopped on stderr.
//!
//! Ctrl+Alt+Shift+F toggles full screen; Ctrl+Alt+Shift+Q closes the window. Everything else,
//! system keys aside, goes to the other computer.

use crate::codec::Decoder;
use crate::net;
use crate::proto::{self, FrameHeader, Hello, Input, MouseButton, ToHost, ToViewer};
use crate::render::Renderer;
use crate::yuv::Picture;
use anyhow::{Context as _, bail};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use winit::application::ApplicationHandler;
use winit::dpi::{LogicalSize, PhysicalPosition};
use winit::event::{ElementState, KeyEvent, MouseScrollDelta, WindowEvent};
use winit::event_loop::{ActiveEventLoop, EventLoop, EventLoopProxy};
use winit::keyboard::{KeyCode, ModifiersState, PhysicalKey};
use winit::window::{Fullscreen, Window, WindowId};

/// What the desktop tells the viewer.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ViewArgs {
    /// Where the host is (a name or an address) and its stream's port.
    pub host: String,
    pub port: u16,
    pub fingerprint: String,
    pub token: String,
    /// This computer's name, for the host.
    pub viewer: String,
    /// The other computer's name, for the title.
    pub name: String,
    /// The window's size to start with, in logical pixels.
    pub width: u32,
    pub height: u32,
    pub fullscreen: bool,
}

/// How long the host may take to start (the first time, a desktop may ask its user).
const WELCOME_WAIT: Duration = Duration::from_secs(120);

/// Read the arguments from stdin and show the stream until the window closes or it ends.
pub fn main() -> anyhow::Result<()> {
    let mut line = String::new();
    std::io::stdin().read_line(&mut line).context("no arguments on stdin")?;
    let args: ViewArgs = serde_json::from_str(line.trim()).context("the arguments")?;
    run(args)
}

#[derive(Debug)]
enum Event {
    Welcome { width: u32, height: u32 },
    Frame,
    Ended(Result<String, String>),
}

/// The newest decoded picture, handed from the decoder to the window.
#[derive(Default)]
struct Slot {
    frame: Option<Picture>,
    spare: Vec<Picture>,
}

pub fn run(args: ViewArgs) -> anyhow::Result<()> {
    let event_loop = EventLoop::<Event>::with_user_event().build()?;
    let proxy = event_loop.create_proxy();
    let slot = Arc::new(Mutex::new(Slot::default()));
    let (to_host, from_window) = tokio::sync::mpsc::unbounded_channel::<ToHost>();
    {
        let (args, proxy, slot, to_host) = (args.clone(), proxy.clone(), slot.clone(), to_host.clone());
        std::thread::Builder::new().name("mothr-view-net".into()).spawn(move || {
            let rt = match tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build() {
                Ok(rt) => rt,
                Err(e) => {
                    let _ = proxy.send_event(Event::Ended(Err(e.to_string())));
                    return;
                }
            };
            let ended = rt.block_on(network(args, proxy.clone(), slot, to_host, from_window));
            let _ = proxy.send_event(Event::Ended(ended.map_err(|e| format!("{e:#}"))));
        })?;
    }
    let mut app = App { args, to_host, slot, window: None, renderer: None, picture: None, place: Place::default(), keys: HashSet::new(), buttons: Vec::new(), modifiers: ModifiersState::empty(), scroll: (0.0, 0.0), outcome: None };
    event_loop.run_app(&mut app)?;
    match app.outcome.take() {
        Some(Err(why)) => bail!(why),
        Some(Ok(why)) => {
            eprintln!("{why}");
            Ok(())
        }
        None => Ok(()),
    }
}

async fn network(args: ViewArgs, proxy: EventLoopProxy<Event>, slot: Arc<Mutex<Slot>>, to_host: tokio::sync::mpsc::UnboundedSender<ToHost>, mut from_window: tokio::sync::mpsc::UnboundedReceiver<ToHost>) -> anyhow::Result<String> {
    let conn = net::connect(&args.host, args.port, &args.fingerprint).await?;
    let (mut send, mut recv) = conn.open_bi().await?;
    proto::send(&mut send, &ToHost::Hello(Hello { token: args.token.clone(), viewer: args.viewer.clone() })).await?;
    let first = tokio::time::timeout(WELCOME_WAIT, proto::recv::<_, ToViewer>(&mut recv)).await.context("the other computer didn't start its screen")??;
    match first {
        Some(ToViewer::Welcome { width, height, .. }) => {
            let _ = proxy.send_event(Event::Welcome { width, height });
            println!("connected");
            use std::io::Write as _;
            let _ = std::io::stdout().flush();
        }
        Some(ToViewer::Refused { why }) | Some(ToViewer::Ended { why }) => bail!(why),
        None => bail!("the other computer closed the stream"),
    }

    // Decoding happens on a thread of its own, in order.
    let (frames_tx, frames_rx) = std::sync::mpsc::channel::<(FrameHeader, Vec<u8>)>();
    {
        let to_host = to_host.clone();
        std::thread::Builder::new().name("mothr-decode".into()).spawn(move || decode_loop(frames_rx, slot, proxy, to_host))?;
    }
    let video = async {
        let mut uni = conn.accept_uni().await?;
        loop {
            let mut buf = Vec::new();
            match proto::read_frame(&mut uni, &mut buf).await? {
                Some(header) => {
                    if frames_tx.send((header, buf)).is_err() {
                        return anyhow::Ok(());
                    }
                }
                None => return Ok(()),
            }
        }
    };
    let outgoing = async {
        while let Some(msg) = from_window.recv().await {
            proto::send(&mut send, &msg).await?;
        }
        let _ = send.finish();
        anyhow::Ok(())
    };
    let incoming = async {
        loop {
            match proto::recv::<_, ToViewer>(&mut recv).await? {
                Some(ToViewer::Ended { why }) => return anyhow::Ok(why),
                Some(_) => {}
                None => return Ok("The other computer stopped sharing.".into()),
            }
        }
    };
    let why = tokio::select! {
        r = video => r.map(|()| "The stream ended.".to_string())?,
        r = outgoing => r.map(|()| String::new())?,
        r = incoming => r?,
        e = conn.closed() => match e {
            quinn::ConnectionError::LocallyClosed => String::new(),
            quinn::ConnectionError::TimedOut => bail!("lost the connection to the other computer"),
            other => format!("The connection closed ({other})."),
        },
    };
    conn.close(0u32.into(), b"bye");
    Ok(why)
}

fn decode_loop(frames: std::sync::mpsc::Receiver<(FrameHeader, Vec<u8>)>, slot: Arc<Mutex<Slot>>, proxy: EventLoopProxy<Event>, to_host: tokio::sync::mpsc::UnboundedSender<ToHost>) {
    let mut decoder = match Decoder::new() {
        Ok(d) => d,
        Err(e) => {
            let _ = proxy.send_event(Event::Ended(Err(format!("{e:#}"))));
            return;
        }
    };
    // After a decoding error, wait for the full frame asked for.
    let mut lost = false;
    let mut logged = false;
    while let Ok((header, bytes)) = frames.recv() {
        // Every frame is acknowledged, shown or not, so the host keeps sending.
        let _ = to_host.send(ToHost::Shown { captured_us: header.captured_us });
        if lost && !header.keyframe {
            continue;
        }
        let mut pic = slot.lock().map(|mut s| s.spare.pop()).ok().flatten().unwrap_or_default();
        match decoder.decode(&bytes, &mut pic) {
            Ok(true) => {
                lost = false;
                if !logged {
                    logged = true;
                    tracing::info!("view: decoding {}x{} on {}", pic.width, pic.height, decoder.name());
                }
                if let Ok(mut s) = slot.lock()
                    && let Some(old) = s.frame.replace(pic)
                {
                    s.spare.push(old);
                }
                let _ = proxy.send_event(Event::Frame);
            }
            Ok(false) => {}
            Err(e) => {
                tracing::debug!("view: {e:#}");
                if !lost {
                    lost = true;
                    let _ = to_host.send(ToHost::Keyframe);
                }
            }
        }
    }
}

/// Where the picture is in the window (letterboxed), in physical pixels.
#[derive(Debug, Default, Clone, Copy)]
struct Place {
    x: u32,
    y: u32,
    w: u32,
    h: u32,
}

impl Place {
    fn of(pic: (u32, u32), win: (u32, u32)) -> Self {
        let scale = (win.0 as f64 / pic.0.max(1) as f64).min(win.1 as f64 / pic.1.max(1) as f64);
        let (w, h) = (((pic.0 as f64 * scale).round() as u32).clamp(1, win.0.max(1)), ((pic.1 as f64 * scale).round() as u32).clamp(1, win.1.max(1)));
        Self { x: (win.0 - w) / 2, y: (win.1 - h) / 2, w, h }
    }

    /// A window position as fractions of the picture.
    fn fraction(&self, p: PhysicalPosition<f64>) -> (f32, f32) {
        let fx = (p.x - self.x as f64) / self.w.max(1) as f64;
        let fy = (p.y - self.y as f64) / self.h.max(1) as f64;
        (fx.clamp(0.0, 1.0) as f32, fy.clamp(0.0, 1.0) as f32)
    }
}

struct App {
    args: ViewArgs,
    to_host: tokio::sync::mpsc::UnboundedSender<ToHost>,
    slot: Arc<Mutex<Slot>>,
    window: Option<Arc<Window>>,
    renderer: Option<Renderer>,
    /// The size of the picture being shown.
    picture: Option<(u32, u32)>,
    place: Place,
    keys: HashSet<String>,
    buttons: Vec<MouseButton>,
    modifiers: ModifiersState,
    /// Smooth scrolling not yet a whole click.
    scroll: (f64, f64),
    outcome: Option<Result<String, String>>,
}

impl App {
    fn send(&self, input: Input) {
        let _ = self.to_host.send(ToHost::Input(input));
    }

    fn release_all(&mut self) {
        for code in std::mem::take(&mut self.keys) {
            self.send(Input::Key { code, down: false });
        }
        for button in std::mem::take(&mut self.buttons) {
            self.send(Input::Button { button, down: false });
        }
    }

    fn draw(&mut self) -> anyhow::Result<()> {
        let (Some(window), Some(renderer)) = (&self.window, &mut self.renderer) else { return Ok(()) };
        // The newest picture goes up to the GPU; its buffers go back to the decoder.
        if let Ok(mut s) = self.slot.lock()
            && let Some(pic) = s.frame.take()
        {
            renderer.upload(&pic);
            self.picture = Some((pic.width, pic.height));
            s.spare.push(pic);
        }
        let size = window.inner_size();
        if size.width == 0 || size.height == 0 {
            return Ok(());
        }
        renderer.resize(size.width, size.height);
        let place = self.picture.map(|p| Place::of(p, (size.width, size.height))).unwrap_or_default();
        self.place = place;
        renderer.draw((place.x, place.y, place.w, place.h))
    }

    fn toggle_fullscreen(&self) {
        if let Some(w) = &self.window {
            w.set_fullscreen(if w.fullscreen().is_some() { None } else { Some(Fullscreen::Borderless(None)) });
        }
    }

    fn key(&mut self, event: KeyEvent, el: &ActiveEventLoop) {
        let PhysicalKey::Code(code) = event.physical_key else { return };
        let down = event.state == ElementState::Pressed;
        let ours = self.modifiers.control_key() && self.modifiers.alt_key() && self.modifiers.shift_key();
        if ours && down {
            match code {
                KeyCode::KeyF => return self.toggle_fullscreen(),
                KeyCode::KeyQ => return el.exit(),
                _ => {}
            }
        }
        let name = format!("{code:?}");
        if down {
            self.keys.insert(name.clone());
        } else if !self.keys.remove(&name) {
            // A release of a key pressed before the window had the keyboard.
            return;
        }
        self.send(Input::Key { code: name, down });
    }
}

impl ApplicationHandler<Event> for App {
    fn resumed(&mut self, el: &ActiveEventLoop) {
        if self.window.is_some() {
            return;
        }
        let attrs = Window::default_attributes().with_title(format!("{} · Mothr", self.args.name)).with_inner_size(LogicalSize::new(self.args.width.max(640), self.args.height.max(400)));
        let window = match el.create_window(attrs) {
            Ok(w) => Arc::new(w),
            Err(e) => {
                self.outcome = Some(Err(format!("couldn't open a window: {e}")));
                return el.exit();
            }
        };
        match Renderer::new(window.clone()) {
            Ok(r) => {
                tracing::info!("view: drawing on {}", r.adapter);
                self.renderer = Some(r);
            }
            Err(e) => {
                self.outcome = Some(Err(format!("couldn't draw in the window: {e:#}")));
                return el.exit();
            }
        }
        if self.args.fullscreen {
            window.set_fullscreen(Some(Fullscreen::Borderless(None)));
        }
        window.request_redraw();
        self.window = Some(window);
    }

    fn user_event(&mut self, el: &ActiveEventLoop, event: Event) {
        match event {
            Event::Welcome { width, height } => {
                // Fit the window to the picture's shape, within the screen.
                if let Some(w) = &self.window
                    && w.fullscreen().is_none()
                    && let Some(monitor) = w.current_monitor()
                {
                    let scale = monitor.scale_factor();
                    let screen = monitor.size().to_logical::<f64>(scale);
                    let fit = (screen.width * 0.9 / width as f64).min(screen.height * 0.85 / height as f64).min(1.0 / scale.max(1.0)).max(0.1);
                    let _ = w.request_inner_size(LogicalSize::new(width as f64 * fit, height as f64 * fit));
                }
            }
            Event::Frame => {
                if let Some(w) = &self.window {
                    w.request_redraw();
                }
            }
            Event::Ended(outcome) => {
                self.outcome = Some(outcome);
                el.exit();
            }
        }
    }

    fn window_event(&mut self, el: &ActiveEventLoop, _: WindowId, event: WindowEvent) {
        match event {
            WindowEvent::CloseRequested => el.exit(),
            WindowEvent::RedrawRequested => {
                if let Err(e) = self.draw() {
                    tracing::warn!("view: {e:#}");
                }
            }
            WindowEvent::Resized(_) => {
                if let Some(w) = &self.window {
                    w.request_redraw();
                }
            }
            WindowEvent::ModifiersChanged(m) => self.modifiers = m.state(),
            WindowEvent::Focused(false) => self.release_all(),
            WindowEvent::CursorMoved { position, .. } => {
                let (x, y) = self.place.fraction(position);
                self.send(Input::Move { x, y });
            }
            WindowEvent::MouseInput { state, button, .. } => {
                use winit::event::MouseButton as B;
                let button = match button {
                    B::Left => MouseButton::Left,
                    B::Right => MouseButton::Right,
                    B::Middle => MouseButton::Middle,
                    B::Back => MouseButton::Back,
                    B::Forward => MouseButton::Forward,
                    B::Other(_) => return,
                };
                let down = state == ElementState::Pressed;
                if down {
                    self.buttons.push(button);
                } else {
                    self.buttons.retain(|b| *b != button);
                }
                self.send(Input::Button { button, down });
            }
            WindowEvent::MouseWheel { delta, .. } => {
                let (dx, dy) = match delta {
                    MouseScrollDelta::LineDelta(x, y) => (x as f64, y as f64),
                    MouseScrollDelta::PixelDelta(p) => {
                        // About 40 pixels a click.
                        self.scroll.0 += p.x / 40.0;
                        self.scroll.1 += p.y / 40.0;
                        let whole = (self.scroll.0.trunc(), self.scroll.1.trunc());
                        self.scroll = (self.scroll.0 - whole.0, self.scroll.1 - whole.1);
                        whole
                    }
                };
                if dx != 0.0 || dy != 0.0 {
                    // winit: positive is up and left; Mothr's: down and right.
                    self.send(Input::Scroll { dx: -dx as f32, dy: -dy as f32 });
                }
            }
            WindowEvent::KeyboardInput { event, .. } => self.key(event, el),
            _ => {}
        }
    }

    fn exiting(&mut self, _: &ActiveEventLoop) {
        self.release_all();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pictures_are_letterboxed() {
        let p = Place::of((1920, 1080), (1000, 1000));
        assert_eq!((p.x, p.w), (0, 1000));
        assert_eq!(p.h, 563);
        assert_eq!(p.y, (1000 - 563) / 2);
        let (fx, fy) = p.fraction(PhysicalPosition::new(500.0, 500.0));
        assert!((fx - 0.5).abs() < 0.01 && (fy - 0.5).abs() < 0.01);
        assert_eq!(p.fraction(PhysicalPosition::new(-5.0, 0.0)), (0.0, 0.0));
    }
}
