//! Viewing another computer's screen, and joining a computer found nearby, as the desktop does
//! them. No GPUI here: these run on the tokio runtime and report progress through a callback.
//!
//! Viewing: the other computer's hub starts a stream for this computer and says where it waits
//! and how to get in (a one-time token and the stream's certificate); this computer opens it in
//! a window of its own, a process of its own (`mothr --screen-view`, `mothr_screen::view`).

use mothr_client::local::{HubClient, Target};
use mothr_core::{Hello, JoinAnswer, JoinAsk, ScreenSettings, SessionRequest};
use mothr_screen::view::ViewArgs;
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncBufReadExt as _, AsyncReadExt as _, AsyncWriteExt as _};

/// How long to wait for someone at the other computer to allow a join.
const JOIN_WAIT: Duration = Duration::from_secs(10 * 60);
/// The argument that makes `mothr` a viewer window instead of the app.
pub use mothr_screen::VIEW_ARG;

/// Run one of screen sharing's own processes: `arg` is one of `mothr_screen`'s `*_ARG`s.
pub fn run_helper(arg: &str) -> anyhow::Result<()> {
    match arg {
        mothr_screen::VIEW_ARG => mothr_screen::view::main(),
        mothr_screen::SERVE_ARG => mothr_screen::serve::main(),
        #[cfg(target_os = "linux")]
        mothr_screen::PREPARE_ARG => {
            let dir = std::env::args_os().nth(2).map(std::path::PathBuf::from).unwrap_or_else(mothr_screen::screen_dir);
            mothr_screen::portal::prepare_main(&dir)
        }
        _ => anyhow::bail!("{arg} isn't something this system needs"),
    }
}
/// How long the other computer may take to start streaming (its desktop may ask its user).
const STREAM_WAIT: Duration = Duration::from_secs(150);

/// This computer's name, as other computers list it.
pub fn my_name() -> String {
    mothr_remote::computer_name().unwrap_or_else(|| "Mothr desktop".into())
}

/// The address the stream comes from, for a computer reached through `target`.
pub async fn stream_host(target: &Target) -> anyhow::Result<String> {
    match target {
        Target::Local => anyhow::bail!("that's this computer"),
        Target::Link { base, .. } => host_of(base).ok_or_else(|| anyhow::anyhow!("{base} has no host")),
        Target::Ssh { target, .. } => Ok(ssh_hostname(&target.host).await.unwrap_or_else(|| target.short_name())),
    }
}

/// The host of a URL (`https://box.tail1.ts.net:7878/` → `box.tail1.ts.net`).
fn host_of(url: &str) -> Option<String> {
    let rest = url.split_once("://").map_or(url, |(_, r)| r);
    let authority = rest.split(['/', '?', '#']).next()?;
    let authority = authority.rsplit_once('@').map_or(authority, |(_, h)| h);
    let host = if let Some(v6) = authority.strip_prefix('[') { v6.split(']').next()? } else { authority.split(':').next()? };
    (!host.is_empty()).then(|| host.to_string())
}

/// The host name `ssh` would connect to for `host` (which may be a `~/.ssh/config` alias).
async fn ssh_hostname(host: &str) -> Option<String> {
    let mut cmd = tokio::process::Command::new("ssh");
    mothr_core::process::no_window(cmd.as_std_mut());
    let out = tokio::time::timeout(Duration::from_secs(5), cmd.args(["-G", host]).stdin(std::process::Stdio::null()).output()).await.ok()?.ok()?;
    String::from_utf8_lossy(&out.stdout).lines().find_map(|l| l.strip_prefix("hostname ").map(|h| h.trim().to_string()))
}

