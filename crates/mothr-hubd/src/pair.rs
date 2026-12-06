//! `mothr-hubd pair`: the link and QR code that pair a Mothr desktop or phone with this hub.
//!
//! The hub's phone server ([`mothr_remote::RemoteServer`]) speaks to desktops too, so one link
//! serves both: the desktop's Add computer takes it pasted, the phone app scans it. The link is
//! what the running hub says it is (`/api/hub/remote`); with `--listen`, `--tailscale` or
//! `--devtunnel` this turns the server on first (and keeps it on: the setting is saved).

use crate::cli;
use anyhow::Context as _;
use mothr_core::{RemoteState, Settings, TunnelKind};
use std::io::{IsTerminal as _, Write as _};
use std::time::{Duration, Instant};

#[derive(Debug, PartialEq)]
pub struct PairOptions {
    /// Turn the server on at this `HOST:PORT`.
    pub listen: Option<String>,
    /// Turn the server on behind Tailscale or a Dev Tunnel.
    pub tunnel: Option<TunnelKind>,
    /// A name for the link to carry in place of the address the hub found.
    pub host: Option<String>,
    pub qr: bool,
}

impl Default for PairOptions {
    fn default() -> Self {
        Self { listen: None, tunnel: None, host: None, qr: true }
    }
}

/// Put `host` in a link in place of the one it has (a port in `host` is kept; without one the
/// link's own stays).
pub fn with_host(link: &str, host: &str) -> String {
    let Some((scheme, rest)) = link.split_once("://") else { return link.to_string() };
    let (authority, tail) = match rest.find(['/', '?']) {
        Some(i) => rest.split_at(i),
        None => (rest, ""),
    };
    let digits = |p: &str| !p.is_empty() && p.chars().all(|c| c.is_ascii_digit());
    let port = authority.rsplit_once(':').map(|(_, p)| p).filter(|p| digits(p));
    let host_has_port = host.matches(':').count() == 1 && host.rsplit_once(':').is_some_and(|(_, p)| digits(p));
    let authority = match port {
        Some(port) if !host_has_port => format!("{host}:{port}"),
        _ => host.to_string(),
    };
    format!("{scheme}://{authority}{tail}")
}

/// Whether the link points at this computer only.
pub fn is_loopback_link(link: &str) -> bool {
    let rest = link.split_once("://").map_or(link, |(_, r)| r);
    let authority = rest.split(['/', '?']).next().unwrap_or(rest);
    let host = match authority.strip_prefix('[') {
        Some(v6) => v6.split(']').next().unwrap_or(v6),
        None => authority.split(':').next().unwrap_or(authority),
    };
    host == "localhost" || host.parse::<std::net::IpAddr>().is_ok_and(|ip| ip.is_loopback())
}

/// A QR code for a terminal: black on white whatever the theme, two rows of modules per line.
pub fn render_qr(matrix: &[Vec<bool>]) -> String {
    const QUIET: usize = 2;
    let n = matrix.len();
    let dark = |x: isize, y: isize| -> bool { x >= 0 && y >= 0 && (x as usize) < n && (y as usize) < n && matrix[y as usize][x as usize] };
    let mut out = String::new();
    let q = QUIET as isize;
    let mut y = -q;
    while y < n as isize + q {
        out.push_str("\x1b[30;47m");
        for x in -q..n as isize + q {
            out.push(match (dark(x, y), dark(x, y + 1)) {
                (true, true) => '█',
                (true, false) => '▀',
                (false, true) => '▄',
                (false, false) => ' ',
            });
        }
        out.push_str("\x1b[0m\n");
        y += 2;
    }
    out
}

