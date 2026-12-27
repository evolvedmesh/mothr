//! wlroots compositors (Hyprland, sway, river, labwc, Wayfire…): the screen through
//! `wlr-screencopy`, the mouse through `wlr-virtual-pointer`. Neither asks the user anything, and
//! both reach any output by name, Mothr's virtual ones included.

use crate::capture::{Area, Frame, Source};
use anyhow::{Context as _, bail};
use std::os::fd::{AsFd as _, AsRawFd as _, FromRawFd as _, OwnedFd};
use std::time::{Duration, Instant};
use wayland_client::globals::{GlobalList, GlobalListContents, registry_queue_init};
use wayland_client::protocol::{wl_buffer, wl_output, wl_registry, wl_seat, wl_shm, wl_shm_pool};
use wayland_client::{Connection, Dispatch, EventQueue, Proxy as _, QueueHandle, WEnum, delegate_noop};
use wayland_protocols_wlr::screencopy::v1::client::{zwlr_screencopy_frame_v1, zwlr_screencopy_manager_v1};
use wayland_protocols_wlr::virtual_pointer::v1::client::{zwlr_virtual_pointer_manager_v1, zwlr_virtual_pointer_v1};

use zwlr_screencopy_frame_v1::ZwlrScreencopyFrameV1 as CopyFrame;
use zwlr_screencopy_manager_v1::ZwlrScreencopyManagerV1 as CopyManager;
use zwlr_virtual_pointer_manager_v1::ZwlrVirtualPointerManagerV1 as PointerManager;
use zwlr_virtual_pointer_v1::ZwlrVirtualPointerV1 as VirtualPointer;

/// Whether the compositor offers screencopy.
pub fn available() -> bool {
    let Ok(conn) = Connection::connect_to_env() else { return false };
    let Ok((globals, _)) = registry_queue_init::<State>(&conn) else { return false };
    globals.contents().with_list(|l| l.iter().any(|g| g.interface == "zwlr_screencopy_manager_v1"))
}

/// The names of the outputs.
pub fn outputs() -> anyhow::Result<Vec<String>> {
    let (_, _, state) = connect()?;
    Ok(state.outputs.into_iter().map(|o| o.name).collect())
}

#[derive(Debug, Clone)]
struct Output {
    output: wl_output::WlOutput,
    name: String,
    x: i32,
    y: i32,
    width: i32,
    height: i32,
    /// Pictures a second, in thousandths; 0 when the compositor doesn't say.
    refresh: i32,
}

#[derive(Debug, Clone, Copy)]
struct BufferInfo {
    format: wl_shm::Format,
    width: u32,
    height: u32,
    stride: u32,
}

#[derive(Default)]
struct CopyState {
    info: Option<BufferInfo>,
    /// The compositor listed every buffer it accepts (version 3), or a version without the list.
    listed: bool,
    ready: bool,
    failed: bool,
    y_invert: bool,
}

#[derive(Default)]
struct State {
    outputs: Vec<Output>,
    copy: CopyState,
}

fn connect() -> anyhow::Result<(Connection, (GlobalList, EventQueue<State>), State)> {
    let conn = Connection::connect_to_env().context("couldn't reach the Wayland compositor")?;
    let (globals, mut queue) = registry_queue_init::<State>(&conn)?;
    let qh = queue.handle();
    let mut state = State::default();
    let outputs: Vec<(u32, u32)> = globals.contents().with_list(|l| l.iter().filter(|g| g.interface == "wl_output").map(|g| (g.name, g.version)).collect());
    for (i, (name, version)) in outputs.into_iter().enumerate() {
        let output = globals.registry().bind::<wl_output::WlOutput, _, _>(name, version.min(4), &qh, i);
        state.outputs.push(Output { output, name: format!("output-{i}"), x: 0, y: 0, width: 0, height: 0, refresh: 0 });
    }
    queue.roundtrip(&mut state)?;
    Ok((conn, (globals, queue), state))
}

fn pick(outputs: &[Output], display: Option<&str>) -> anyhow::Result<Output> {
    if let Some(name) = display
        && let Some(o) = outputs.iter().find(|o| o.name == name)
    {
        return Ok(o.clone());
    }
    outputs.first().cloned().context("the compositor has no output")
}