/// Open `hub`'s screen in a window; `size` is the largest picture this screen shows, in pixels.
/// Returns once the stream shows. `step` hears what is going on.
pub async fn view(hub: Arc<HubClient>, name: String, settings: ScreenSettings, size: (u32, u32), step: impl Fn(String)) -> anyhow::Result<()> {
    let host = stream_host(hub.target()).await?;
    step(format!("Asking {name} to share…"));
    let me = my_name();
    let request = SessionRequest { viewer: me.clone(), width: size.0, height: size.1, fps: settings.fps, bitrate_kbps: settings.bitrate_kbps };
    let grant = hub.screen_session(&request).await?;
    step(format!("Opening {name}…"));
    let args = ViewArgs { host, port: grant.port, fingerprint: grant.fingerprint, token: grant.token, viewer: me, name: name.clone(), width: 1280, height: 800, fullscreen: settings.fullscreen };
    let exe = std::env::current_exe()?;
    let mut cmd = tokio::process::Command::new(exe);
    mothr_core::process::no_window(cmd.as_std_mut());
    cmd.arg(VIEW_ARG).stdin(std::process::Stdio::piped()).stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::piped());
    let mut child = cmd.spawn()?;
    let mut stdin = child.stdin.take().ok_or_else(|| anyhow::anyhow!("no stdin"))?;
    stdin.write_all(format!("{}\n", serde_json::to_string(&args)?).as_bytes()).await?;
    drop(stdin);
    let mut stdout = tokio::io::BufReader::new(child.stdout.take().ok_or_else(|| anyhow::anyhow!("no stdout"))?).lines();
    let mut stderr = child.stderr.take().ok_or_else(|| anyhow::anyhow!("no stderr"))?;
    let first = tokio::time::timeout(STREAM_WAIT, stdout.next_line()).await;
    match first {
        Ok(Ok(Some(line))) if line.trim() == "connected" => {
            // Reap it when its window closes, and say why it stopped.
            tokio::spawn(async move {
                let mut why = String::new();
                let _ = stderr.read_to_string(&mut why).await;
                let status = child.wait().await;
                let why = why.trim();
                if !why.is_empty() {
                    tracing::info!("screen: viewing {name} ended ({status:?}): {why}");
                }
            });
            Ok(())
        }
        Ok(_) => {
            let mut why = String::new();
            let _ = tokio::time::timeout(Duration::from_secs(2), stderr.read_to_string(&mut why)).await;
            let _ = child.wait().await;
            let why = why.trim().lines().last().unwrap_or("").trim().to_string();
            anyhow::bail!(if why.is_empty() { format!("{name}'s screen didn't open.") } else { why })
        }
        Err(_) => {
            let _ = child.kill().await;
            anyhow::bail!("{name} didn't start streaming.")
        }
    }
}

/// What happened to a join.
pub enum Joined {
    /// Add it with this token.
    Yes { token: String, name: String, id: String },
    No(String),
}

/// Ask the hub at `url` to let this computer join, and wait for the answer. `waiting` hears when
/// someone there has to allow it.
pub async fn join(url: String, me: Hello, waiting: impl Fn()) -> Joined {
    let ask = JoinAsk { id: me.id.clone(), name: me.name.clone() };
    let mut answer = match mothr_client::local::ask_to_join(&url, &ask).await {
        Ok(a) => a,
        Err(e) => return Joined::No(format!("{e:#}")),
    };
    let deadline = tokio::time::Instant::now() + JOIN_WAIT;
    loop {
        match answer {
            JoinAnswer::Approved { token, name, id } => return Joined::Yes { token, name, id },
            JoinAnswer::Denied => return Joined::No("It said no.".into()),
            JoinAnswer::Unknown => return Joined::No("The request ran out. Ask again.".into()),
            JoinAnswer::Waiting { ticket } => {
                waiting();
                if tokio::time::Instant::now() > deadline {
                    return Joined::No("Nobody answered on that computer.".into());
                }
                tokio::time::sleep(Duration::from_millis(1500)).await;
                answer = match mothr_client::local::join_status(&url, &ticket).await {
                    Ok(a) => a,
                    // A blip: keep the ticket and ask again.
                    Err(_) => JoinAnswer::Waiting { ticket },
                };
            }
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn hosts_come_out_of_links() {
        assert_eq!(super::host_of("https://box.tail1.ts.net:7878/").as_deref(), Some("box.tail1.ts.net"));
        assert_eq!(super::host_of("http://[fd7a::1]:7878").as_deref(), Some("fd7a::1"));
        assert_eq!(super::host_of("http://user@10.0.0.2"), Some("10.0.0.2".into()));
    }
}
