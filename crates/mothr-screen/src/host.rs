//! The hub's side of sharing this screen: whether it is on, what it can do here, and a stream
//! process (the desktop app's `--screen-serve`, [`crate::serve`]) for each viewer that asks.

use crate::capture::Backend;
use anyhow::{Context as _, bail};
use chrono::{DateTime, Utc};
use mothr_core::{ScreenSettings, ScreenStatus, SessionGrant, SessionRequest};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;
use tokio::io::AsyncWriteExt as _;
use tokio::sync::{Mutex, oneshot};

/// What the hub tells the stream process (one JSON line on its stdin).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ServeArgs {
    pub token: String,
    pub viewer: String,
    /// The largest picture the viewer wants.
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    /// 0: from the size.
    pub bitrate_kbps: u32,
    /// Make a display for the viewer, where the system can.
    pub virtual_display: bool,
    /// The real display to stream; `None`: the first.
    pub display: Option<String>,
    pub host_name: String,
}

/// What the stream process answers (one JSON line on its stdout).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Ready {
    pub port: u16,
    pub fingerprint: String,
}

/// At most this many viewers at once.
const MAX_STREAMS: usize = 4;

pub struct Host {
    dir: PathBuf,
    /// The program that runs a stream: the desktop app ([`crate::app_binary`]).
    program: Option<PathBuf>,
    name: String,
    inner: Mutex<Inner>,
}

#[derive(Default)]
struct Inner {
    settings: ScreenSettings,
    live: Vec<Live>,
    next_id: u64,
    last: Option<(String, DateTime<Utc>)>,
    /// What went wrong last (cleared when sharing is turned on again).
    error: Option<String>,
}

struct Live {
    id: u64,
    viewer: String,
    stop: Option<oneshot::Sender<()>>,
}

impl Host {
    pub fn new(dir: PathBuf, program: Option<PathBuf>, name: String) -> Arc<Self> {
        Arc::new(Self { dir, program, name, inner: Mutex::new(Inner::default()) })
    }

    /// Follow the settings: turning sharing off ends every stream.
    pub async fn apply(self: &Arc<Self>, settings: &ScreenSettings) {
        let turned_on = {
            let mut inner = self.inner.lock().await;
            let was = inner.settings.share;
            inner.settings = settings.clone();
            if !settings.share {
                end_all(&mut inner);
            }
            if settings.share && !was {
                inner.error = None;
            }
            settings.share && !was
        };
        // On a portal desktop, the first time: ask now, while someone is at this computer.
        #[cfg(target_os = "linux")]
        if turned_on && Backend::current() == Ok(Backend::Portal) && !crate::portal_prepared(&self.dir) && let Some(program) = self.program.clone() {
            let this = self.clone();
            tokio::spawn(async move {
                if let Err(e) = prepare(&program, &this.dir).await {
                    tracing::warn!("screen: the desktop didn't allow sharing: {e:#}");
                    this.inner.lock().await.error = Some(format!("This desktop didn't allow sharing the screen ({e}). Turn sharing off and on to be asked again."));
                }
            });
        }
        #[cfg(not(target_os = "linux"))]
        let _ = turned_on;
    }

    /// End every stream (the hub is stopping).
    pub async fn stop(&self) {
        end_all(&mut *self.inner.lock().await);
    }

    pub async fn status(&self) -> ScreenStatus {
        let inner = self.inner.lock().await;
        let backend = Backend::current();
        let (capture, mut error) = match &backend {
            Ok(b) => (Some(b.describe()), None),
            Err(why) => (None, Some(why.clone())),
        };
        if error.is_none() && self.program.is_none() {
            error = Some(NO_APP.into());
        }
        if error.is_none() {
            error = inner.error.clone();
        }
        ScreenStatus {
            capture,
            running: inner.settings.share && backend.is_ok(),
            virtual_display: crate::display::support(),
            watching: inner.live.iter().map(|l| l.viewer.clone()).collect(),
            last_session: inner.last.clone(),
            error,
            warning: backend.ok().and_then(|b| crate::input_warning(b, &self.dir)),
        }
    }

