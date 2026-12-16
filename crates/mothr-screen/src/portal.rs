//! GNOME, KDE and other Wayland desktops: one desktop-portal session for both the screen
//! (ScreenCast, its picture over PipeWire) and the mouse and keyboard (RemoteDesktop).
//!
//! The desktop asks its user the first time; Mothr keeps the restore token it gets back
//! (`screen/portal-token`), so later sessions start without asking, until the user revokes it.
//! That first time is when sharing is turned on at this computer ([`prepare`]).

use crate::capture::{Area, Frame, Source};
use anyhow::{Context as _, bail};
use ashpd::desktop::remote_desktop::{Axis, DeviceType, KeyState, RemoteDesktop, SelectDevicesOptions, StartOptions};
use ashpd::desktop::screencast::{CursorMode, OpenPipeWireRemoteOptions, Screencast, SelectSourcesOptions, SourceType};
use ashpd::desktop::{PersistMode, Session as PortalSession};
use std::os::fd::OwnedFd;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{Receiver, RecvTimeoutError, SyncSender, TrySendError, sync_channel};
use std::time::Duration;

/// A started portal session.
pub struct Session {
    proxy: RemoteDesktop,
    session: PortalSession<RemoteDesktop>,
    node: u32,
    /// The stream's size in the portal's (logical) units, for the pointer.
    size: (f64, f64),
    rt: tokio::runtime::Handle,
}

fn token_path(dir: &Path) -> PathBuf {
    crate::portal_token(dir)
}

/// Open the session; asks the user unless a saved token still works.
pub async fn open(dir: &Path) -> anyhow::Result<(Arc<Session>, OwnedFd)> {
    let proxy = RemoteDesktop::new().await.context("this desktop has no remote-desktop portal")?;
    let cast = Screencast::new().await.context("this desktop has no screen-cast portal")?;
    let session = proxy.create_session(Default::default()).await?;
    let token = std::fs::read_to_string(token_path(dir)).ok().map(|t| t.trim().to_string()).filter(|t| !t.is_empty());
    proxy
        .select_devices(&session, SelectDevicesOptions::default().set_devices(DeviceType::KEYBOARD | DeviceType::POINTER).set_persist_mode(PersistMode::ExplicitlyRevoked).set_restore_token(token.as_deref()))
        .await?
        .response()?;
    cast.select_sources(&session, SelectSourcesOptions::default().set_sources(SourceType::MONITOR).set_cursor_mode(CursorMode::EMBEDDED).set_multiple(false)).await?.response()?;
    let started = proxy.start(&session, None, StartOptions::default()).await?.response().map_err(|e| anyhow::anyhow!("the screen wasn't shared: {e}"))?;
    if let Some(t) = started.restore_token() {
        let _ = std::fs::create_dir_all(dir);
        let _ = std::fs::write(token_path(dir), t);
    }
    let stream = started.streams().first().cloned().context("no screen was chosen")?;
    if !started.devices().contains(DeviceType::POINTER) {
        tracing::warn!("screen: the portal gave no pointer; the viewer can watch but not control");
    }
    let (w, h) = stream.size().unwrap_or((1920, 1080));
    let fd = cast.open_pipe_wire_remote(&session, OpenPipeWireRemoteOptions::default()).await?;
    let me = Session { proxy, session, node: stream.pipe_wire_node_id(), size: (w as f64, h as f64), rt: tokio::runtime::Handle::current() };
    Ok((Arc::new(me), fd))
}

/// Ask once, now, while the user is at this computer, and keep the token.
pub async fn prepare(dir: &Path) -> anyhow::Result<()> {
    let (session, _fd) = open(dir).await?;
    let _ = session.session.close().await;
    Ok(())
}

/// What `mothr --screen-prepare <dir>` runs (the hub starts it when sharing is turned on).
pub fn prepare_main(dir: &Path) -> anyhow::Result<()> {
    let rt = tokio::runtime::Builder::new_current_thread().enable_all().build()?;
    rt.block_on(prepare(dir))
}

