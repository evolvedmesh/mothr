//! From edits to a merged pull request, for the command palette: the same steps the panel offers.

use crate::store::Store;
use crate::ui::host::host;
use crate::ui::palette::Commands;
use gpui_kit::*;
use mothr_core::*;
use mothr_ui::pr::{open_branch, open_commit, open_create, open_merge, picked, plural};

/// `m` is a chat in a repo that isn't a subagent.
pub fn commands(store: &Entity<Store>, m: &SessionMeta, out: &mut Commands, cx: &App) {
    let id = m.id;
    let s = store.read(cx);
    let status = s.pull_requests.get(&id);
    let ready = s.github.status.is_ready();
    let pr = status.and_then(|s| s.pr.clone());
    let url = pr.as_ref().map(|p| p.url.clone()).or_else(|| m.pr.as_ref().map(|p| p.url.clone()));
    out.send(store, "Pull Request", "Check It Now", AppCommand::PrRefresh { id }).alias("Refresh Pull Request").detail("And what isn't committed or pushed");
    if let Some(url) = url {
        out.link("Pull Request", "Open on GitHub", url.clone()).alias("View Pull Request");
        out.copy("Pull Request", "Copy Link", url);
    }
    let live = pr.as_ref().is_none_or(|p| p.state.is_live());
    if let Some(g) = status.map(|s| s.git.clone()).filter(|_| live) {
        if g.uncommitted > 0 {
            let (store, branch) = (store.clone(), g.branch.clone());
            out.add("Git", "Commit…", move |window, cx| open_commit(host(&store), id, g.uncommitted, branch.clone(), window, cx)).detail(plural(g.uncommitted, "file changed", "files changed")).alias("Commit Changes");
        }
        if g.on_default_branch() {
            let (store, suggested) = (store.clone(), g.suggested_branch.clone());
            out.add("Git", "Start a Branch…", move |window, cx| open_branch(host(&store), id, suggested.clone(), window, cx)).alias("Create Branch").detail(format!("On {} now", g.default_branch.clone().unwrap_or_default()));
        } else if ready && g.remote && g.github.is_some() && g.branch.is_some() {
            let pushed = g.pushed && g.unpushed == 0;
            if !pushed {
                out.send(store, "Git", "Push", AppCommand::GitPush { id }).detail(g.branch.clone().map(|b| format!("to origin/{b}")).unwrap_or_default());
            } else if pr.is_none() && m.pr.is_none() {
                let (store, base, title) = (store.clone(), g.base.clone().unwrap_or_default(), m.title.clone());
                out.add("Pull Request", "Create…", move |window, cx| open_create(host(&store), id, base.clone(), title.clone(), window, cx)).alias("Create Pull Request").alias("Open Pull Request");
            }
        }
    }
    let Some(pr) = pr else { return };
    if !pr.state.is_live() {
        if pr.state == PrState::Merged && m.worktree.is_none() && !pr.base.is_empty() {
            out.send(store, "Pull Request", format!("Switch to {}", pr.base), AppCommand::PrSwitchToBase { id }).detail("Check out the branch it merged into and pull it");
        }
        return;
    }
    if !ready {
        return;
    }
    if pr.failing().count() > 0 {
        out.send(store, "Pull Request", "Fix Failing Checks", AppCommand::PrFixChecks { id }).detail("Sends them to the agent, with the end of their logs");
    }
    if !pr.checks.is_empty() {
        let checks = pr.checks.clone();
        out.pick("Pull Request", "Open a Check…", "Which check", move |out, _, _| {
            for c in checks.iter().filter(|c| !c.url.is_empty()) {
                out.link("", if c.workflow.is_empty() || c.workflow == c.name { c.name.clone() } else { format!("{} / {}", c.workflow, c.name) }, c.url.clone()).detail(c.state.label());
            }
        });
    }
    if !pr.threads.is_empty() {
        let ticked = picked(cx, id, &pr);
        let threads: Vec<String> = pr.threads.iter().filter(|t| ticked.contains(&t.id)).map(|t| t.id.clone()).collect();
        if !threads.is_empty() {
            out.send(store, "Pull Request", format!("Send {} to the Agent", plural(threads.len(), "Comment", "Comments")), AppCommand::PrSendComments { id, threads }).id("pr.send-comments").alias("Send Review Comments");
        }
        let (all, store2) = (pr.threads.clone(), store.clone());
        out.pick("Pull Request", "Send One Comment to the Agent…", "Which review comment", move |out, _, _| {
            for t in &all {
                let text = t.comments.first().map(|c| c.body.trim().lines().next().unwrap_or_default().to_string()).unwrap_or_default();
                out.send(&store2, "", t.place(), AppCommand::PrSendComments { id, threads: vec![t.id.clone()] }).detail(text);
            }
        });
        let all = pr.threads.clone();
        out.pick("Pull Request", "Open a Review Comment…", "Which review comment", move |out, _, _| {
            for t in &all {
                if let Some(c) = t.comments.first().filter(|c| !c.url.is_empty()) {
                    out.link("", t.place(), c.url.clone()).detail(c.body.trim().lines().next().unwrap_or_default().to_string());
                }
            }
        });
    }
    if pr.mergeable != Mergeable::Conflicting && pr.state != PrState::Draft {
        let (store, details) = (store.clone(), pr);
        out.add("Pull Request", "Merge…", move |window, cx| open_merge(host(&store), id, details.clone(), window, cx)).alias("Merge Pull Request");
    }
}
