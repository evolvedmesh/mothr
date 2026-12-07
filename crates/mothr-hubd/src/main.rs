//! `mothr-hubd`: Mothr's background hub (see the library). Started by the desktop app, detached;
//! it logs to `hub.log` in the data folder, or to stderr with `MOTHR_HUB_LOG=stderr`.

// No console window behind it on Windows.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

use mothr_core::HubState;
use mothr_hubd::cli::{self, Command};
use mothr_hubd::{Exit, pair};

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let command = match cli::parse_args(&args) {
        Ok(command) => command,
        Err(e) => {
            eprintln!("mothr-hubd: {e}\n\n{}", cli::USAGE);
            std::process::exit(2);
        }
    };
    match command {
        Command::Version => println!("mothr-hubd {}", env!("CARGO_PKG_VERSION")),
        Command::Help => print!("{}", cli::USAGE),
        Command::Status => match cli::running() {
            Some(state) => println!("running: mothr-hubd {} (pid {}), listening on 127.0.0.1:{}", state.version, state.pid, state.port),
            None => {
                println!("not running");
                std::process::exit(1);
            }
        },
        Command::Start => finish(cli::ensure_running().map(|state| println!("{}", cli::state_line(&state)))),
        Command::Pair(options) => match pair::run(options) {
            Ok(0) => {}
            Ok(code) => std::process::exit(code),
            Err(e) => {
                eprintln!("mothr-hubd: {e:#}");
                std::process::exit(1);
            }
        },
        Command::Run(config) => {
            init_logging();
            if let Some(warning) = config.listen.as_deref().and_then(|l| cli::parse_listen(l).ok()).and_then(|(host, _)| cli::open_warning(&host)) {
                tracing::warn!("{warning}");
                eprintln!("Warning: {warning}");
            }
            match mothr_hubd::run(config) {
                Ok(Exit::AlreadyRunning) => tracing::info!("a hub is already running for this MOTHR_HOME"),
                Ok(exit) => tracing::info!("hub ended: {exit:?}"),
                Err(e) => {
                    tracing::error!("hub failed: {e:#}");
                    eprintln!("mothr-hubd: {e:#}");
                    std::process::exit(1);
                }
            }
        }
    }
}

fn finish(result: anyhow::Result<()>) {
    if let Err(e) = result {
        eprintln!("mothr-hubd: {e:#}");
        std::process::exit(1);
    }
}

fn init_logging() {
    let filter = tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "mothr=info,warn".into());
    if std::env::var("MOTHR_HUB_LOG").is_ok_and(|v| v == "stderr") {
        tracing_subscriber::fmt().with_env_filter(filter).init();
        return;
    }
    let path = HubState::log_path();
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    // Keep the last run's log beside this one's.
    if std::fs::metadata(&path).is_ok_and(|m| m.len() > 2 << 20) {
        let _ = std::fs::rename(&path, path.with_extension("log.old"));
    }
    match std::fs::OpenOptions::new().create(true).append(true).open(&path) {
        Ok(file) => tracing_subscriber::fmt().with_env_filter(filter).with_ansi(false).with_writer(std::sync::Mutex::new(file)).init(),
        Err(_) => tracing_subscriber::fmt().with_env_filter(filter).init(),
    }
}
