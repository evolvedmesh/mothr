//! Telling the graph that the repo changed.

use anyhow::Result;
use notify::{RecursiveMode, Watcher};
use std::path::Path;
use std::time::Duration;

/// Watch the repo's refs, HEAD and index; sends `()` (debounced) after they change. Keep the
/// returned watcher alive for as long as the notifications are wanted.
///
/// Reads Mothr does itself never write to the repo (see the crate docs), so they don't wake it.
pub fn watch(repo: &Path) -> Result<(notify::RecommendedWatcher, async_channel::Receiver<()>)> {
    let dir = crate::git_dir(repo)?;
    let (raw_tx, raw_rx) = std::sync::mpsc::channel::<()>();
    let mut watcher = notify::recommended_watcher(move |res: notify::Result<notify::Event>| {
        let Ok(ev) = res else { return };
        if matches!(ev.kind, notify::EventKind::Access(_)) {
            return;
        }
        // Lock files come and go with every git command; the real change follows them.
        if ev.paths.iter().all(|p| p.extension().is_some_and(|e| e == "lock")) {
            return;
        }
        let _ = raw_tx.send(());
    })?;
    // The folder itself catches HEAD, index, packed-refs and the like; refs/ holds the branches.
    watcher.watch(&dir, RecursiveMode::NonRecursive)?;
    let refs = dir.join("refs");
    if refs.is_dir() {
        watcher.watch(&refs, RecursiveMode::Recursive)?;
    }
    let (tx, rx) = async_channel::bounded(2);
    std::thread::Builder::new().name("git-watch".into()).spawn(move || {
        while raw_rx.recv().is_ok() {
            while raw_rx.recv_timeout(Duration::from_millis(250)).is_ok() {}
            if tx.send_blocking(()).is_err() {
                break;
            }
        }
    })?;
    Ok((watcher, rx))
}
