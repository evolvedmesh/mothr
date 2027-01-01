//! GitHub Actions through the `gh` CLI: poll the runs of the repos Mothr knows, tell the chats
//! working in a repo when a run finishes, and run the sign-in helpers.

use super::*;
use mothr_github::AuthKind;
use std::time::Instant;

/// Repos watched at most (chats first, then pinned projects).
const MAX_REPOS: usize = 16;
/// How many runs of a repo are kept.
const RUNS_KEPT: usize = 12;
/// A finished run that Mothr never saw running still counts as news for this long.
const FRESH: chrono::Duration = chrono::Duration::minutes(15);

/// Repos kept watched because a view showed them.
const VIEWED_KEPT: usize = 6;

const ACTIVE_EVERY: Duration = Duration::from_secs(20);
const CHAT_EVERY: Duration = Duration::from_secs(60);
const IDLE_EVERY: Duration = Duration::from_secs(300);
const STATUS_READY_EVERY: Duration = Duration::from_secs(600);
const STATUS_NOT_READY_EVERY: Duration = Duration::from_secs(60);

#[derive(Default)]
pub(crate) struct GithubState {
    pub(crate) status: GithubStatus,
    status_at: Option<Instant>,
    /// By project folder.
    repos: BTreeMap<PathBuf, RepoRuns>,
    auth: Option<GithubAuthFlow>,
    auth_handle: Option<mothr_github::AuthFlow>,
    /// "owner/name" of a folder (None: not a GitHub repo).
    slugs: HashMap<PathBuf, Option<String>>,
    /// The state each run of a repo was last seen in. A repo is in here once it was read once.
    seen: HashMap<String, HashMap<u64, RunState>>,
    due: HashMap<String, Instant>,
    /// Folders a view asked about, oldest first.
    viewed: Vec<PathBuf>,
}

impl GithubState {
    pub(crate) fn snapshot(&self) -> GithubSnapshot {
        GithubSnapshot { status: self.status.clone(), repos: self.repos.values().cloned().collect(), auth: self.auth.clone() }
    }
}

/// A finished run worth telling the chats about.
#[derive(Debug, Clone, PartialEq)]
struct Finished {
    repo: String,
    run: WorkflowRun,
}

/// Runs that finished since `seen` (None: the repo is read for the first time, so everything
/// finished already is old news).
fn finished_since(repo: &str, seen: Option<&HashMap<u64, RunState>>, runs: &[WorkflowRun], now: chrono::DateTime<chrono::Utc>) -> Vec<Finished> {
    let Some(seen) = seen else { return vec![] };
    runs.iter()
        .filter(|r| matches!(r.state, RunState::Success | RunState::Failure))
        .filter(|r| match seen.get(&r.id) {
            Some(before) => before.is_active(),
            // Started and finished between two polls.
            None => r.updated_at.is_some_and(|t| now - t < FRESH),
        })
        .map(|r| Finished { repo: repo.to_string(), run: r.clone() })
        .collect()
}

fn summary(f: &Finished) -> (NoticeLevel, String) {
    let verb = if f.run.state == RunState::Success { "passed" } else { "failed" };
    let level = if f.run.state == RunState::Success { NoticeLevel::Info } else { NoticeLevel::Warning };
    let title: String = f.run.title.chars().take(70).collect();
    (level, format!("GitHub Actions: {} {verb} on {} · {title}", f.run.workflow, f.run.branch))
}

impl Hub {
    pub(crate) async fn github_loop(self: Arc<Self>) {
        loop {
            if self.settings.read().github_actions {
                self.github_tick().await;
                self.pr_tick().await;
                self.inbox_tick().await;
            }
            tokio::select! {
                _ = tokio::time::sleep(Duration::from_secs(10)) => {}
                _ = self.github_wake.notified() => {}
            }
        }
    }

    /// Look at GitHub now (and re-check the sign-in).
    pub(crate) fn github_refresh(&self, project: Option<PathBuf>) {
        {
            let mut st = self.state.write();
            st.github.status_at = None;
            st.github.due.clear();
            if let Some(p) = project {
                st.github.viewed.retain(|v| *v != p);
                st.github.viewed.push(p);
                let extra = st.github.viewed.len().saturating_sub(VIEWED_KEPT);
                st.github.viewed.drain(..extra);
            }
        }
        self.github_wake.notify_one();
    }