/// Three bytes a pixel, no alpha: all sway offers on some NVIDIA setups.
fn three_bytes(format: wl_shm::Format) -> bool {
    matches!(format, wl_shm::Format::Bgr888 | wl_shm::Format::Rgb888)
}

/// Memory shared with the compositor for one picture.
struct Shm {
    _fd: OwnedFd,
    ptr: *mut u8,
    size: usize,
    pool: wl_shm_pool::WlShmPool,
    buffer: wl_buffer::WlBuffer,
    info: (wl_shm::Format, u32, u32, u32),
}

impl Shm {
    fn new(shm: &wl_shm::WlShm, info: BufferInfo, qh: &QueueHandle<State>) -> anyhow::Result<Self> {
        let size = (info.stride * info.height) as usize;
        // SAFETY: plain libc calls; every result is checked before use.
        let fd = unsafe {
            let raw = libc::memfd_create(c"mothr-screen".as_ptr(), libc::MFD_CLOEXEC);
            if raw < 0 {
                bail!("memfd_create: {}", std::io::Error::last_os_error());
            }
            let fd = OwnedFd::from_raw_fd(raw);
            if libc::ftruncate(fd.as_raw_fd(), size as libc::off_t) < 0 {
                bail!("ftruncate: {}", std::io::Error::last_os_error());
            }
            fd
        };
        let ptr = unsafe { libc::mmap(std::ptr::null_mut(), size, libc::PROT_READ | libc::PROT_WRITE, libc::MAP_SHARED, fd.as_raw_fd(), 0) };
        if ptr == libc::MAP_FAILED {
            bail!("mmap: {}", std::io::Error::last_os_error());
        }
        let pool = shm.create_pool(fd.as_fd(), size as i32, qh, ());
        let buffer = pool.create_buffer(0, info.width as i32, info.height as i32, info.stride as i32, info.format, qh, ());
        Ok(Self { _fd: fd, ptr: ptr as *mut u8, size, pool, buffer, info: (info.format, info.width, info.height, info.stride) })
    }

    fn bytes(&self) -> &[u8] {
        // SAFETY: the mapping lives as long as self, and the compositor wrote it before `ready`.
        unsafe { std::slice::from_raw_parts(self.ptr, self.size) }
    }
}

impl Drop for Shm {
    fn drop(&mut self) {
        self.buffer.destroy();
        self.pool.destroy();
        unsafe { libc::munmap(self.ptr as *mut _, self.size) };
    }
}

/// Copies of one output, each made once something on it changed.
pub struct Screencopy {
    conn: Connection,
    queue: EventQueue<State>,
    state: State,
    manager: CopyManager,
    shm: wl_shm::WlShm,
    output: Output,
    buffer: Option<Shm>,
    pending: Option<CopyFrame>,
    /// The pending copy was asked for (it may outlast a `next` that timed out).
    asked: bool,
    /// Copies made so far (the first doesn't wait for a change).
    copies: u64,
    pace: Pace,
}

/// When to ask for the next copy. The compositor makes one at the output's next refresh after
/// it was asked, so asking a whole frame after the last copy means waiting for the refresh after
/// the one wanted: 60 a second from a 60 Hz output came out as 30 to 40.
struct Pace {
    every: Duration,
    /// Half a refresh of the output: how much before a copy is due to ask for it.
    early: Duration,
    due: Option<Instant>,
}

impl Pace {
    fn new(fps: u32, refresh: i32) -> Self {
        let every = Duration::from_secs_f64(1.0 / fps.clamp(1, 240) as f64);
        let period = if refresh > 0 { Duration::from_secs_f64(1000.0 / refresh as f64) } else { every };
        Self { every, early: period.min(every) / 2, due: None }
    }

    /// How long to wait before asking.
    fn wait(&self, now: Instant) -> Duration {
        self.due.map_or(Duration::ZERO, |d| d.saturating_duration_since(now + self.early))
    }

    /// A copy came. The next is due a frame after this one was, so small delays don't add up;
    /// after a pause, a frame from now.
    fn copied(&mut self, now: Instant) {
        self.due = Some(match self.due {
            Some(d) if now < d + self.every => d + self.every,
            _ => now + self.every,
        });
    }
}

// The Wayland objects are used only from the capture thread that owns this.
unsafe impl Send for Screencopy {}

