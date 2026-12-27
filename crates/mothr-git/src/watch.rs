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
    // A worktree has its HEAD and index in a folder of its own.
    if let Ok(own) = crate::run::git(repo, &["rev-parse", "--absolute-git-dir"])
        && Path::new(own.trim()) != dir
    {
        watcher.watch(Path::new(own.trim()), RecursiveMode::NonRecursive)?;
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

/// Folders watched at most; a checkout with more falls back on the callers' other refresh points.
const MAX_DIRS: usize = 4000;
/// A quiet moment after the last event before `watch_tree` reports, and the least time between
/// two reads of which folders exist.
const SETTLE: Duration = Duration::from_millis(400);
const RESCAN_EVERY: Duration = Duration::from_secs(5);

/// The folders of a checkout that hold files git tracks or would show as untracked (ignored ones,
/// `target/` and `node_modules/` among them, are left out so watching stays cheap).
fn watched_dirs(root: &Path) -> Vec<std::path::PathBuf> {
    let out = crate::run::git(root, &["ls-files", "-z", "--cached", "--others", "--exclude-standard"]).unwrap_or_default();
    let mut dirs: std::collections::BTreeSet<std::path::PathBuf> = std::collections::BTreeSet::new();
    dirs.insert(root.to_path_buf());
    for file in out.split('\0').filter(|f| !f.is_empty()) {
        let mut dir = Path::new(file).parent();
        while let Some(d) = dir.filter(|d| !d.as_os_str().is_empty()) {
            if !dirs.insert(root.join(d)) {
                break;
            }
            dir = d.parent();
        }
        if dirs.len() >= MAX_DIRS {
            break;
        }
    }
    dirs.into_iter().collect()
}

/// Watch the files of a checkout: sends `()` (debounced) after one is created, changed or
/// removed, or after a commit or branch change. Edits by scripts and tools the agent ran show
/// up here, which no repo event reports. The watch ends when the receiver is dropped.
pub fn watch_tree(root: &Path) -> async_channel::Receiver<()> {
    let (tx, rx) = async_channel::bounded(2);
    let root = root.to_path_buf();
    let spawned = std::thread::Builder::new().name("tree-watch".into()).spawn(move || {
        let (raw_tx, raw_rx) = std::sync::mpsc::channel::<()>();
        let mut watcher = match notify::recommended_watcher(move |res: notify::Result<notify::Event>| {
            let Ok(ev) = res else { return };
            if matches!(ev.kind, notify::EventKind::Access(_)) || ev.paths.iter().all(|p| p.extension().is_some_and(|e| e == "lock")) {
                return;
            }
            let _ = raw_tx.send(());
        }) {
            Ok(w) => w,
            Err(e) => {
                tracing::warn!("can't watch {}: {e}", root.display());
                return;
            }
        };
        // Commits and branch moves: the repo's refs and HEAD.
        if let Ok(dir) = crate::git_dir(&root) {
            let _ = watcher.watch(&dir, RecursiveMode::NonRecursive);
            let refs = dir.join("refs");
            if refs.is_dir() {
                let _ = watcher.watch(&refs, RecursiveMode::Recursive);
            }
        }
        let mut watched: std::collections::HashSet<std::path::PathBuf> = std::collections::HashSet::new();
        let mut scan = |watcher: &mut notify::RecommendedWatcher| {
            for dir in watched_dirs(&root) {
                if !watched.contains(&dir) && watcher.watch(&dir, RecursiveMode::NonRecursive).is_ok() {
                    watched.insert(dir);
                }
            }
        };
        scan(&mut watcher);
        let mut scanned = std::time::Instant::now();
        // Something happened since the folders were last read: a new one may be among them.
        let mut stale = false;
        loop {
            match raw_rx.recv_timeout(Duration::from_secs(2)) {
                Ok(()) => {
                    stale = true;
                    while raw_rx.recv_timeout(SETTLE).is_ok() {}
                }
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) if !tx.is_closed() => {
                    if stale && scanned.elapsed() > RESCAN_EVERY {
                        scan(&mut watcher);
                        (scanned, stale) = (std::time::Instant::now(), false);
                    }
                    continue;
                }
                Err(_) => break,
            }
            if scanned.elapsed() > RESCAN_EVERY {
                scan(&mut watcher);
                (scanned, stale) = (std::time::Instant::now(), false);
            }
            if tx.send_blocking(()).is_err() {
                break;
            }
        }
    });
    if let Err(e) = spawned {
        tracing::warn!("can't watch the checkout: {e}");
    }
    rx
}