    async fn github_tick(&self) {
        let status_stale = {
            let st = self.state.read();
            let every = if st.github.status.is_ready() { STATUS_READY_EVERY } else { STATUS_NOT_READY_EVERY };
            st.github.status_at.is_none_or(|t| t.elapsed() > every)
        };
        if status_stale {
            let status = tokio::task::spawn_blocking(mothr_github::status).await.unwrap_or_default();
            self.set_github_status(status);
        }
        let ready = self.state.read().github.status.is_ready();
        // Folders to watch, and which have a chat in them.
        let (watched, with_chat) = self.github_watched();
        let mut by_slug: BTreeMap<String, Vec<PathBuf>> = BTreeMap::new();
        for path in &watched {
            if let Some(slug) = self.github_slug(path).await {
                by_slug.entry(slug).or_default().push(path.clone());
            }
        }
        if !ready {
            // Still note which folders are GitHub repos, so views can offer to sign in there.
            let mut added = vec![];
            {
                let mut st = self.state.write();
                for (slug, paths) in &by_slug {
                    for path in paths {
                        if !st.github.repos.contains_key(path) {
                            let repo = RepoRuns { project: path.clone(), repo: slug.clone(), ..Default::default() };
                            st.github.repos.insert(path.clone(), repo.clone());
                            added.push(repo);
                        }
                    }
                }
            }
            for repo in added {
                self.broadcast(HubEvent::Github { repo });
            }
            return;
        }
        let now = Instant::now();
        let mut jobs = vec![];
        for (slug, paths) in by_slug {
            let (due, active) = {
                let st = self.state.read();
                let active = paths.iter().any(|p| st.github.repos.get(p).is_some_and(|r| r.active().next().is_some()));
                (st.github.due.get(&slug).is_none_or(|t| *t <= now), active)
            };
            if !due {
                continue;
            }
            let every = if active { ACTIVE_EVERY } else if paths.iter().any(|p| with_chat.contains(p)) { CHAT_EVERY } else { IDLE_EVERY };
            self.state.write().github.due.insert(slug.clone(), now + every);
            jobs.push((slug.clone(), paths, tokio::task::spawn_blocking(move || mothr_github::runs(&slug, RUNS_KEPT))));
        }
        for (slug, paths, job) in jobs {
            let result = job.await.unwrap_or_else(|_| Err("GitHub request failed".into()));
            self.apply_runs(&slug, &paths, result);
        }
    }

    /// The folders to look at (live chats, folders a view shows, then pinned and recent projects) and those with a live chat.
    fn github_watched(&self) -> (Vec<PathBuf>, HashSet<PathBuf>) {
        let mut chat_dirs: Vec<PathBuf> = vec![];
        {
            let st = self.state.read();
            for s in st.sessions.iter().filter(|s| !s.meta.archived && s.meta.parent.is_none() && st.drivers.contains_key(&s.meta.id)) {
                for p in std::iter::once(&s.meta.project).chain(&s.meta.extra_projects) {
                    if !chat_dirs.contains(p) {
                        chat_dirs.push(p.clone());
                    }
                }
            }
        }
        let with_chat: HashSet<PathBuf> = chat_dirs.iter().cloned().collect();
        let mut all = chat_dirs;
        let viewed = self.state.read().github.viewed.clone();
        for p in viewed.into_iter().rev().chain(self.projects.pinned().into_iter().chain(self.projects.recent(8)).map(|p| p.path)) {
            if !all.contains(&p) {
                all.push(p);
            }
        }
        all.retain(|p| p.is_dir());
        all.truncate(MAX_REPOS);
        (all, with_chat)
    }

    async fn github_slug(&self, path: &std::path::Path) -> Option<String> {
        if let Some(known) = self.state.read().github.slugs.get(path) {
            return known.clone();
        }
        let p = path.to_path_buf();
        let slug = tokio::task::spawn_blocking(move || mothr_github::repo_slug(&p)).await.ok().flatten();
        self.state.write().github.slugs.insert(path.to_path_buf(), slug.clone());
        slug
    }

    pub(crate) fn set_github_status(&self, status: GithubStatus) {
        let changed = {
            let mut st = self.state.write();
            st.github.status_at = Some(Instant::now());
            let changed = st.github.status != status;
            if changed {
                st.github.status = status.clone();
                if !status.is_ready() {
                    for r in st.github.repos.values_mut() {
                        r.runs.clear();
                        r.error = None;
                    }
                    st.github.seen.clear();
                }
                // A folder that wasn't a GitHub repo may have gained a remote.
                st.github.slugs.retain(|_, s| s.is_some());
            }
            changed
        };
        if changed {
            self.broadcast(HubEvent::GithubStatus { status });
        }
    }

    fn apply_runs(&self, slug: &str, paths: &[PathBuf], result: Result<Vec<WorkflowRun>, String>) {
        let now = chrono::Utc::now();
        let mut updated = vec![];
        let mut finished = vec![];
        {
            let mut st = self.state.write();
            // A failed poll keeps what was shown and isn't news.
            if let Ok(runs) = &result {
                finished = finished_since(slug, st.github.seen.get(slug), runs, now);
                st.github.seen.insert(slug.to_string(), runs.iter().map(|r| (r.id, r.state)).collect());
            }
            for path in paths {
                let next = match &result {
                    Ok(runs) => RepoRuns { project: path.clone(), repo: slug.to_string(), runs: runs.clone(), error: None },
                    Err(e) => RepoRuns {
                        project: path.clone(),
                        repo: slug.to_string(),
                        runs: st.github.repos.get(path).map(|r| r.runs.clone()).unwrap_or_default(),
                        error: Some(e.clone()),
                    },
                };
                if st.github.repos.get(path) != Some(&next) {
                    st.github.repos.insert(path.clone(), next.clone());
                    updated.push(next);
                }
            }
        }
        for repo in updated {
            self.broadcast(HubEvent::Github { repo });
        }
        for f in finished {
            self.notify_run_finished(&f, paths);
        }
    }

