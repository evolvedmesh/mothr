//! GitHub's sign-in and the workflow runs of the repo on screen, for the command palette.

use crate::store::Store;
use crate::ui::palette::Commands;
use gpui_kit::*;
use mothr_core::*;

/// `project` is the repo the page is about.
pub fn commands(store: &Entity<Store>, project: Option<&std::path::Path>, out: &mut Commands, cx: &App) {
    let s = store.read(cx);
    out.send(store, "GitHub", "Check GitHub Now", AppCommand::GithubRefresh { project: None }).alias("Refresh Actions");
    if let Some(flow) = &s.github.auth {
        if !flow.code.is_empty() {
            out.copy("GitHub", "Copy the Sign-In Code", flow.code.clone()).detail(flow.code.clone());
        }
        out.link("GitHub", "Open the Sign-In Page", flow.url.clone());
        out.send(store, "GitHub", "Cancel Sign-In", AppCommand::GithubCancelAuth);
    } else {
        match &s.github.status {
            GithubStatus::Missing => {
                out.link("GitHub", "Get the GitHub CLI", "https://cli.github.com").detail("Mothr uses gh to talk to GitHub");
            }
            GithubStatus::SignedOut => {
                out.send(store, "GitHub", "Sign In", AppCommand::GithubSignIn);
            }
            GithubStatus::NeedsAccess { missing, .. } => {
                out.send(store, "GitHub", "Grant Access", AppCommand::GithubGrantAccess).detail(format!("Mothr needs {}", missing.join(", ")));
            }
            GithubStatus::Ready { .. } | GithubStatus::Unknown => {}
        }
    }
    let Some(repo) = project.and_then(|p| s.github.repos.iter().find(|r| r.project == p)) else { return };
    out.link("GitHub", format!("Open {}", repo.repo), format!("https://github.com/{}", repo.repo)).id("github.repo").alias("Open Repo on GitHub");
    let runs = repo.runs.clone();
    if !runs.is_empty() {
        out.pick("GitHub", "Open a Workflow Run…", "Runs, the newest first", move |out, _, _| {
            for run in &runs {
                let when = run.updated_at.or(run.started_at).map(crate::ui::kit::relative_time).unwrap_or_default();
                out.link("", format!("{} · {}", run.workflow, run.title), run.url.clone()).detail(format!("{} · {} · {when}", run.state.label(), run.branch));
            }
        })
        .alias("GitHub Actions");
    }
}
