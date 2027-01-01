//! Putting the public server on the internet: Tailscale Funnel, a Cloudflare quick tunnel or
//! Microsoft Dev Tunnels, whichever is installed (or was chosen). The program runs only while
//! something is shared and forwards to the public server's port, nothing else. When it stops it is
//! started again.

use crate::tunnel::{TunnelAvailability, devtunnel_args, forward_lines, parse_devtunnel_url};
use mothr_core::{ShareVia, SharingPhase, SharingStatus};
use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;
use tokio::process::Command;
use tokio::sync::{mpsc, watch};

/// How long a program may take to say where the server is reached.
const URL_TIMEOUT: Duration = Duration::from_secs(60);
/// A Cloudflare address is printed before it works; usually a line says when it does.
const SETTLE: Duration = Duration::from_secs(10);
const FIRST_RETRY: Duration = Duration::from_secs(5);
const LAST_RETRY: Duration = Duration::from_secs(120);
/// The ports Tailscale lets a funnel use.
const FUNNEL_PORTS: [u16; 3] = [443, 8443, 10000];

/// The installed programs `via` may use, the one to try first in front.
pub fn usable(via: ShareVia, programs: &TunnelAvailability) -> Vec<(ShareVia, PathBuf)> {
    [(ShareVia::Tailscale, &programs.tailscale), (ShareVia::Cloudflare, &programs.cloudflared), (ShareVia::DevTunnel, &programs.devtunnel)]
        .into_iter()
        .filter(|(v, _)| via == ShareVia::Auto || via == *v)
        .filter_map(|(v, p)| Some((v, p.clone()?)))
        .collect()
}

fn not_installed(via: ShareVia) -> SharingStatus {
    let (error, help) = match via {
        ShareVia::Auto => ("Links need Tailscale or cloudflared on this computer. Install one of them, then try again.".to_string(), "https://tailscale.com/download"),
        ShareVia::Tailscale => ("Tailscale isn't installed on this computer.".to_string(), "https://tailscale.com/download"),
        ShareVia::Cloudflare => ("cloudflared isn't installed on this computer.".to_string(), "https://developers.cloudflare.com/cloudflare-one/connections/connect-networks/downloads/"),
        ShareVia::DevTunnel => ("The devtunnel command isn't installed on this computer.".to_string(), "https://learn.microsoft.com/azure/developer/dev-tunnels/get-started"),
    };
    SharingStatus { phase: SharingPhase::Failed, error: Some(error), help_url: Some(help.into()), ..Default::default() }
}

/// What a line of a program's output means.
#[derive(Debug, PartialEq, Eq)]
enum Heard {
    Nothing,
    /// The server is reached here.
    Url(String),
    /// The address works from now on.
    Ready,
    /// The user has to allow it on this page first.
    Allow(String),
}

/// Why a program is no longer carrying.
struct Failure {
    error: String,
    help_url: Option<String>,
    was_online: bool,
    /// The port it was to use is taken.
    port_taken: bool,
}

/// Keep `port` on the internet until told to stop.
pub(super) async fn carry(via: ShareVia, programs: TunnelAvailability, port: u16, status: watch::Sender<SharingStatus>, mut shutdown: watch::Receiver<bool>) {
    let candidates = usable(via, &programs);
    if candidates.is_empty() {
        status.send_replace(not_installed(via));
        return;
    }
    let mut wait = FIRST_RETRY;
    loop {
        let mut first: Option<(ShareVia, Failure)> = None;
        for (i, (via, program)) in candidates.iter().enumerate() {
            let last = i + 1 == candidates.len();
            match run_one(*via, program, port, last, &status, &mut shutdown).await {
                None => {
                    status.send_replace(SharingStatus::default());
                    return;
                }
                Some(f) => {
                    tracing::warn!("sharing through {}: {}", via.label(), f.error);
                    let was_online = f.was_online;
                    if was_online || first.is_none() {
                        first = Some((*via, f));
                    }
                    if was_online {
                        // It worked: the same one again, not another with other addresses.
                        wait = FIRST_RETRY;
                        break;
                    }
                }
            }
        }
        if let Some((via, f)) = first {
            status.send_replace(SharingStatus { phase: SharingPhase::Failed, via: Some(via), base_url: None, error: Some(f.error), help_url: f.help_url });
        }
        tokio::select! {
            _ = tokio::time::sleep(wait) => {}
            _ = crate::stopped(&mut shutdown) => {
                status.send_replace(SharingStatus::default());
                return;
            }
        }
        wait = (wait * 3).min(LAST_RETRY);
    }
}

