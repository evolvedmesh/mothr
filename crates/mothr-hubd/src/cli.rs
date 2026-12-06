//! `mothr-hubd`'s command line.
//!
//! ```text
//! mothr-hubd [run] [--listen HOST:PORT] [--service]   run the hub (the default)
//! mothr-hubd start                                    run it in the background if it isn't, and say where it is
//! mothr-hubd status                                   say whether it runs
//! mothr-hubd pair [--listen HOST:PORT | --tailscale | --devtunnel] [--host NAME]
//!                                                     print the link and QR code that pair a desktop or phone
//! mothr-hubd --version
//! ```

use crate::pair::PairOptions;
use anyhow::Context as _;
use mothr_core::HubState;
use std::time::{Duration, Instant};

pub const USAGE: &str = "\
mothr-hubd: Mothr's background hub (chats, agents and terminals in a process of their own)

Usage:
  mothr-hubd [run] [--listen HOST:PORT] [--service]
      Run the hub. It listens on 127.0.0.1 only (a desktop reaches it through an SSH forward),
      unless --listen opens the phone and web server on an address you give (that exact port:
      if it stays busy, the hub says so and exits). --service keeps it running when nothing is
      going on (for systemd or launchd).
  mothr-hubd start
      Start the hub in the background if it isn't running, and print where it listens.
  mothr-hubd status
      Say whether a hub runs for this MOTHR_HOME.
  mothr-hubd pair [--listen HOST:PORT | --tailscale | --devtunnel] [--host NAME] [--no-qr]
      Print the link (and a QR code) that pairs a Mothr desktop or phone with this computer.
      --listen turns the server on at that address (0.0.0.0:7878 is every network: only on a
      network you trust), --tailscale or --devtunnel reach it through that service, --host
      puts another name in the link.
  mothr-hubd --version
";

#[derive(Debug, PartialEq)]
pub enum Command {
    Run(crate::Config),
    Start,
    Status,
    Pair(PairOptions),
    Version,
    Help,
}

/// The command in `args` (without the program's name).
pub fn parse_args(args: &[String]) -> Result<Command, String> {
    let mut args = args.iter().map(String::as_str).peekable();
    let sub = match args.peek() {
        Some(a) if !a.starts_with('-') => args.next(),
        _ => None,
    };
    let mut config = crate::Config::default();
    let mut pair = PairOptions::default();
    let mut help = false;
    while let Some(arg) = args.next() {
        match arg {
            "--version" | "-V" => return Ok(Command::Version),
            "--help" | "-h" => help = true,
            "--listen" => {
                let addr = args.next().ok_or("--listen needs HOST:PORT")?.to_string();
                parse_listen(&addr).map_err(|e| e.to_string())?;
                config.listen = Some(addr.clone());
                pair.listen = Some(addr);
            }
            "--service" => config.service = true,
            "--tailscale" => pair.tunnel = Some(mothr_core::TunnelKind::Tailscale),
            "--devtunnel" => pair.tunnel = Some(mothr_core::TunnelKind::DevTunnel),
            "--host" => pair.host = Some(args.next().ok_or("--host needs a name")?.to_string()),
            "--no-qr" => pair.qr = false,
            other => return Err(format!("unknown option {other}")),
        }
    }
    if help {
        return Ok(Command::Help);
    }
    match sub {
        None | Some("run") => Ok(Command::Run(config)),
        Some("start") => Ok(Command::Start),
        Some("status") => Ok(Command::Status),
        Some("pair") => {
            if pair.listen.is_some() && pair.tunnel.is_some() {
                return Err("use --listen or a tunnel, not both".into());
            }
            Ok(Command::Pair(pair))
        }
        Some("help") => Ok(Command::Help),
        Some(other) => Err(format!("unknown command {other}")),
    }
}

/// `host:port` of `--listen`: a host name or address (an IPv6 one in brackets) and a port.
pub fn parse_listen(addr: &str) -> anyhow::Result<(String, u16)> {
    let (host, port) = addr.rsplit_once(':').with_context(|| format!("{addr} isn't HOST:PORT"))?;
    let host = host.trim_start_matches('[').trim_end_matches(']');
    anyhow::ensure!(!host.is_empty(), "{addr} has no host (0.0.0.0 means every network, 127.0.0.1 only this computer)");
    let port: u16 = port.parse().with_context(|| format!("{port} isn't a port"))?;
    anyhow::ensure!(port != 0, "the port can't be 0");
    Ok((host.to_string(), port))
}

/// Whether `host` (a `--listen` host) reaches beyond this computer.
pub fn is_open(host: &str) -> bool {
    match host.parse::<std::net::IpAddr>() {
        Ok(ip) => !ip.is_loopback(),
        Err(_) => !host.eq_ignore_ascii_case("localhost"),
    }
}