    /// A viewer asks to see the screen: start a stream for it.
    pub async fn session(self: &Arc<Self>, req: &SessionRequest) -> anyhow::Result<SessionGrant> {
        let (settings, id) = {
            let mut inner = self.inner.lock().await;
            if !inner.settings.share {
                bail!("Screen sharing is off on {}. Turn it on there (Remote → This computer).", self.name);
            }
            if inner.live.len() >= MAX_STREAMS {
                bail!("{} is already showing its screen to {} computers.", self.name, inner.live.len());
            }
            inner.next_id += 1;
            (inner.settings.clone(), inner.next_id)
        };
        Backend::current().map_err(anyhow::Error::msg)?;
        let Some(program) = &self.program else { bail!(NO_APP) };
        let token = crate::new_token();
        let args = ServeArgs {
            token: token.clone(),
            viewer: req.viewer.clone(),
            width: if req.width > 0 { req.width } else { 1920 },
            height: if req.height > 0 { req.height } else { 1080 },
            fps: if req.fps > 0 { req.fps } else { settings.fps },
            bitrate_kbps: req.bitrate_kbps,
            virtual_display: settings.virtual_display,
            display: settings.display.clone(),
            host_name: self.name.clone(),
        };
        std::fs::create_dir_all(&self.dir)?;
        let (mut child, ready) = spawn(program, &args, &self.dir.join("stream.log")).await?;
        let (stop_tx, stop_rx) = oneshot::channel();
        {
            let mut inner = self.inner.lock().await;
            inner.live.push(Live { id, viewer: req.viewer.clone(), stop: Some(stop_tx) });
            inner.last = Some((req.viewer.clone(), Utc::now()));
        }
        let this = self.clone();
        tokio::spawn(async move {
            tokio::select! {
                status = child.wait() => {
                    if let Ok(s) = status && !s.success() {
                        tracing::warn!("screen: a stream ended with {s} (see screen/stream.log)");
                    }
                }
                _ = stop_rx => {
                    let _ = child.kill().await;
                }
            }
            this.inner.lock().await.live.retain(|l| l.id != id);
        });
        Ok(SessionGrant { port: ready.port, token, fingerprint: ready.fingerprint })
    }
}

const NO_APP: &str = "Sharing the screen needs the Mothr app on this computer, next to its hub.";

/// The stream process's own end of the deal, for the hub: start it and read its answer.
pub async fn spawn(program: &std::path::Path, args: &ServeArgs, log: &std::path::Path) -> anyhow::Result<(tokio::process::Child, Ready)> {
    use tokio::io::AsyncBufReadExt as _;
    let mut cmd = tokio::process::Command::new(program);
    mothr_core::process::no_window(cmd.as_std_mut());
    cmd.arg(crate::SERVE_ARG).stdin(std::process::Stdio::piped()).stdout(std::process::Stdio::piped()).kill_on_drop(true);
    if let Ok(f) = std::fs::OpenOptions::new().create(true).append(true).open(log) {
        cmd.stderr(f);
    } else {
        cmd.stderr(std::process::Stdio::null());
    }
    // On Wayland, never reach the X server too: input would go to both.
    if std::env::var_os("WAYLAND_DISPLAY").is_some_and(|v| !v.is_empty()) {
        cmd.env_remove("DISPLAY");
    }
    let mut child = cmd.spawn().with_context(|| format!("couldn't start {}", program.display()))?;
    let mut stdin = child.stdin.take().context("no stdin")?;
    stdin.write_all(format!("{}\n", serde_json::to_string(args)?).as_bytes()).await?;
    drop(stdin);
    let stdout = child.stdout.take().context("no stdout")?;
    let mut lines = tokio::io::BufReader::new(stdout).lines();
    let line = tokio::time::timeout(Duration::from_secs(15), lines.next_line()).await.context("the stream didn't start")??;
    let Some(line) = line else {
        let status = child.wait().await?;
        let tail = crate::log_tail(log, 3).unwrap_or_default();
        bail!("the stream stopped at once ({status}). {tail}");
    };
    let ready: Ready = serde_json::from_str(&line).with_context(|| format!("the stream said {line:?}"))?;
    Ok((child, ready))
}

/// Ask the desktop portal once, through the app (`--screen-prepare`); it keeps the token.
#[cfg(target_os = "linux")]
async fn prepare(program: &std::path::Path, dir: &std::path::Path) -> anyhow::Result<()> {
    let mut cmd = tokio::process::Command::new(program);
    mothr_core::process::no_window(cmd.as_std_mut());
    cmd.arg(crate::PREPARE_ARG).arg(dir).stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::piped()).kill_on_drop(true);
    if std::env::var_os("WAYLAND_DISPLAY").is_some_and(|v| !v.is_empty()) {
        cmd.env_remove("DISPLAY");
    }
    // The user has a while to answer the desktop's dialog.
    let out = tokio::time::timeout(Duration::from_secs(300), cmd.output()).await.context("no answer from the desktop")??;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr);
        bail!("{}", err.lines().rev().find(|l| !l.trim().is_empty()).unwrap_or("it ended with an error").trim());
    }
    Ok(())
}

fn end_all(inner: &mut Inner) {
    for live in &mut inner.live {
        if let Some(stop) = live.stop.take() {
            let _ = stop.send(());
        }
    }
}
