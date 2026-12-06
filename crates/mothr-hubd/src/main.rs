//! `mothr-hubd`: Mothr's background hub (see the library). Started by the desktop app, detached;
//! it logs to `hub.log` in the data folder, or to stderr with `MOTHR_HUB_LOG=stderr`.

// No console window behind it on Windows.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

use mothr_core::HubState;
use mothr_hubd::Exit;

fn main() {
    if std::env::args().any(|a| a == "--version" || a == "-V") {
        println!("mothr-hubd {}", env!("CARGO_PKG_VERSION"));
        return;
    }
    init_logging();
    match mothr_hubd::run() {
        Ok(Exit::AlreadyRunning) => tracing::info!("a hub is already running for this MOTHR_HOME"),
        Ok(exit) => tracing::info!("hub ended: {exit:?}"),
        Err(e) => {
            tracing::error!("hub failed: {e:#}");
            std::process::exit(1);
        }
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
