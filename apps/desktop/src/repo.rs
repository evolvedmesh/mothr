//! Reading repos and files by path, whichever computer the hub is on.
//!
//! With the hub on this computer the desktop reads directly (`mothr-git`, the file system), which
//! is the fast path. With the hub elsewhere, the repo and the files are there, so the same calls
//! go to the hub's routes (`POST /api/git`, `/api/watch`, `/api/fs/…`). The functions keep the
//! names and results of the plain ones; they block, so call them off the UI thread.

use anyhow::Context as _;
use gpui_kit::AppContext as _;
use mothr_client::local::{Frame, HubClient};
use mothr_git::rpc::{Call, PatchSpec};
use mothr_git::{Action, Details, FileChange, Filter, PatchOf, Snapshot, Stale};
use mothr_projects::git::Head;
use parking_lot::Mutex;
use serde::de::DeserializeOwned;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock};
use std::time::{Duration, Instant};

/// The git of the repos of one hub's computer.
#[derive(Clone)]
pub struct Repo {
    hub: Arc<HubClient>,
}

impl Repo {
    pub fn new(hub: Arc<HubClient>) -> Self {
        Self { hub }
    }

    /// Whether the repos are on another computer.
    pub fn is_remote(&self) -> bool {
        !self.hub.is_local()
    }

    fn call<T: DeserializeOwned>(&self, call: Call) -> anyhow::Result<T> {
        self.hub.post("/api/git", &serde_json::to_value(call)?).map_err(not_found_hint)
    }

    pub fn snapshot(&self, repo: &Path, filter: &Filter) -> anyhow::Result<Snapshot> {
        if !self.is_remote() {
            return mothr_git::snapshot(repo, filter);
        }
        self.call(Call::Snapshot { repo: repo.into(), filter: filter.clone() })
    }

    pub fn fetch(&self, repo: &Path) -> anyhow::Result<String> {
        if !self.is_remote() {
            return mothr_git::fetch(repo);
        }
        self.call(Call::Fetch { repo: repo.into() })
    }

    pub fn details(&self, repo: &Path, hash: &str) -> anyhow::Result<Details> {
        if !self.is_remote() {
            return mothr_git::details(repo, hash);
        }
        self.call(Call::Details { repo: repo.into(), hash: hash.into() })
    }

    pub fn tag_details(&self, repo: &Path, name: &str) -> anyhow::Result<mothr_git::TagDetails> {
        if !self.is_remote() {
            return mothr_git::tag_details(repo, name);
        }
        self.call(Call::Tag { repo: repo.into(), name: name.into() })
    }

    /// A text file as it was in a commit.
    pub fn file_at(&self, repo: &Path, hash: &str, path: &str) -> anyhow::Result<String> {
        if !self.is_remote() {
            return mothr_git::file_at(repo, hash, path);
        }
        self.call(Call::FileAt { repo: repo.into(), hash: hash.into(), path: path.into() })
    }

    pub fn compare(&self, repo: &Path, from: &str, to: &str) -> anyhow::Result<Vec<FileChange>> {
        if !self.is_remote() {
            return mothr_git::compare(repo, from, to);
        }
        self.call(Call::Compare { repo: repo.into(), from: from.into(), to: to.into() })
    }

    pub fn uncommitted_files(&self, repo: &Path) -> anyhow::Result<Vec<FileChange>> {
        if !self.is_remote() {
            return mothr_git::uncommitted_files(repo);
        }
        self.call(Call::Uncommitted { repo: repo.into() })
    }

    pub fn file_patch(&self, repo: &Path, what: PatchOf<'_>, change: &FileChange) -> anyhow::Result<String> {
        if !self.is_remote() {
            return mothr_git::file_patch(repo, what, change);
        }
        let of = match what {
            PatchOf::Commit(h) => PatchSpec::Commit(h.into()),
            PatchOf::Between(a, b) => PatchSpec::Between(a.into(), b.into()),
            PatchOf::WorkingTree => PatchSpec::WorkingTree,
        };
        self.call(Call::FilePatch { repo: repo.into(), of, change: change.clone() })
    }

    pub fn perform(&self, repo: &Path, action: &Action) -> anyhow::Result<String> {
        if !self.is_remote() {
            return mothr_git::perform(repo, action);
        }
        self.call(Call::Perform { repo: repo.into(), action: action.clone() })
    }