/// Print the pairing link; the exit code.
pub fn run(opts: PairOptions) -> anyhow::Result<i32> {
    let state = cli::ensure_running()?;
    let rt = tokio::runtime::Builder::new_current_thread().enable_all().build()?;
    rt.block_on(async {
        let http = reqwest::Client::builder().timeout(Duration::from_secs(15)).build()?;
        let base = state.base_url();
        let get = |route: &'static str| {
            let (http, url, token) = (http.clone(), format!("{base}{route}"), state.token.clone());
            async move { anyhow::Ok(http.get(url).bearer_auth(token).send().await?.error_for_status()?) }
        };
        if opts.listen.is_some() || opts.tunnel.is_some() {
            let mut settings: Settings = get("/api/settings").await?.json().await?;
            match (&opts.listen, opts.tunnel) {
                (Some(listen), _) => {
                    let (bind, port) = cli::parse_listen(listen)?;
                    if let Some(warning) = cli::open_warning(&bind) {
                        eprintln!("Warning: {warning}\n");
                    }
                    (settings.remote.bind, settings.remote.port, settings.remote.tunnel) = (bind, port, TunnelKind::None);
                }
                (None, Some(tunnel)) => settings.remote.tunnel = tunnel,
                (None, None) => {}
            }
            settings.remote.enabled = true;
            http.put(format!("{base}/api/settings")).bearer_auth(&state.token).json(&settings).send().await?.error_for_status().context("the hub didn't take the settings")?;
        }
        // The server (and a tunnel) can take a moment to come up.
        let deadline = Instant::now() + Duration::from_secs(45);
        let remote = loop {
            let remote: RemoteState = get("/api/hub/remote").await?.json().await?;
            if (!remote.busy && (remote.pairing_url.is_some() || remote.status.error.is_some())) || Instant::now() >= deadline {
                break remote;
            }
            tokio::time::sleep(Duration::from_millis(500)).await;
        };
        let Some(url) = remote.pairing_url else {
            if let Some(error) = remote.status.error {
                eprintln!("The server didn't start: {error}");
            } else if !remote.status.running {
                eprintln!("This hub only listens on this computer, so a desktop reaches it over SSH (Add computer, Over SSH).\nTo pair with a link instead, turn the server on:\n  mothr-hubd pair --tailscale          through Tailscale\n  mothr-hubd pair --listen HOST:PORT   on an address (0.0.0.0:7878 is every network)");
            } else {
                eprintln!("The server is up but has no address to pair with yet{}.", remote.status.warning.map(|w| format!(" ({w})")).unwrap_or_default());
            }
            return Ok(1);
        };
        let link = match &opts.host {
            Some(host) => with_host(&url, host),
            None => url,
        };
        let mut out = std::io::stdout().lock();
        writeln!(out, "Pair a Mothr desktop or phone with this computer:\n\n  {link}\n")?;
        if opts.qr && out.is_terminal() {
            let matrix = mothr_remote::qr_matrix(&link);
            if !matrix.is_empty() {
                writeln!(out, "{}", render_qr(&matrix))?;
            }
        }
        writeln!(out, "Desktop: Add computer, then paste the link. Phone: scan the code.")?;
        writeln!(out, "Anyone with the link can run agents on this computer. Keep it private.")?;
        if is_loopback_link(&link) {
            writeln!(out, "\nThis address only works on this computer. From another one, forward it first\n(ssh -N -L PORT:127.0.0.1:PORT this-computer) or pair through Tailscale (--tailscale).")?;
        }
        Ok(0)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_replaces_the_address_and_keeps_the_port() {
        assert_eq!(with_host("http://192.168.1.4:7878/?token=abc", "box.lan"), "http://box.lan:7878/?token=abc");
        assert_eq!(with_host("http://192.168.1.4:7878/?token=abc", "box.lan:9000"), "http://box.lan:9000/?token=abc");
        assert_eq!(with_host("https://x.devtunnels.ms/?token=abc", "y.example"), "https://y.example/?token=abc");
        assert_eq!(with_host("http://[::1]:7878/?token=abc", "box"), "http://box:7878/?token=abc");
    }

    #[test]
    fn loopback_links_are_recognised() {
        assert!(is_loopback_link("http://127.0.0.1:7878/?token=t"));
        assert!(is_loopback_link("http://[::1]:7878/?token=t"));
        assert!(is_loopback_link("http://localhost:7878/"));
        assert!(!is_loopback_link("http://192.168.1.4:7878/?token=t"));
        assert!(!is_loopback_link("https://box.tail1.ts.net/?token=t"));
    }

    #[test]
    fn the_qr_is_drawn_in_half_blocks_with_a_quiet_zone() {
        let matrix = vec![vec![true, false], vec![false, true]];
        let drawn = render_qr(&matrix);
        let lines: Vec<&str> = drawn.lines().collect();
        // 2 modules + 2 quiet on each side = 6 rows = 3 lines of 6 columns.
        assert_eq!(lines.len(), 3);
        assert!(lines.iter().all(|l| l.starts_with("\x1b[30;47m") && l.ends_with("\x1b[0m")));
        let plain: Vec<String> = lines.iter().map(|l| l.replace("\x1b[30;47m", "").replace("\x1b[0m", "")).collect();
        assert_eq!(plain[0], "      ");
        assert_eq!(plain[1], "  ▀▄  ");
        assert_eq!(plain[2], "      ");
    }
}