impl Screencopy {
    pub fn open(display: Option<&str>, fps: u32) -> anyhow::Result<Self> {
        let (conn, (globals, queue), state) = connect()?;
        let qh = queue.handle();
        let manager: CopyManager = globals.bind(&qh, 1..=3, ()).context("the compositor doesn't offer screencopy")?;
        let shm: wl_shm::WlShm = globals.bind(&qh, 1..=1, ())?;
        let output = pick(&state.outputs, display)?;
        tracing::info!("screen: copying {} ({}x{} at {:.0} Hz)", output.name, output.width, output.height, output.refresh as f64 / 1000.0);
        let pace = Pace::new(fps, output.refresh);
        Ok(Self { conn, queue, state, manager, shm, output, buffer: None, pending: None, asked: false, copies: 0, pace })
    }

    /// Read and handle the compositor's events, waiting at most `timeout` for some.
    fn pump(&mut self, timeout: Duration) -> anyhow::Result<()> {
        self.queue.flush()?;
        self.queue.dispatch_pending(&mut self.state)?;
        if let Some(guard) = self.queue.prepare_read() {
            let mut fds = [libc::pollfd { fd: guard.connection_fd().as_raw_fd(), events: libc::POLLIN, revents: 0 }];
            let ms = timeout.as_millis().min(i32::MAX as u128) as i32;
            let n = unsafe { libc::poll(fds.as_mut_ptr(), 1, ms) };
            if n > 0 {
                guard.read()?;
            }
        }
        self.queue.dispatch_pending(&mut self.state)?;
        Ok(())
    }

    fn start_copy(&mut self) {
        self.state.copy = CopyState::default();
        self.asked = false;
        let qh = self.queue.handle();
        self.pending = Some(self.manager.capture_output(1, &self.output.output, &qh, ()));
    }
}

impl Source for Screencopy {
    fn next(&mut self, timeout: Duration) -> anyhow::Result<Option<Frame>> {
        if !self.asked {
            std::thread::sleep(self.pace.wait(Instant::now()));
        }
        let deadline = Instant::now() + timeout;
        if self.pending.is_none() {
            self.start_copy();
        }
        loop {
            let now = Instant::now();
            if now >= deadline {
                return Ok(None);
            }
            self.pump(deadline - now)?;
            let copy = &self.state.copy;
            if copy.failed {
                if let Some(f) = self.pending.take() {
                    f.destroy();
                }
                bail!("the compositor stopped the screen copy (did {} go away?)", self.output.name);
            }
            if !self.asked && copy.listed && !self.state.copy.ready {
                let info = copy.info.context("the compositor offers no buffer Mothr can read")?;
                let qh = self.queue.handle();
                if self.buffer.as_ref().is_none_or(|b| b.info != (info.format, info.width, info.height, info.stride)) {
                    self.buffer = Some(Shm::new(&self.shm, info, &qh)?);
                }
                let buffer = &self.buffer.as_ref().expect("just made").buffer;
                let frame = self.pending.as_ref().expect("a copy is pending");
                // After the first, wait for something to change instead of copying the same picture.
                if self.copies > 0 && frame.version() >= 2 { frame.copy_with_damage(buffer) } else { frame.copy(buffer) }
                self.asked = true;
            }
            if self.state.copy.ready {
                break;
            }
        }
        if let Some(f) = self.pending.take() {
            f.destroy();
        }
        self.copies += 1;
        self.pace.copied(Instant::now());
        let shm = self.buffer.as_ref().expect("copied into it");
        let (format, width, height, stride) = shm.info;
        let bgra = matches!(format, wl_shm::Format::Argb8888 | wl_shm::Format::Xrgb8888 | wl_shm::Format::Rgb888);
        let row = (width * 4) as usize;
        let mut data = vec![0u8; row * height as usize];
        let src = shm.bytes();
        for (y, out) in data.chunks_exact_mut(row).enumerate() {
            let from = if self.state.copy.y_invert { height as usize - 1 - y } else { y } * stride as usize;
            if three_bytes(format) {
                for (px, s) in out.as_chunks_mut::<4>().0.iter_mut().zip(src[from..from + width as usize * 3].as_chunks::<3>().0) {
                    *px = [s[0], s[1], s[2], 255];
                }
            } else {
                out.copy_from_slice(&src[from..from + row]);
            }
        }
        // The alpha of an X… format is undefined: make it opaque.
        if matches!(format, wl_shm::Format::Xrgb8888 | wl_shm::Format::Xbgr8888) {
            for px in data.as_chunks_mut::<4>().0 {
                px[3] = 255;
            }
        }
        // Start the next one now, so it's under way while this one is encoded.
        self.start_copy();
        let _ = self.conn.flush();
        Ok(Some(Frame { width, height, data, bgra }))
    }