    pub fn cleanup_candidates(&self, repo: &Path) -> anyhow::Result<Vec<Stale>> {
        if !self.is_remote() {
            return mothr_git::cleanup_candidates(repo);
        }
        self.call(Call::Cleanup { repo: repo.into() })
    }

    /// What the repo has checked out.
    pub fn head(&self, repo: &Path) -> Option<Head> {
        if !self.is_remote() {
            return mothr_projects::git::head(repo);
        }
        self.call(Call::Head { repo: repo.into() }).ok().flatten()
    }

    pub fn local_branches(&self, repo: &Path) -> Vec<String> {
        if !self.is_remote() {
            return mothr_projects::git::local_branches(repo);
        }
        self.call(Call::LocalBranches { repo: repo.into() }).unwrap_or_default()
    }

    pub fn switch_and_pull(&self, repo: &Path, branch: &str) -> anyhow::Result<String> {
        if !self.is_remote() {
            return mothr_projects::git::switch_and_pull(repo, branch);
        }
        self.call(Call::SwitchAndPull { repo: repo.into(), branch: branch.into() })
    }

    /// A project's design, loaded from its files (here, or on the hub's computer).
    pub fn design(&self, project: &Path) -> mothr_design::DesignDoc {
        if !self.is_remote() {
            return mothr_design::load(project);
        }
        let files: Result<mothr_design::DesignFiles, _> = self.hub.post("/api/design/files", &serde_json::json!({ "project": project }));
        files.map(|f| mothr_design::parse_files(&f)).unwrap_or_else(|e| mothr_design::DesignDoc { errors: vec![format!("{e:#}")], ..Default::default() })
    }

    /// The designs among these projects, and in the design folder of the hub's computer.
    pub fn designs(&self, mut candidates: Vec<PathBuf>) -> Vec<mothr_design::FoundDesign> {
        if !self.is_remote() {
            candidates.extend(mothr_design::workspaces_in(&mothr_core::designs_dir()));
            return mothr_design::discover(candidates);
        }
        let found: Vec<mothr_design::FoundFiles> = self.hub.post("/api/design/found", &serde_json::json!({ "candidates": candidates })).unwrap_or_default();
        found.into_iter().map(mothr_design::FoundFiles::into_found).collect()
    }

    /// Make a folder (`name`, one component) for a design that isn't part of a project.
    pub fn design_workspace(&self, name: &str) -> anyhow::Result<PathBuf> {
        if !self.is_remote() {
            let dir = mothr_core::designs_dir().join(name);
            std::fs::create_dir_all(&dir)?;
            return Ok(dir);
        }
        #[derive(serde::Deserialize)]
        struct Made {
            path: PathBuf,
        }
        let made: Made = self.hub.post("/api/design/workspace", &serde_json::json!({ "name": name }))?;
        Ok(made.path)
    }

    /// Tell when a project's design files change.
    pub fn watch_design(&self, project: &Path) -> anyhow::Result<Watch> {
        if !self.is_remote() {
            let (watcher, rx) = mothr_design::watch(project)?;
            return Ok(Watch { rx, _keep: Keep::Local(Some(watcher)) });
        }
        Ok(self.watch_remote("design", project))
    }

    /// Tell when the repo's refs, HEAD or index change (the git graph).
    pub fn watch(&self, repo: &Path) -> anyhow::Result<Watch> {
        if !self.is_remote() {
            let (watcher, rx) = mothr_git::watch(repo)?;
            return Ok(Watch { rx, _keep: Keep::Local(Some(watcher)) });
        }
        Ok(self.watch_remote("repo", repo))
    }

    /// Tell when a file of the checkout, or its commits, change (the Changes panel).
    pub fn watch_tree(&self, root: &Path) -> Watch {
        if !self.is_remote() {
            return Watch { rx: mothr_git::watch_tree(root), _keep: Keep::Local(None) };
        }
        self.watch_remote("tree", root)
    }