/// Run one program until it ends (`Some`) or is told to (`None`).
async fn run_one(via: ShareVia, program: &Path, port: u16, last: bool, status: &watch::Sender<SharingStatus>, shutdown: &mut watch::Receiver<bool>) -> Option<Failure> {
    let target = format!("http://127.0.0.1:{port}");
    match via {
        ShareVia::Tailscale | ShareVia::Auto => {
            let mut failure = None;
            for https in FUNNEL_PORTS {
                let args = vec!["funnel".to_string(), format!("--https={https}"), target.clone()];
                let f = run(ShareVia::Tailscale, program, &args, last, status, shutdown).await?;
                let taken = f.port_taken && !f.was_online;
                failure = Some(f);
                if !taken {
                    break;
                }
            }
            failure
        }
        ShareVia::Cloudflare => {
            let mut args = vec!["tunnel".to_string(), "--no-autoupdate".into()];
            // A quick tunnel refuses to start beside a config of the user's own tunnels.
            if has_cloudflared_config() {
                let empty = mothr_core::data_dir().join("cloudflared.yml");
                if std::fs::write(&empty, "").is_ok() {
                    args.extend(["--config".into(), empty.display().to_string()]);
                }
            }
            args.extend(["--url".into(), target]);
            run(via, program, &args, last, status, shutdown).await
        }
        ShareVia::DevTunnel => run(via, program, &devtunnel_args(port), last, status, shutdown).await,
    }
}

fn has_cloudflared_config() -> bool {
    let dir = mothr_core::home_dir().join(".cloudflared");
    ["config.yml", "config.yaml"].iter().any(|f| dir.join(f).exists())
}