impl Session {
    fn call<F: std::future::Future<Output = Result<(), ashpd::Error>>>(&self, f: F) -> anyhow::Result<()> {
        Ok(self.rt.block_on(f)?)
    }

    pub fn move_to(&self, fx: f32, fy: f32) -> anyhow::Result<()> {
        let (x, y) = (fx.clamp(0.0, 1.0) as f64 * (self.size.0 - 1.0), fy.clamp(0.0, 1.0) as f64 * (self.size.1 - 1.0));
        self.call(self.proxy.notify_pointer_motion_absolute(&self.session, self.node, x, y, Default::default()))
    }

    /// A button by its Linux code (`BTN_LEFT`…).
    pub fn button(&self, code: u32, down: bool) -> anyhow::Result<()> {
        self.call(self.proxy.notify_pointer_button(&self.session, code as i32, state(down), Default::default()))
    }

    pub fn scroll(&self, dx: f32, dy: f32) -> anyhow::Result<()> {
        for (axis, v) in [(Axis::Vertical, dy), (Axis::Horizontal, dx)] {
            let steps = v.round() as i32;
            if steps != 0 {
                self.call(self.proxy.notify_pointer_axis_discrete(&self.session, axis, steps, Default::default()))?;
            }
        }
        Ok(())
    }

    /// A key by its evdev code.
    pub fn key(&self, evdev: u16, down: bool) -> anyhow::Result<()> {
        self.call(self.proxy.notify_keyboard_keycode(&self.session, evdev as i32, state(down), Default::default()))
    }

    pub fn close(&self) {
        let _ = self.rt.block_on(self.session.close());
    }
}

fn state(down: bool) -> KeyState {
    if down { KeyState::Pressed } else { KeyState::Released }
}

/// The session's picture, from PipeWire.
pub struct Capture {
    frames: Receiver<anyhow::Result<Frame>>,
    area: Area,
    quit: pipewire::channel::Sender<()>,
    _session: Arc<Session>,
}

impl Capture {
    pub fn start(session: Arc<Session>, fd: OwnedFd) -> anyhow::Result<Self> {
        let (tx, frames) = sync_channel(1);
        let (quit, quit_rx) = pipewire::channel::channel::<()>();
        let node = session.node;
        std::thread::Builder::new().name("mothr-pipewire".into()).spawn(move || {
            if let Err(e) = run(fd, node, tx.clone(), quit_rx) {
                let _ = tx.send(Err(e));
            }
        })?;
        let area = Area { x: 0, y: 0, width: session.size.0 as u32, height: session.size.1 as u32 };
        Ok(Self { frames, area, quit, _session: session })
    }
}

impl Source for Capture {
    fn next(&mut self, timeout: Duration) -> anyhow::Result<Option<Frame>> {
        match self.frames.recv_timeout(timeout) {
            Ok(frame) => frame.map(Some),
            Err(RecvTimeoutError::Timeout) => Ok(None),
            Err(RecvTimeoutError::Disconnected) => bail!("the desktop stopped sharing the screen"),
        }
    }

    fn area(&self) -> Area {
        self.area
    }
}

impl Drop for Capture {
    fn drop(&mut self) {
        let _ = self.quit.send(());
    }
}