    /// A toast, an alert, and a note in every running chat working in the repo.
    fn notify_run_finished(&self, f: &Finished, paths: &[PathBuf]) {
        let (level, text) = summary(f);
        let chats: Vec<SessionId> = {
            let st = self.state.read();
            st.sessions
                .iter()
                .filter(|s| !s.meta.archived && s.meta.parent.is_none() && st.drivers.contains_key(&s.meta.id))
                .filter(|s| std::iter::once(&s.meta.project).chain(&s.meta.extra_projects).any(|p| paths.contains(p)))
                .map(|s| s.meta.id)
                .collect()
        };
        let about = alerts::chat_on(self.state.read().sessions.iter().map(|s| &s.meta), paths, &f.run.branch);
        self.alert(alerts::run_alert(&f.repo, &f.run, about));
        for id in &chats {
            self.on_session_event(*id, SessionEvent::Upsert { entry: Entry::Notice { id: new_entry_id(), level, text: text.clone() } });
        }
        self.broadcast(HubEvent::Toast { level, text: format!("{} · {}", f.repo, text.trim_start_matches("GitHub Actions: ")) });
    }

    // ------------------------------------------------------------------ sign-in helpers

    pub(crate) fn github_auth(&self, kind: AuthKind) -> anyhow::Result<()> {
        let hub = self.me.upgrade().ok_or_else(|| anyhow::anyhow!("Mothr is shutting down"))?;
        self.github_cancel_auth();
        let placeholder = GithubAuthFlow { code: String::new(), url: "https://github.com/login/device".into(), purpose: kind.purpose().into() };
        self.state.write().github.auth = Some(placeholder.clone());
        self.broadcast(HubEvent::GithubAuth { flow: Some(placeholder) });
        let (on_flow, on_done) = (hub.clone(), hub);
        let handle = mothr_github::start_auth(
            kind,
            move |flow| {
                on_flow.state.write().github.auth = Some(flow.clone());
                on_flow.broadcast(HubEvent::GithubAuth { flow: Some(flow) });
            },
            move |result| {
                {
                    let mut st = on_done.state.write();
                    st.github.auth = None;
                    st.github.auth_handle = None;
                }
                on_done.broadcast(HubEvent::GithubAuth { flow: None });
                match result {
                    Ok(()) => {
                        on_done.broadcast(HubEvent::Toast { level: NoticeLevel::Info, text: "GitHub is connected".into() });
                        on_done.github_refresh(None);
                    }
                    // A cancel ends `gh` too; say nothing then.
                    Err(e) if !e.is_empty() && !e.contains("signal") => {
                        on_done.broadcast(HubEvent::Toast { level: NoticeLevel::Warning, text: format!("GitHub sign-in didn't finish: {e}") });
                    }
                    Err(_) => {}
                }
            },
        );
        match handle {
            Ok(h) => {
                self.state.write().github.auth_handle = Some(h);
                Ok(())
            }
            Err(e) => {
                self.state.write().github.auth = None;
                self.broadcast(HubEvent::GithubAuth { flow: None });
                anyhow::bail!(e)
            }
        }
    }

    pub(crate) fn github_cancel_auth(&self) {
        let handle = {
            let mut st = self.state.write();
            st.github.auth = None;
            st.github.auth_handle.take()
        };
        if let Some(h) = handle {
            h.cancel();
            self.broadcast(HubEvent::GithubAuth { flow: None });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(id: u64, state: RunState, age_min: i64) -> WorkflowRun {
        WorkflowRun {
            id,
            workflow: "CI".into(),
            title: "t".into(),
            branch: "dev".into(),
            sha: "a".into(),
            event: "push".into(),
            state,
            url: String::new(),
            started_at: None,
            updated_at: Some(chrono::Utc::now() - chrono::Duration::minutes(age_min)),
        }
    }

    #[test]
    fn first_read_is_quiet() {
        let runs = [run(1, RunState::Success, 1)];
        assert!(finished_since("a/b", None, &runs, chrono::Utc::now()).is_empty());
    }

    #[test]
    fn running_to_done_notifies_once() {
        let seen: HashMap<u64, RunState> = [(1, RunState::Running), (2, RunState::Success), (3, RunState::Running)].into();
        let runs = [run(1, RunState::Success, 0), run(2, RunState::Success, 0), run(3, RunState::Cancelled, 0)];
        let f = finished_since("a/b", Some(&seen), &runs, chrono::Utc::now());
        assert_eq!(f.len(), 1);
        assert_eq!(f[0].run.id, 1);
    }

    #[test]
    fn quick_runs_between_polls_count_but_old_ones_do_not() {
        let seen: HashMap<u64, RunState> = HashMap::new();
        let runs = [run(5, RunState::Failure, 2), run(6, RunState::Success, 600)];
        let f = finished_since("a/b", Some(&seen), &runs, chrono::Utc::now());
        assert_eq!(f.iter().map(|f| f.run.id).collect::<Vec<_>>(), vec![5]);
        assert!(summary(&f[0]).1.contains("failed"));
    }
}