    fn area(&self) -> Area {
        Area { x: 0, y: 0, width: self.output.width.max(1) as u32, height: self.output.height.max(1) as u32 }
    }
}

impl Drop for Screencopy {
    fn drop(&mut self) {
        if let Some(f) = self.pending.take() {
            f.destroy();
        }
        self.buffer = None;
        self.manager.destroy();
        let _ = self.conn.flush();
    }
}

/// A mouse of Mothr's own on one output.
pub struct Pointer {
    conn: Connection,
    pointer: VirtualPointer,
    /// Where to put the pointer: the output's own size (bound to it), or the whole layout.
    bound: bool,
    output: Output,
    layout: (i32, i32, u32, u32),
    started: Instant,
}

unsafe impl Send for Pointer {}

impl Pointer {
    pub fn open(display: Option<&str>) -> anyhow::Result<Self> {
        let (conn, (globals, queue), state) = connect()?;
        let qh = queue.handle();
        let manager: PointerManager = globals.bind(&qh, 1..=2, ()).context("the compositor doesn't offer a virtual pointer")?;
        let seat: Option<wl_seat::WlSeat> = globals.bind(&qh, 1..=1, ()).ok();
        let output = pick(&state.outputs, display)?;
        let bound = manager.version() >= 2;
        let pointer = if bound { manager.create_virtual_pointer_with_output(seat.as_ref(), Some(&output.output), &qh, ()) } else { manager.create_virtual_pointer(seat.as_ref(), &qh, ()) };
        let (x0, y0) = state.outputs.iter().fold((i32::MAX, i32::MAX), |(x, y), o| (x.min(o.x), y.min(o.y)));
        let (x1, y1) = state.outputs.iter().fold((i32::MIN, i32::MIN), |(x, y), o| (x.max(o.x + o.width), y.max(o.y + o.height)));
        let layout = (x0, y0, (x1 - x0).max(1) as u32, (y1 - y0).max(1) as u32);
        conn.flush()?;
        Ok(Self { conn, pointer, bound, output, layout, started: Instant::now() })
    }

    fn time(&self) -> u32 {
        self.started.elapsed().as_millis() as u32
    }

    /// To `fx`, `fy` (fractions of the output).
    pub fn move_to(&mut self, fx: f32, fy: f32) -> anyhow::Result<()> {
        let (w, h) = (self.output.width.max(1) as f32, self.output.height.max(1) as f32);
        let (x, y) = ((fx.clamp(0.0, 1.0) * (w - 1.0)) as u32, (fy.clamp(0.0, 1.0) * (h - 1.0)) as u32);
        let t = self.time();
        if self.bound {
            self.pointer.motion_absolute(t, x, y, w as u32, h as u32);
        } else {
            let (lx, ly, lw, lh) = self.layout;
            self.pointer.motion_absolute(t, (self.output.x - lx) as u32 + x, (self.output.y - ly) as u32 + y, lw, lh);
        }
        self.pointer.frame();
        Ok(self.conn.flush()?)
    }

    /// A button by its Linux code (`BTN_LEFT`…).
    pub fn button(&mut self, code: u32, down: bool) -> anyhow::Result<()> {
        let state = if down { wayland_client::protocol::wl_pointer::ButtonState::Pressed } else { wayland_client::protocol::wl_pointer::ButtonState::Released };
        self.pointer.button(self.time(), code, state);
        self.pointer.frame();
        Ok(self.conn.flush()?)
    }

