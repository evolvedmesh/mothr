//! The viewer: another computer's screen in a window of its own, the mouse and keyboard sent
//! back. The desktop app runs it as a process of its own (`mothr --screen-view`, the arguments
//! as a JSON line on stdin), so a stream that fails never takes the app with it. It prints
//! `connected` on stdout once the host streams, and why it stopped on stderr.
//!
//! The viewer either controls the other computer or it doesn't. While it does, every key goes
//! there, the system's own shortcuts too where the system lets a window have them
//! ([`crate::grab`]). Escape five times in a row gives the keyboard and mouse back to this
//! computer; a click on the picture takes them again. The control panel shows which it is: always
//! while not controlling, else when the pointer rests at the window's top edge.
//!
//! Ctrl+Alt+Shift+F toggles full screen; Ctrl+Alt+Shift+Q closes the window.

use crate::codec::Decoder;
use crate::grab::Grab;
use crate::hold::{Down, Escapes};
use crate::net;
use crate::panel::{Action, Panel, Shown};
use crate::proto::{self, FrameHeader, Hello, Input, MouseButton, ToHost, ToViewer};
use crate::render::Renderer;
use crate::yuv::Picture;
use anyhow::{Context as _, bail};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use winit::application::ApplicationHandler;
use winit::dpi::{LogicalSize, PhysicalPosition};
use winit::event::{ElementState, MouseScrollDelta, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop, EventLoopProxy};
use winit::keyboard::{KeyCode, PhysicalKey};
use winit::platform::scancode::PhysicalKeyExtScancode as _;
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
    Welcome { width: u32, height: u32, problem: Option<String>, watch_only: bool },
    Frame,
    /// How the stream does, once a second.
    Stats(String),
    /// A key from the system's hook (Windows): its scan code, and whether it went down.
    Key(u32, bool),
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
    let mut app = App {
        args,
        to_host,
        slot,
        proxy: event_loop.create_proxy(),
        window: None,
        renderer: None,
        picture: None,
        place: Place::default(),
        held: true,
        focused: false,
        unfocused: None,
        grab: Grab::none(),
        escapes: Escapes::default(),
        down: Down::default(),
        keys: HashSet::new(),
        buttons: Vec::new(),
        scroll: (0.0, 0.0),
        pointer: None,
        panel: Panel::default(),
        panel_open: false,
        panel_until: None,
        edge_since: None,
        problem: None,
        watch_only: false,
        stats: String::new(),
        outcome: None,
    };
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
        Some(ToViewer::Welcome { width, height, problem, watch_only, .. }) => {
            let _ = proxy.send_event(Event::Welcome { width, height, problem, watch_only });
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
        let proxy = proxy.clone();
        std::thread::Builder::new().name("mothr-decode".into()).spawn(move || decode_loop(frames_rx, slot, proxy, to_host))?;
    }
    let (frames, bytes) = (std::sync::atomic::AtomicU32::new(0), std::sync::atomic::AtomicUsize::new(0));
    use std::sync::atomic::Ordering::Relaxed;
    let stats = async {
        let mut every = tokio::time::interval(Duration::from_secs(1));
        every.tick().await;
        loop {
            every.tick().await;
            let text = describe(frames.swap(0, Relaxed), bytes.swap(0, Relaxed), conn.rtt());
            if proxy.send_event(Event::Stats(text)).is_err() {
                std::future::pending::<()>().await;
            }
        }
    };
    let video = async {
        let mut uni = conn.accept_uni().await?;
        loop {
            let mut buf = Vec::new();
            match proto::read_frame(&mut uni, &mut buf).await? {
                Some(header) => {
                    frames.fetch_add(1, Relaxed);
                    bytes.fetch_add(buf.len(), Relaxed);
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
        () = stats => String::new(),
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

/// A second of the stream, for the panel. A still screen sends nothing, which is no bad sign.
fn describe(frames: u32, bytes: usize, round_trip: Duration) -> String {
    let mbits = bytes as f64 * 8.0 / 1e6;
    let ms = (round_trip.as_secs_f64() * 1000.0).round().max(1.0);
    if frames == 0 { format!("still · {ms:.0} ms") } else if mbits < 9.95 { format!("{frames} fps · {mbits:.1} Mbit/s · {ms:.0} ms") } else { format!("{frames} fps · {mbits:.0} Mbit/s · {ms:.0} ms") }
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

/// How long the panel stays after the stream opens, and after the pointer leaves it.
const PANEL_FIRST: Duration = Duration::from_secs(6);
const PANEL_AFTER: Duration = Duration::from_millis(900);
/// How long the pointer rests at the top edge before the panel comes (the other computer has
/// things up there too).
const EDGE_REST: Duration = Duration::from_millis(250);
/// A window losing the keyboard for less than this didn't lose it: an X11 grab does that.
const BLINK: Duration = Duration::from_millis(150);

struct App {
    args: ViewArgs,
    to_host: tokio::sync::mpsc::UnboundedSender<ToHost>,
    slot: Arc<Mutex<Slot>>,
    proxy: EventLoopProxy<Event>,
    window: Option<Arc<Window>>,
    renderer: Option<Renderer>,
    /// The size of the picture being shown.
    picture: Option<(u32, u32)>,
    place: Place,
    /// Keyboard and mouse go to the other computer (while this window has the focus).
    held: bool,
    focused: bool,
    /// When the window lost the focus, while the grab may be what took it.
    unfocused: Option<Instant>,
    grab: Grab,
    escapes: Escapes,
    down: Down,
    /// Keys and buttons held down on the other computer.
    keys: HashSet<String>,
    buttons: Vec<MouseButton>,
    /// Smooth scrolling not yet a whole click.
    scroll: (f64, f64),
    /// Where the pointer is, while it's in the window.
    pointer: Option<PhysicalPosition<f64>>,
    panel: Panel,
    panel_open: bool,
    panel_until: Option<Instant>,
    /// Since when the pointer rests at the top edge.
    edge_since: Option<Instant>,
    problem: Option<String>,
    watch_only: bool,
    stats: String,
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

    fn redraw(&self) {
        if let Some(w) = &self.window {
            w.request_redraw();
        }
    }

    /// Take the keyboard and mouse to the other computer, or give them back to this one.
    fn hold(&mut self, held: bool) {
        self.held = held && !self.watch_only;
        self.escapes = Escapes::default();
        if !self.held {
            self.release_all();
        }
        // Say how to get out, each time.
        self.panel_until = self.held.then(|| Instant::now() + PANEL_FIRST / 2);
        self.follow();
        self.redraw();
    }

    /// The system's shortcuts are taken exactly while the keys go to the other computer.
    fn follow(&mut self) {
        let inside = self.pointer.is_some() || !self.grab.follows_pointer();
        self.grab.set(self.held && self.focused && inside);
    }

    fn lost_focus(&mut self) {
        self.focused = false;
        self.unfocused = None;
        self.release_all();
        self.down.clear();
        self.follow();
    }

    fn width(&self) -> u32 {
        self.window.as_ref().map_or(1, |w| w.inner_size().width.max(1))
    }

    fn on_panel(&self) -> bool {
        self.panel_open && self.pointer.is_some_and(|p| self.panel.contains(self.width(), p.x, p.y))
    }

    /// Open or close the panel as time passes; when to look again.
    fn tick(&mut self) -> Option<Instant> {
        let now = Instant::now();
        if self.unfocused.is_some_and(|t| now >= t + BLINK) {
            self.lost_focus();
        }
        if self.on_panel() {
            self.panel_until = Some(now + PANEL_AFTER);
        } else if self.edge_since.is_some_and(|t| now >= t + EDGE_REST) {
            self.edge_since = None;
            self.panel_until = Some(now + PANEL_AFTER * 2);
        }
        if self.panel_until.is_some_and(|t| now >= t) {
            self.panel_until = None;
        }
        let open = !self.held || self.panel_until.is_some();
        if open != self.panel_open {
            self.panel_open = open;
            self.redraw();
        }
        [self.unfocused.map(|t| t + BLINK), self.edge_since.map(|t| t + EDGE_REST), self.panel_until].into_iter().flatten().min()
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
        let panel = self.panel_open.then(|| {
            let shown = Shown {
                name: self.args.name.clone(),
                held: self.held,
                fullscreen: window.fullscreen().is_some(),
                stats: self.stats.clone(),
                problem: self.problem.clone(),
                shortcuts: self.grab.works(),
                watch_only: self.watch_only,
                hover: self.pointer.and_then(|p| self.panel.hit(size.width, p.x, p.y)),
                scale: (window.scale_factor() * 100.0).round() as u32,
                room: size.width,
            };
            if self.panel.show(&shown) {
                let i = &self.panel.image;
                renderer.set_panel(i.width, i.height, &i.data);
            }
            self.panel.place(size.width)
        });
        renderer.draw((place.x, place.y, place.w, place.h), !self.held && !self.watch_only, panel)
    }

    fn toggle_fullscreen(&self) {
        if let Some(w) = &self.window {
            w.set_fullscreen(if w.fullscreen().is_some() { None } else { Some(Fullscreen::Borderless(None)) });
        }
    }

    fn act(&mut self, action: Action, el: &ActiveEventLoop) {
        match action {
            Action::Control => self.hold(!self.held),
            Action::Fullscreen => self.toggle_fullscreen(),
            Action::Close => el.exit(),
        }
    }

    fn key(&mut self, code: KeyCode, down: bool, el: &ActiveEventLoop) {
        let fresh = down && self.down.press(code);
        if !down {
            self.down.release(code);
        }
        if down && self.down.ours() && matches!(code, KeyCode::KeyF | KeyCode::KeyQ) {
            if fresh {
                self.act(if code == KeyCode::KeyF { Action::Fullscreen } else { Action::Close }, el);
            }
            return;
        }
        if fresh && self.held && self.escapes.press(code, Instant::now()) {
            return self.hold(false);
        }
        // winit's names are the W3C ones, but for the logo keys (`keys::find` knows those).
        let name = format!("{code:?}");
        if down {
            // One pressed before its keys went to the other computer isn't pressed there.
            if !self.held || !(fresh || self.keys.contains(&name)) {
                return;
            }
            self.keys.insert(name.clone());
        } else if !self.keys.remove(&name) {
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
        let proxy = self.proxy.clone();
        self.grab = Grab::new(&window, move |scan, down| {
            let _ = proxy.send_event(Event::Key(scan, down));
        });
        self.panel_until = Some(Instant::now() + PANEL_FIRST);
        window.request_redraw();
        self.window = Some(window);
    }

    fn user_event(&mut self, el: &ActiveEventLoop, event: Event) {
        match event {
            Event::Welcome { width, height, problem, watch_only } => {
                (self.problem, self.watch_only) = (problem, watch_only);
                self.panel_until = Some(Instant::now() + PANEL_FIRST);
                if watch_only {
                    self.hold(false);
                }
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
            Event::Stats(stats) => {
                self.stats = stats;
                if self.panel_open {
                    self.redraw();
                }
            }
            Event::Key(scan, down) => {
                if let PhysicalKey::Code(code) = PhysicalKey::from_scancode(scan) {
                    self.key(code, down, el);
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
            WindowEvent::Focused(true) => {
                (self.focused, self.unfocused) = (true, None);
                self.follow();
            }
            WindowEvent::Focused(false) if self.grab.follows_pointer() => self.unfocused = Some(Instant::now()),
            WindowEvent::Focused(false) => self.lost_focus(),
            WindowEvent::CursorLeft { .. } => {
                (self.pointer, self.edge_since) = (None, None);
                self.follow();
                if self.panel_open {
                    self.redraw();
                }
            }
            WindowEvent::CursorMoved { position, .. } => {
                let entered = self.pointer.replace(position).is_none();
                if entered {
                    self.follow();
                }
                let edge = position.y < 3.0 * self.window.as_ref().map_or(1.0, |w| w.scale_factor());
                self.edge_since = (edge && self.buttons.is_empty()).then(|| self.edge_since.unwrap_or_else(Instant::now));
                if self.panel_open {
                    // What's under the pointer lights up.
                    self.redraw();
                }
                // A drag that began on the picture goes on under the panel.
                if self.held && (!self.on_panel() || !self.buttons.is_empty()) {
                    let (x, y) = self.place.fraction(position);
                    self.send(Input::Move { x, y });
                }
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
                if state == ElementState::Released {
                    // Only what was pressed there.
                    if self.buttons.contains(&button) {
                        self.buttons.retain(|b| *b != button);
                        self.send(Input::Button { button, down: false });
                    }
                    return;
                }
                if self.on_panel() {
                    if let Some(action) = self.pointer.and_then(|p| self.panel.hit(self.width(), p.x, p.y)).filter(|_| button == MouseButton::Left) {
                        self.act(action, el);
                    }
                } else if self.held {
                    self.buttons.push(button);
                    self.send(Input::Button { button, down: true });
                } else {
                    // The click that takes control does only that.
                    self.hold(true);
                }
            }
            WindowEvent::MouseWheel { delta, .. } if self.held && !self.on_panel() => {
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
            WindowEvent::KeyboardInput { event, is_synthetic, .. } => {
                // Synthetic presses are of keys that were down before the window had the focus.
                if let PhysicalKey::Code(code) = event.physical_key
                    && !(is_synthetic && event.state == ElementState::Pressed)
                {
                    self.key(code, event.state == ElementState::Pressed, el);
                }
            }
            _ => {}
        }
    }

    fn about_to_wait(&mut self, el: &ActiveEventLoop) {
        el.set_control_flow(self.tick().map_or(ControlFlow::Wait, ControlFlow::WaitUntil));
    }

    fn exiting(&mut self, _: &ActiveEventLoop) {
        self.release_all();
        // Before the window it belongs to.
        self.grab = Grab::none();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stats_read_plainly() {
        assert_eq!(describe(60, 1_500_000, Duration::from_micros(8_400)), "60 fps · 12 Mbit/s · 8 ms");
        assert_eq!(describe(3, 25_000, Duration::from_micros(200)), "3 fps · 0.2 Mbit/s · 1 ms");
        assert_eq!(describe(0, 0, Duration::from_millis(61)), "still · 61 ms");
    }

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