/// PipeWire's loop: frames into `tx` until `quit`.
fn run(fd: OwnedFd, node: u32, tx: SyncSender<anyhow::Result<Frame>>, quit: pipewire::channel::Receiver<()>) -> anyhow::Result<()> {
    use pipewire::spa::param::ParamType;
    use pipewire::spa::param::format::{FormatProperties, MediaSubtype, MediaType};
    use pipewire::spa::param::format_utils;
    use pipewire::spa::param::video::{VideoFormat, VideoInfoRaw};
    use pipewire::spa::pod::{self, Pod, serialize::PodSerializer};
    use pipewire::spa::utils::{Direction, Fraction, Rectangle, SpaTypes};
    use pipewire::stream::{StreamFlags, StreamRc};

    pipewire::init();
    let main_loop = pipewire::main_loop::MainLoopRc::new(None)?;
    let context = pipewire::context::ContextRc::new(&main_loop, None)?;
    let core = context.connect_fd_rc(fd, None)?;
    let stream = StreamRc::new(
        core,
        "Mothr screen",
        pipewire::properties::properties! {
            *pipewire::keys::MEDIA_TYPE => "Video",
            *pipewire::keys::MEDIA_CATEGORY => "Capture",
            *pipewire::keys::MEDIA_ROLE => "Screen",
        },
    )?;
    let _listener = stream
        .add_local_listener_with_user_data(VideoInfoRaw::default())
        .param_changed(|_, format, id, param| {
            let Some(param) = param else { return };
            if id != ParamType::Format.as_raw() {
                return;
            }
            if let Ok((MediaType::Video, MediaSubtype::Raw)) = format_utils::parse_format(param) {
                let _ = format.parse(param);
            }
        })
        .process(move |stream, format| {
            let Some(mut buffer) = stream.dequeue_buffer() else { return };
            let datas = buffer.datas_mut();
            let Some(data) = datas.first_mut() else { return };
            let size = format.size();
            let (w, h) = (size.width as usize, size.height as usize);
            let chunk = data.chunk();
            let stride = if chunk.stride() > 0 { chunk.stride() as usize } else { w * 4 };
            let offset = chunk.offset() as usize;
            let Some(bytes) = data.data() else { return };
            if w == 0 || h == 0 || bytes.len() < offset + stride * (h - 1) + w * 4 {
                return;
            }
            let (bgra, opaque) = match format.format() {
                VideoFormat::BGRx => (true, true),
                VideoFormat::BGRA => (true, false),
                VideoFormat::RGBx => (false, true),
                VideoFormat::RGBA => (false, false),
                _ => return,
            };
            let row = w * 4;
            let mut out = vec![0u8; row * h];
            for y in 0..h {
                let from = offset + y * stride;
                out[y * row..(y + 1) * row].copy_from_slice(&bytes[from..from + row]);
            }
            if opaque {
                for px in out.as_chunks_mut::<4>().0 {
                    px[3] = 255;
                }
            }
            match tx.try_send(Ok(Frame { width: w as u32, height: h as u32, data: out, bgra })) {
                // The encoder is busy with the last one: this one is dropped, the next is newer.
                Ok(()) | Err(TrySendError::Full(_)) => {}
                Err(TrySendError::Disconnected(_)) => {}
            }
        })
        .register()?;

    let obj = pod::object!(
        SpaTypes::ObjectParamFormat,
        ParamType::EnumFormat,
        pod::property!(FormatProperties::MediaType, Id, MediaType::Video),
        pod::property!(FormatProperties::MediaSubtype, Id, MediaSubtype::Raw),
        pod::property!(FormatProperties::VideoFormat, Choice, Enum, Id, VideoFormat::BGRx, VideoFormat::BGRx, VideoFormat::BGRA, VideoFormat::RGBx, VideoFormat::RGBA),
        pod::property!(FormatProperties::VideoSize, Choice, Range, Rectangle, Rectangle { width: 1920, height: 1080 }, Rectangle { width: 1, height: 1 }, Rectangle { width: 8192, height: 8192 }),
        pod::property!(FormatProperties::VideoFramerate, Choice, Range, Fraction, Fraction { num: 60, denom: 1 }, Fraction { num: 0, denom: 1 }, Fraction { num: 240, denom: 1 }),
    );
    let values = PodSerializer::serialize(std::io::Cursor::new(Vec::new()), &pod::Value::Object(obj)).map_err(|e| anyhow::anyhow!("{e:?}"))?.0.into_inner();
    let mut params = [Pod::from_bytes(&values).context("a PipeWire format")?];
    stream.connect(Direction::Input, Some(node), StreamFlags::AUTOCONNECT | StreamFlags::MAP_BUFFERS, &mut params)?;
    let ml = main_loop.clone();
    let _quit = quit.attach(main_loop.loop_(), move |()| ml.quit());
    main_loop.run();
    Ok(())
}