    fn watch_remote(&self, kind: &str, path: &Path) -> Watch {
        let (tx, rx) = async_channel::bounded(2);
        let hub = self.hub.clone();
        let route = format!("/api/watch?kind={kind}&path={}", encode(&path.display().to_string()));
        let task = hub.runtime().spawn(async move {
            let mut failures = 0;
            loop {
                match hub.open_stream(&route).await {
                    Ok(stream) => {
                        failures = 0;
                        // The sending half stays open: the connection ends when this does.
                        let (_out, mut incoming) = stream.split();
                        while let Some(frame) = incoming.next().await {
                            if matches!(frame, Frame::Text(_)) && tx.try_send(()).is_err() && tx.is_closed() {
                                return;
                            }
                        }
                    }
                    Err(e) => {
                        failures += 1;
                        if failures >= 10 {
                            tracing::debug!("gave up watching {route}: {e:#}");
                            return;
                        }
                    }
                }
                if tx.is_closed() {
                    return;
                }
                tokio::time::sleep(Duration::from_secs(3)).await;
                // Whatever happened while the link was down.
                let _ = tx.try_send(());
            }
        });
        Watch { rx, _keep: Keep::Remote(task) }
    }
}

/// A route an older hub doesn't have says so plainly.
fn not_found_hint(e: anyhow::Error) -> anyhow::Error {
    if e.to_string().contains("(404") {
        anyhow::anyhow!("That computer runs an older Mothr that can't do this. Update Mothr there")
    } else {
        e
    }
}

/// A watch on a repo or a checkout; it ends when this is dropped.
pub struct Watch {
    pub rx: async_channel::Receiver<()>,
    _keep: Keep,
}