    /// `dx`, `dy` in wheel clicks.
    pub fn scroll(&mut self, dx: f32, dy: f32) -> anyhow::Result<()> {
        use wayland_client::protocol::wl_pointer::Axis;
        let t = self.time();
        for (axis, v) in [(Axis::VerticalScroll, dy), (Axis::HorizontalScroll, dx)] {
            if v != 0.0 {
                // 15 is a wheel click in wl_pointer units.
                self.pointer.axis_discrete(t, axis, (v * 15.0) as f64, v.round() as i32);
            }
        }
        self.pointer.frame();
        Ok(self.conn.flush()?)
    }
}

impl Drop for Pointer {
    fn drop(&mut self) {
        self.pointer.destroy();
        let _ = self.conn.flush();
    }
}

impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for State {
    fn event(_: &mut Self, _: &wl_registry::WlRegistry, _: wl_registry::Event, _: &GlobalListContents, _: &Connection, _: &QueueHandle<Self>) {}
}

impl Dispatch<wl_output::WlOutput, usize> for State {
    fn event(state: &mut Self, _: &wl_output::WlOutput, event: wl_output::Event, i: &usize, _: &Connection, _: &QueueHandle<Self>) {
        let Some(o) = state.outputs.get_mut(*i) else { return };
        match event {
            wl_output::Event::Geometry { x, y, .. } => (o.x, o.y) = (x, y),
            wl_output::Event::Mode { flags: WEnum::Value(flags), width, height, refresh } if flags.contains(wl_output::Mode::Current) => (o.width, o.height, o.refresh) = (width, height, refresh),
            wl_output::Event::Name { name } => o.name = name,
            _ => {}
        }
    }
}

impl Dispatch<CopyFrame, ()> for State {
    fn event(state: &mut Self, frame: &CopyFrame, event: zwlr_screencopy_frame_v1::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
        use zwlr_screencopy_frame_v1::Event;
        let copy = &mut state.copy;
        match event {
            Event::Buffer { format: WEnum::Value(format), width, height, stride } => {
                let readable = three_bytes(format) || matches!(format, wl_shm::Format::Argb8888 | wl_shm::Format::Xrgb8888 | wl_shm::Format::Abgr8888 | wl_shm::Format::Xbgr8888);
                if readable && copy.info.is_none() {
                    copy.info = Some(BufferInfo { format, width, height, stride });
                }
                // Before version 3 there is no list's end to wait for.
                if frame.version() < 3 {
                    copy.listed = true;
                }
            }
            Event::BufferDone => copy.listed = true,
            Event::Flags { flags: WEnum::Value(flags) } => copy.y_invert = flags.contains(zwlr_screencopy_frame_v1::Flags::YInvert),
            Event::Ready { .. } => copy.ready = true,
            Event::Failed => copy.failed = true,
            _ => {}
        }
    }
}

delegate_noop!(State: ignore wl_shm::WlShm);
delegate_noop!(State: wl_shm_pool::WlShmPool);
delegate_noop!(State: ignore wl_buffer::WlBuffer);
delegate_noop!(State: ignore wl_seat::WlSeat);
delegate_noop!(State: CopyManager);
delegate_noop!(State: PointerManager);
delegate_noop!(State: VirtualPointer);

#[cfg(test)]
mod tests {
    use super::*;

    /// Copies a second from an output, each made at the refresh after it was asked for and
    /// then worked on for `busy`.
    fn rate(fps: u32, hz: u32, busy: Duration) -> f64 {
        let start = Instant::now();
        let refresh = Duration::from_secs(1) / hz;
        let mut pace = Pace::new(fps, hz as i32 * 1000);
        let (mut now, mut copies) = (start, 0);
        while now - start < Duration::from_secs(4) {
            now += pace.wait(now);
            let n = (now - start).as_nanos() / refresh.as_nanos() + 1;
            now = start + refresh * n as u32 + Duration::from_micros(300);
            pace.copied(now);
            copies += 1;
            now += busy;
        }
        copies as f64 / 4.0
    }

    #[test]
    fn every_refresh_that_is_wanted_is_copied() {
        let busy = Duration::from_millis(3);
        for (fps, hz) in [(60, 60), (120, 120), (60, 120), (60, 165), (30, 60), (90, 165), (60, 75)] {
            let got = rate(fps, hz, busy);
            assert!((got - fps as f64).abs() <= fps as f64 * 0.04, "{fps} fps from {hz} Hz: {got}");
        }
        // No more than the output has.
        assert!((rate(120, 60, busy) - 60.0).abs() < 1.0);
    }
}