async fn run(via: ShareVia, program: &Path, args: &[String], last: bool, status: &watch::Sender<SharingStatus>, shutdown: &mut watch::Receiver<bool>) -> Option<Failure> {
    let fail = |error: String| Failure { error, help_url: None, was_online: false, port_taken: false };
    let mut cmd = Command::new(program);
    mothr_core::process::no_window(cmd.as_std_mut());
    mothr_core::process::ends_with_us(cmd.as_std_mut());
    let spawned = cmd.args(args).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).kill_on_drop(true).spawn();
    let mut child = match spawned {
        Ok(c) => c,
        Err(e) => return Some(fail(format!("{} couldn't be started: {e}", via.program()))),
    };
    let (tx, mut lines) = mpsc::channel::<String>(64);
    if let Some(out) = child.stdout.take() {
        tokio::spawn(forward_lines(out, tx.clone()));
    }
    if let Some(err) = child.stderr.take() {
        tokio::spawn(forward_lines(err, tx));
    }
    let online = |url: &str| {
        status.send_replace(SharingStatus { phase: SharingPhase::Online, via: Some(via), base_url: Some(url.trim_end_matches('/').to_string()), error: None, help_url: None });
    };
    let mut tail: VecDeque<String> = VecDeque::new();
    let (mut url, mut is_online, mut asked) = (None::<String>, false, false);
    let timeout = tokio::time::sleep(URL_TIMEOUT);
    let settle = tokio::time::sleep(URL_TIMEOUT);
    tokio::pin!(timeout, settle);
    loop {
        tokio::select! {
            Some(line) = lines.recv() => {
                match hear(via, &line) {
                    Heard::Url(u) if url.is_none() => {
                        if via == ShareVia::Cloudflare {
                            settle.as_mut().reset(tokio::time::Instant::now() + SETTLE);
                        } else {
                            online(&u);
                            is_online = true;
                        }
                        url = Some(u);
                    }
                    Heard::Ready => if let Some(u) = url.as_deref().filter(|_| !is_online) {
                        online(u);
                        is_online = true;
                    }
                    Heard::Allow(page) => {
                        let error = "Tailscale Funnel is off for your tailnet. Allow it on Tailscale's page; the links come online by themselves.".to_string();
                        if !last {
                            // Another program can do it without asking.
                            let _ = child.kill().await;
                            return Some(Failure { help_url: Some(page), ..fail(error) });
                        }
                        asked = true;
                        status.send_replace(SharingStatus { phase: SharingPhase::Failed, via: Some(via), base_url: None, error: Some(error), help_url: Some(page) });
                    }
                    _ => {}
                }
                tail.push_back(line);
                if tail.len() > 12 {
                    tail.pop_front();
                }
            }
            _ = child.wait() => {
                // What it said last may still be on its way.
                while let Ok(Some(line)) = tokio::time::timeout(Duration::from_millis(200), lines.recv()).await {
                    tail.push_back(line);
                }
                let said = tail.iter().map(|l| l.trim()).filter(|l| !l.is_empty()).collect::<Vec<_>>();
                let (error, port_taken) = explain(via, &said);
                return Some(Failure { was_online: is_online, port_taken, ..fail(error) });
            }
            _ = &mut settle, if url.is_some() && !is_online => {
                online(url.as_deref().unwrap_or_default());
                is_online = true;
            }
            _ = &mut timeout, if url.is_none() && !asked => {
                let _ = child.kill().await;
                return Some(fail(format!("{} didn't say where the links are reached.", via.label())));
            }
            _ = crate::stopped(shutdown) => {
                let _ = child.kill().await;
                return None;
            }
        }
    }
}

/// The addresses in a line of output.
fn addresses(line: &str) -> impl Iterator<Item = &str> {
    line.split(|c: char| c.is_whitespace() || "|,\"'<>".contains(c)).filter(|t| t.starts_with("https://")).map(|t| t.trim_end_matches(['.', ')']))
}

fn host(url: &str) -> &str {
    url.trim_start_matches("https://").split(['/', ':', '?']).next().unwrap_or("")
}

fn hear(via: ShareVia, line: &str) -> Heard {
    match via {
        ShareVia::Tailscale | ShareVia::Auto => {
            if let Some(page) = addresses(line).find(|u| host(u) == "login.tailscale.com") {
                return Heard::Allow(page.to_string());
            }
            addresses(line).find(|u| host(u).ends_with(".ts.net")).map_or(Heard::Nothing, |u| Heard::Url(u.to_string()))
        }
        ShareVia::Cloudflare => {
            if line.contains("Registered tunnel connection") {
                return Heard::Ready;
            }
            let quick = |u: &&str| host(u).ends_with(".trycloudflare.com") && host(u) != "api.trycloudflare.com";
            addresses(line).find(quick).map_or(Heard::Nothing, |u| Heard::Url(u.to_string()))
        }
        ShareVia::DevTunnel => parse_devtunnel_url(line).map_or(Heard::Nothing, Heard::Url),
    }
}