/// The warning for a `--listen` address that other computers can reach.
pub fn open_warning(host: &str) -> Option<String> {
    is_open(host).then(|| {
        let who = if host == "0.0.0.0" || host == "::" { "on any network this computer is on".to_string() } else { format!("on {host}") };
        format!("The Mothr server is open {who}. Anyone who can reach it and has its token can run agents on this computer. Use it on a network you trust, or reach it through Tailscale or an SSH forward.")
    })
}

/// A hub that runs now, if any: its lock is held.
pub fn running() -> Option<HubState> {
    match crate::lock::InstanceLock::try_acquire() {
        Err(crate::lock::LockError::Taken) => HubState::read(),
        _ => None,
    }
}

/// The running hub, started (detached, as this program) when none is.
pub fn ensure_running() -> anyhow::Result<HubState> {
    if let Some(state) = running() {
        return Ok(state);
    }
    let exe = std::env::current_exe().context("can't find mothr-hubd's own path")?;
    let log_path = HubState::log_path();
    if let Some(dir) = log_path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let log = std::fs::OpenOptions::new().create(true).append(true).open(&log_path).with_context(|| format!("couldn't open {}", log_path.display()))?;
    let mut cmd = std::process::Command::new(exe);
    cmd.stdin(std::process::Stdio::null()).stdout(log.try_clone()?).stderr(log);
    mothr_core::process::no_window(&mut cmd);
    mothr_core::process::detached(&mut cmd);
    let mut child = cmd.spawn().context("couldn't start the hub")?;
    std::thread::spawn(move || {
        let _ = child.wait();
    });
    let deadline = Instant::now() + Duration::from_secs(25);
    loop {
        if let Some(state) = running() {
            return Ok(state);
        }
        anyhow::ensure!(Instant::now() < deadline, "the hub didn't start; see {}", log_path.display());
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// The line `start` prints: what a client needs to reach the hub, after a marker.
pub fn state_line(state: &HubState) -> String {
    format!("MOTHR_HUB {}", serde_json::to_string(state).unwrap_or_default())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(args: &str) -> Result<Command, String> {
        parse_args(&args.split_whitespace().map(String::from).collect::<Vec<_>>())
    }

    #[test]
    fn running_is_the_default() {
        assert_eq!(parse("").unwrap(), Command::Run(crate::Config::default()));
        assert_eq!(parse("run --service").unwrap(), Command::Run(crate::Config { listen: None, service: true }));
        assert_eq!(parse("--listen 100.64.0.2:7979").unwrap(), Command::Run(crate::Config { listen: Some("100.64.0.2:7979".into()), service: false }));
        assert_eq!(parse("--version").unwrap(), Command::Version);
        assert_eq!(parse("start").unwrap(), Command::Start);
        assert_eq!(parse("status").unwrap(), Command::Status);
        assert_eq!(parse("pair --help").unwrap(), Command::Help);
    }

    #[test]
    fn pairing_takes_one_way_in() {
        let Command::Pair(p) = parse("pair --tailscale --no-qr").unwrap() else { panic!() };
        assert_eq!((p.tunnel, p.qr, p.listen), (Some(mothr_core::TunnelKind::Tailscale), false, None));
        let Command::Pair(p) = parse("pair --listen 0.0.0.0:7878 --host box.lan").unwrap() else { panic!() };
        assert_eq!((p.listen.as_deref(), p.host.as_deref()), (Some("0.0.0.0:7878"), Some("box.lan")));
        assert!(parse("pair --listen 0.0.0.0:7878 --tailscale").is_err());
        assert!(parse("pair --bogus").is_err());
        assert!(parse("frobnicate").is_err());
        assert!(parse("--listen").is_err());
    }

    #[test]
    fn listen_addresses_are_checked() {
        assert_eq!(parse_listen("127.0.0.1:7878").unwrap(), ("127.0.0.1".into(), 7878));
        assert_eq!(parse_listen("[::1]:9").unwrap(), ("::1".into(), 9));
        assert!(parse_listen("7878").is_err());
        assert!(parse_listen(":7878").is_err());
        assert!(parse_listen("host:0").is_err());
        assert!(parse_listen("host:http").is_err());
    }

    #[test]
    fn only_loopback_stays_quiet() {
        for host in ["127.0.0.1", "::1", "localhost"] {
            assert!(open_warning(host).is_none(), "{host}");
        }
        assert!(open_warning("0.0.0.0").unwrap().contains("any network"));
        assert!(open_warning("100.64.0.2").unwrap().contains("100.64.0.2"));
        assert!(open_warning("box.lan").is_some());
    }

    #[test]
    fn the_state_line_round_trips_for_clients() {
        let state = HubState { pid: 7, port: 4000, token: "t".repeat(40), protocol: 1, version: "0.4.1".into(), started_at: chrono::Utc::now() };
        let line = state_line(&state);
        assert!(line.starts_with("MOTHR_HUB {"));
        assert_eq!(line.strip_prefix("MOTHR_HUB ").map(|j| serde_json::from_str::<HubState>(j).unwrap()), Some(state));
    }
}