enum Keep {
    Local(#[allow(dead_code)] Option<notify::RecommendedWatcher>),
    Remote(tokio::task::JoinHandle<()>),
}

impl Drop for Keep {
    fn drop(&mut self) {
        if let Keep::Remote(task) = self {
            task.abort();
        }
    }
}

/// `s` as a part of a query string.
pub fn encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"-_.~/".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// Whether `dir` is a git checkout, on the hub's computer. Asked once per folder: the answer is
/// kept (a "no" for a few seconds, in case the folder is made soon).
pub fn is_repo(hub: &Arc<HubClient>, dir: &Path) -> bool {
    if hub.is_local() {
        return dir.join(".git").exists();
    }
    type Answers = Mutex<HashMap<(String, PathBuf), (bool, Instant)>>;
    static KNOWN: LazyLock<Answers> = LazyLock::new(Default::default);
    let key = (hub.origin(), dir.to_path_buf());
    if let Some((yes, at)) = KNOWN.lock().get(&key)
        && (*yes || at.elapsed() < Duration::from_secs(15))
    {
        return *yes;
    }
    let yes = Repo::new(hub.clone()).head(dir).is_some();
    KNOWN.lock().insert(key, (yes, Instant::now()));
    yes
}

// ---------------------------------------------------------------------------------- files

/// Files of another computer that are on this one: pictures a chat shows, kept while the app
/// runs and after.
static FETCHING: LazyLock<Mutex<HashSet<PathBuf>>> = LazyLock::new(Default::default);
/// When a download failed, so it isn't tried on every frame.
static FAILED: LazyLock<Mutex<HashMap<PathBuf, Instant>>> = LazyLock::new(Default::default);
/// Files sent to a hub, and where they came from: no need to fetch them back.
static SENT: LazyLock<Mutex<HashMap<(String, PathBuf), PathBuf>>> = LazyLock::new(Default::default);

/// The path to show `path` from, for a hub whose computer isn't this one: a copy kept here. The
/// first call starts the download and returns where the copy will be. Until it has arrived
/// [`is_fetching`] says so, and the windows are redrawn when it has (or when it failed).
pub fn local_path(hub: &Arc<HubClient>, path: &Path, cx: &gpui_kit::App) -> PathBuf {
    if hub.is_local() {
        return path.to_path_buf();
    }
    let origin = hub.origin();
    if let Some(own) = SENT.lock().get(&(origin.clone(), path.to_path_buf())).filter(|p| p.is_file()) {
        return own.clone();
    }
    let copy = cache_path(&origin, path);
    if copy.is_file() || FAILED.lock().get(&copy).is_some_and(|at| at.elapsed() < Duration::from_secs(30)) {
        return copy;
    }
    if !FETCHING.lock().insert(copy.clone()) {
        return copy;
    }
    let (hub, remote, target) = (hub.clone(), path.to_path_buf(), copy.clone());
    cx.spawn(async move |cx| {
        let done = target.clone();
        let result = cx
            .background_spawn(async move {
                let bytes = hub.fetch_file(&remote)?;
                if let Some(dir) = target.parent() {
                    std::fs::create_dir_all(dir)?;
                }
                let tmp = target.with_extension("part");
                std::fs::write(&tmp, bytes)?;
                std::fs::rename(&tmp, &target)?;
                anyhow::Ok(())
            })
            .await;
        if let Err(e) = &result {
            tracing::debug!("couldn't fetch {}: {e:#}", done.display());
            FAILED.lock().insert(done.clone(), Instant::now());
        }
        FETCHING.lock().remove(&done);
        cx.update(|cx| {
            // GPUI keeps a failed load for good: forget one from before the file was here.
            gpui_kit::ImageSource::from(done).remove_asset(cx);
            cx.refresh_windows();
        });
    })
    .detach();
    copy
}

/// Whether the copy at `path` (from [`local_path`]) is still on its way. Don't give it to `img`
/// before it has arrived: there is nothing to read yet.
pub fn is_fetching(path: &Path) -> bool {
    FETCHING.lock().contains(path)
}

/// Fetch `path` of a hub's computer now (blocking), over any copy, and say where the copy is.
pub fn fetch_now(hub: &Arc<HubClient>, path: &Path) -> anyhow::Result<PathBuf> {
    if hub.is_local() {
        return Ok(path.to_path_buf());
    }
    let copy = cache_path(&hub.origin(), path);
    let bytes = hub.fetch_file(path)?;
    if let Some(dir) = copy.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let tmp = copy.with_extension("part");
    std::fs::write(&tmp, bytes)?;
    std::fs::rename(&tmp, &copy)?;
    Ok(copy)
}

/// When `path` last changed, on the hub's computer (blocking).
pub fn modified(hub: &Arc<HubClient>, path: &Path) -> Option<std::time::SystemTime> {
    if hub.is_local() {
        return std::fs::metadata(path).and_then(|m| m.modified()).ok();
    }
    #[derive(serde::Deserialize)]
    struct Stat {
        modified_ms: Option<u64>,
    }
    let stat: Stat = hub.get("/api/fs/stat", &[("path", path.display().to_string())]).ok()?;
    stat.modified_ms.map(|ms| std::time::UNIX_EPOCH + Duration::from_millis(ms))
}

/// Where a copy of `path` of a hub lives here.
pub fn cache_path(origin: &str, path: &Path) -> PathBuf {
    use std::hash::{Hash as _, Hasher as _};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    (origin, path).hash(&mut hasher);
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "file".into());
    mothr_core::data_dir().join("remote-files").join(format!("{:016x}-{name}", hasher.finish()))
}

/// A file the user picked, as the hub's computer can read it: the same path when the hub is on
/// this computer, else a copy uploaded to the hub. Blocks.
pub fn to_hub(hub: &Arc<HubClient>, path: &Path) -> anyhow::Result<PathBuf> {
    if hub.is_local() {
        return Ok(path.to_path_buf());
    }
    let key = (hub.origin(), path.to_path_buf());
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "file".into());
    let bytes = std::fs::read(path).with_context(|| format!("couldn't read {}", path.display()))?;
    let there = hub.upload_file(&name, bytes)?;
    SENT.lock().insert((key.0, there.clone()), path.to_path_buf());
    Ok(there)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn query_values_are_escaped() {
        assert_eq!(encode("/home/me/my repo"), "/home/me/my%20repo");
        assert_eq!(encode("a&b=c"), "a%26b%3Dc");
        assert_eq!(encode("é"), "%C3%A9");
    }

    #[test]
    fn copies_of_remote_files_are_kept_apart_by_computer_and_path() {
        let a = cache_path("ssh://a", Path::new("/x/y.png"));
        let b = cache_path("ssh://b", Path::new("/x/y.png"));
        let c = cache_path("ssh://a", Path::new("/x/z.png"));
        assert!(a != b && a != c);
        assert!(a.to_string_lossy().ends_with("-y.png"));
    }
}