/// Why a program ended, from the last it said, and whether its port was taken.
fn explain(via: ShareVia, said: &[&str]) -> (String, bool) {
    let all = said.join(" ").to_lowercase();
    let last = said.iter().rev().find(|l| l.to_lowercase().contains("err")).or(said.last()).copied().unwrap_or("it gave no reason");
    let last: String = last.chars().take(200).collect();
    match via {
        ShareVia::Tailscale | ShareVia::Auto if all.contains("access denied") || all.contains("--operator") => {
            ("Tailscale doesn't let this user open a funnel. Run `sudo tailscale set --operator=$USER` once, then try again.".into(), false)
        }
        ShareVia::Tailscale | ShareVia::Auto if all.contains("logged out") || all.contains("needslogin") || all.contains("not logged in") || all.contains("tailscale is stopped") => {
            ("Tailscale isn't connected. Sign in or turn it on, then try again.".into(), false)
        }
        ShareVia::Tailscale | ShareVia::Auto if all.contains("already") => ("Every port a funnel can use is taken by something else you serve with Tailscale.".into(), true),
        ShareVia::DevTunnel if all.contains("login") || all.contains("unauthorized") || all.contains("not authenticated") => {
            ("Dev Tunnels needs you to sign in: run `devtunnel user login`, then try again.".into(), false)
        }
        _ => (format!("{} stopped: {last}", via.label()), false),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn output_is_understood() {
        assert_eq!(hear(ShareVia::Tailscale, "https://pc.tail1234.ts.net/"), Heard::Url("https://pc.tail1234.ts.net/".into()));
        assert_eq!(hear(ShareVia::Tailscale, "https://pc.tail1234.ts.net:8443/"), Heard::Url("https://pc.tail1234.ts.net:8443/".into()));
        assert_eq!(hear(ShareVia::Tailscale, "         https://login.tailscale.com/f/funnel?node=abc"), Heard::Allow("https://login.tailscale.com/f/funnel?node=abc".into()));
        assert_eq!(hear(ShareVia::Tailscale, "|-- proxy http://127.0.0.1:3000"), Heard::Nothing);
        assert_eq!(hear(ShareVia::Cloudflare, "2026-01-01T00:00:00Z INF |  https://blue-red-green-cat.trycloudflare.com       |"), Heard::Url("https://blue-red-green-cat.trycloudflare.com".into()));
        assert_eq!(hear(ShareVia::Cloudflare, "ERR failed to request quick Tunnel: Post \"https://api.trycloudflare.com/tunnel\""), Heard::Nothing);
        assert_eq!(hear(ShareVia::Cloudflare, "INF Registered tunnel connection connIndex=0"), Heard::Ready);
        assert_eq!(hear(ShareVia::Tailscale, "https://evil.example/pc.ts.net"), Heard::Nothing);
    }

    #[test]
    fn only_installed_programs_are_used() {
        let programs = TunnelAvailability { cloudflared: Some("c".into()), devtunnel: Some("d".into()), tailscale: None };
        assert_eq!(usable(ShareVia::Auto, &programs).iter().map(|c| c.0).collect::<Vec<_>>(), [ShareVia::Cloudflare, ShareVia::DevTunnel]);
        assert_eq!(usable(ShareVia::DevTunnel, &programs).len(), 1);
        assert!(usable(ShareVia::Tailscale, &programs).is_empty());
    }

    #[tokio::test]
    async fn without_a_program_it_says_what_to_install() {
        let (status, rx) = watch::channel(SharingStatus::default());
        let (_stop, stopped) = watch::channel(false);
        carry(ShareVia::Auto, TunnelAvailability::default(), 1, status, stopped).await;
        let s = rx.borrow().clone();
        assert_eq!(s.phase, SharingPhase::Failed);
        assert!(s.error.unwrap().contains("Tailscale") && s.help_url.is_some());
    }

    #[cfg(unix)]
    mod with_programs {
        use super::*;
        use crate::test_util::{PROC_LOCK, fake_cli};

        fn dir() -> PathBuf {
            std::env::temp_dir().join(format!("mothr-carry-{}", uuid::Uuid::new_v4()))
        }

        async fn until(rx: &mut watch::Receiver<SharingStatus>, phase: SharingPhase) -> SharingStatus {
            tokio::time::timeout(Duration::from_secs(15), rx.wait_for(|s| s.phase == phase)).await.unwrap().unwrap().clone()
        }

        #[tokio::test]
        async fn a_taken_port_is_passed_over_and_stopping_ends_the_program() {
            let _serial = PROC_LOCK.lock().await;
            let dir = dir();
            let pid = dir.join("pid");
            let program = fake_cli(
                &dir,
                &format!(
                    r#"[ "$2" = "--https=443" ] && {{ echo "background configuration already exists" >&2; exit 1; }}
echo $$ > {}
echo "Available on the internet:"
echo "https://pc.tail1.ts.net:8443/"
exec sleep 30"#,
                    pid.display()
                ),
            );
            let (status, mut rx) = watch::channel(SharingStatus::default());
            let (stop, stopped) = watch::channel(false);
            let task = tokio::spawn(carry(ShareVia::Auto, TunnelAvailability { tailscale: Some(program), ..Default::default() }, 5, status, stopped));
            let s = until(&mut rx, SharingPhase::Online).await;
            assert_eq!((s.via, s.base_url.as_deref()), (Some(ShareVia::Tailscale), Some("https://pc.tail1.ts.net:8443")));
            let pid: i32 = std::fs::read_to_string(&pid).unwrap().trim().parse().unwrap();
            stop.send(true).unwrap();
            tokio::time::timeout(Duration::from_secs(5), task).await.unwrap().unwrap();
            assert_eq!(rx.borrow().phase, SharingPhase::Off);
            assert!(!Path::new(&format!("/proc/{pid}")).exists());
            let _ = std::fs::remove_dir_all(&dir);
        }

        #[tokio::test]
        async fn automatic_goes_on_to_the_next_program() {
            let _serial = PROC_LOCK.lock().await;
            let (a, b) = (dir(), dir());
            let tailscale = fake_cli(&a, "echo 'Funnel is not enabled on your tailnet.'; echo 'https://login.tailscale.com/f/funnel?node=x'; exec sleep 30");
            let cloudflared = fake_cli(&b, "echo 'INF |  https://a-b-c.trycloudflare.com  |' >&2; echo 'INF Registered tunnel connection' >&2; exec sleep 30");
            let (status, mut rx) = watch::channel(SharingStatus::default());
            let (stop, stopped) = watch::channel(false);
            let programs = TunnelAvailability { tailscale: Some(tailscale.clone()), cloudflared: Some(cloudflared), devtunnel: None };
            let task = tokio::spawn(carry(ShareVia::Auto, programs, 5, status, stopped));
            assert_eq!(until(&mut rx, SharingPhase::Online).await.base_url.as_deref(), Some("https://a-b-c.trycloudflare.com"));
            stop.send(true).unwrap();
            task.await.unwrap();

            // On its own, Tailscale's page is what to show.
            let (status, mut rx) = watch::channel(SharingStatus::default());
            let (stop, stopped) = watch::channel(false);
            let task = tokio::spawn(carry(ShareVia::Auto, TunnelAvailability { tailscale: Some(tailscale), ..Default::default() }, 5, status, stopped));
            assert_eq!(until(&mut rx, SharingPhase::Failed).await.help_url.as_deref(), Some("https://login.tailscale.com/f/funnel?node=x"));
            stop.send(true).unwrap();
            task.await.unwrap();
            let _ = (std::fs::remove_dir_all(&a), std::fs::remove_dir_all(&b));
        }

        #[tokio::test]
        async fn a_refusal_says_what_to_do() {
            let _serial = PROC_LOCK.lock().await;
            let dir = dir();
            let program = fake_cli(&dir, "echo \"Access denied: serve config denied\" >&2; exit 1");
            let (status, mut rx) = watch::channel(SharingStatus::default());
            let (stop, stopped) = watch::channel(false);
            let task = tokio::spawn(carry(ShareVia::Tailscale, TunnelAvailability { tailscale: Some(program), ..Default::default() }, 5, status, stopped));
            assert!(until(&mut rx, SharingPhase::Failed).await.error.unwrap().contains("--operator=$USER"));
            stop.send(true).unwrap();
            task.await.unwrap();
            let _ = std::fs::remove_dir_all(&dir);
        }
    }
}
