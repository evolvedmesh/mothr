//! GitHub Actions: a button for a repo's header (chat or project) that opens
//! the repo's workflow runs, or helps sign in to GitHub when `gh` isn't ready.

use super::kit::*;
use super::tokens::{self, sz};
use super::host::HostRef;
use gpui_kit::component::{
    Sizable as _,
    button::{Button, ButtonVariants as _},
    h_flex,
    popover::Popover,
    v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use mothr_core::*;
use std::path::PathBuf;

/// The color a run state is shown in.
fn state_color(state: RunState, pal: &tokens::Palette) -> Hsla {
    match state {
        RunState::Success => pal.success,
        RunState::Failure => pal.danger,
        RunState::Running => pal.brand,
        RunState::Queued => pal.warning,
        RunState::Cancelled | RunState::Other => pal.text_faint,
    }
}

fn state_icon(state: RunState, pal: &tokens::Palette) -> AnyElement {
    let color = state_color(state, pal);
    match state {
        RunState::Success => icon("circle-check").size(sz(15.)).text_color(color).into_any_element(),
        RunState::Failure => icon("circle-x").size(sz(15.)).text_color(color).into_any_element(),
        RunState::Running => div().size(sz(15.)).flex().items_center().justify_center().child(pulse_dot("gh-run-pulse", color)).into_any_element(),
        RunState::Queued => icon("clock").size(sz(15.)).text_color(color).into_any_element(),
        RunState::Cancelled | RunState::Other => icon("circle-slash").size(sz(15.)).text_color(color).into_any_element(),
    }
}

/// The newest run per workflow decides the button's color; anything running wins.
fn overall(runs: &[WorkflowRun]) -> Option<RunState> {
    if runs.iter().any(|r| r.state.is_active()) {
        return Some(RunState::Running);
    }
    runs.first().map(|r| r.state)
}

/// A header button for the repo at `project`, or nothing if Mothr doesn't know it as a GitHub
/// repo (or GitHub Actions is off). `compact` drops the label.
pub fn actions_button(id: &'static str, project: PathBuf, host: HostRef, anchor: Anchor, cx: &App) -> Option<AnyElement> {
    let pal = tokens::p(cx);
    let gh = host.github(cx);
    let repo = repo_of(gh, &project)?;
    let ready = gh.status.is_ready();
    let running = repo.active().count();
    let tint = if ready { overall(&repo.runs).map(|st| state_color(st, &pal)) } else { Some(pal.warning) };
    let tip = match (ready, running, repo.runs.first()) {
        (false, ..) => format!("{} · connect GitHub to see its Actions", repo.repo),
        (true, n, _) if n > 0 => format!("{} · {n} running", repo.repo),
        (true, _, Some(r)) => format!("{} · {} {}", repo.repo, r.workflow, r.state.label().to_lowercase()),
        (true, ..) => format!("{} · GitHub Actions", repo.repo),
    };
    let trigger = Button::new(id).ghost().small().tappable().h(sz(26.)).min_w(sz(28.)).tooltip(tip).child(
        h_flex()
            .gap(sz(6.))
            .px(sz(2.))
            .items_center()
            .child(icon("workflow").size(sz(14.)).text_color(tint.unwrap_or(pal.text_muted)))
            .when(ready && running > 0, |d| d.child(div().text_size(sz(tokens::text::SM)).text_color(pal.brand).child(running.to_string()))),
    );
    Some(
        Popover::new(SharedString::from(format!("{id}-popover")))
            .anchor(anchor)
            // Developer hook: screenshots can't click, so MOTHR_DEV_ACTIONS=open starts it open.
            .default_open(std::env::var("MOTHR_DEV_ACTIONS").is_ok_and(|v| v == "open"))
            .trigger(trigger)
            .content(move |_, _, cx| div().w(sz(400.)).max_h(sz(420.)).child(panel(&host, &project, cx)))
            .into_any_element(),
    )
}

fn repo_of<'a>(gh: &'a GithubSnapshot, project: &std::path::Path) -> Option<&'a RepoRuns> {
    gh.repos.iter().find(|r| r.project == project)
}

/// A repo's workflow runs, or what stands in the way of reading them.
pub fn panel(host: &HostRef, project: &std::path::Path, cx: &App) -> AnyElement {
    let pal = tokens::p(cx);
    let gh = host.github(cx).clone();
    let Some(repo) = repo_of(&gh, project).cloned() else {
        return div().p(sz(8.)).text_size(sz(tokens::text::SM)).text_color(pal.text_faint).child("This repo isn't on GitHub").into_any_element();
    };
    let refresh_host = host.clone();
    let refresh = Button::new("gh-refresh").ghost().small().tappable().icon(icon("refresh-cw")).tooltip("Check GitHub now").on_click(move |_, window, cx| {
        refresh_host.dispatch(AppCommand::GithubRefresh { project: None }, window, cx);
    });
    let head = h_flex()
        .px(sz(8.))
        .pb(sz(6.))
        .gap(sz(8.))
        .items_center()
        .child(icon("github").size(sz(15.)).text_color(pal.text_muted))
        .child(div().flex_1().min_w_0().truncate().font_weight(FontWeight::MEDIUM).child(repo.repo.clone()))
        .child(refresh);

    let body = connect_body(host, &gh, &ACTIONS, &pal).unwrap_or_else(|| runs_list(&repo, &pal));
    v_flex().w_full().child(head).child(body).into_any_element()
}

/// Why Mothr wants GitHub, in the words the sign-in help uses.
pub struct Need {
    /// "Mothr uses it to …"
    uses: &'static str,
    /// "Sign in to GitHub to …"
    goal: &'static str,
    /// "the token can't …"
    cant: &'static str,
}

const ACTIONS: Need = Need { uses: "read your Actions runs", goal: "see the Actions runs of this repo and hear when they finish", cant: "read workflow runs" };

/// What opening, watching and merging pull requests needs.
pub const PULL_REQUESTS: Need = Need { uses: "open, watch and merge pull requests", goal: "open and merge pull requests from here", cant: "open pull requests" };

/// What stands in the way of using GitHub: a sign-in under way, `gh` missing, signed out, or
/// missing access, each with its button. None when it's ready.
pub fn connect_body(host: &HostRef, gh: &GithubSnapshot, need: &Need, pal: &tokens::Palette) -> Option<AnyElement> {
    if let Some(flow) = gh.auth.clone() {
        return Some(auth_flow(host, flow, pal));
    }
    Some(match &gh.status {
        GithubStatus::Ready { .. } => return None,
        GithubStatus::Unknown => note("Checking GitHub…", None, pal).into_any_element(),
        GithubStatus::Missing => v_flex()
            .gap(sz(8.))
            .child(note(format!("The GitHub CLI (gh) isn't installed. Mothr uses it to {}.", need.uses), None, pal))
            .child(
                h_flex()
                    .px(sz(8.))
                    .gap(sz(8.))
                    .child(Button::new("gh-get").small().tappable().icon(icon("external-link")).label("Get the GitHub CLI").on_click(|_, _, cx| cx.open_url("https://cli.github.com")))
                    .child(command_button(host, "gh-recheck", "I've installed it", AppCommand::GithubRefresh { project: None })),
            )
            .into_any_element(),
        GithubStatus::SignedOut => v_flex()
            .gap(sz(8.))
            .child(note(format!("Sign in to GitHub to {}.", need.goal), None, pal))
            .child(h_flex().px(sz(8.)).child(command_button(host, "gh-signin", "Sign in with GitHub", AppCommand::GithubSignIn).primary()))
            .into_any_element(),
        GithubStatus::NeedsAccess { user, missing } => v_flex()
            .gap(sz(8.))
            .child(note(format!("Signed in as {user}, but the token can't {}. It needs the {} permission.", need.cant, missing.join(", ")), None, pal))
            .child(h_flex().px(sz(8.)).child(command_button(host, "gh-grant", "Grant access", AppCommand::GithubGrantAccess).primary()))
            .into_any_element(),
    })
}

fn command_button(host: &HostRef, id: &'static str, label: &'static str, command: AppCommand) -> Button {
    let host = host.clone();
    Button::new(id).small().tappable().label(label).on_click(move |_, window, cx| {
        host.dispatch(command.clone(), window, cx);
    })
}

fn note(text: impl Into<SharedString>, tone: Option<Hsla>, pal: &tokens::Palette) -> Div {
    div().px(sz(8.)).py(sz(4.)).text_size(sz(tokens::text::SM)).text_color(tone.unwrap_or(pal.text_muted)).child(text.into())
}

/// The one-time code to type in the browser while `gh` waits.
fn auth_flow(host: &HostRef, flow: GithubAuthFlow, pal: &tokens::Palette) -> AnyElement {
    let waiting = flow.code.is_empty();
    let (code, url) = (flow.code.clone(), flow.url.clone());
    let cancel_host = host.clone();
    v_flex()
        .gap(sz(10.))
        .child(note(
            if waiting { format!("{}: starting…", flow.purpose) } else { format!("{}: enter this code on GitHub, then come back.", flow.purpose) },
            None,
            pal,
        ))
        .when(!waiting, |d| {
            d.child(
                h_flex().px(sz(8.)).child(
                    div()
                        .px(sz(14.))
                        .py(sz(8.))
                        .rounded(sz(tokens::radius::MD))
                        .bg(pal.surface_hover)
                        .border_1()
                        .border_color(pal.border_strong)
                        .font_family(tokens::FONT_MONO)
                        .text_size(sz(tokens::text::XL))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(code.clone()),
                ),
            )
        })
        .child(
            h_flex()
                .px(sz(8.))
                .gap(sz(8.))
                .when(!waiting, |d| {
                    d.child(Button::new("gh-copy").small().tappable().icon(icon("copy")).label("Copy code").on_click(move |_, _, cx| {
                        super::menus::write_clipboard(&code, cx);
                    }))
                })
                .child(Button::new("gh-open").small().tappable().primary().icon(icon("external-link")).label("Open GitHub").on_click(move |_, _, cx| cx.open_url(&url)))
                .child(Button::new("gh-cancel").small().tappable().ghost().label("Cancel").on_click(move |_, window, cx| {
                    cancel_host.dispatch(AppCommand::GithubCancelAuth, window, cx);
                })),
        )
        .into_any_element()
}

fn runs_list(repo: &RepoRuns, pal: &tokens::Palette) -> AnyElement {
    let pal = *pal;
    let mut col = v_flex().id("gh-runs").gap(sz(1.)).max_h(sz(360.)).overflow_y_scroll();
    if let Some(e) = &repo.error {
        col = col.child(note(e.clone(), Some(pal.warning), &pal));
    }
    if repo.runs.is_empty() && repo.error.is_none() {
        return note("No workflow runs yet", None, &pal).into_any_element();
    }
    for run in &repo.runs {
        let url = run.url.clone();
        let when = run.updated_at.or(run.started_at).map(relative_time);
        col = col.child(
            h_flex()
                .id(SharedString::from(format!("gh-run-{}", run.id)))
                .px(sz(8.))
                .py(sz(6.))
                .gap(sz(10.))
                .items_center()
                .rounded(sz(tokens::radius::MD))
                .cursor_pointer()
                .hover(move |d| d.bg(pal.surface_hover))
                .on_click(move |_, _, cx| cx.open_url(&url))
                .child(div().flex_none().child(state_icon(run.state, &pal)))
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .gap(sz(1.))
                        .child(
                            h_flex()
                                .gap(sz(6.))
                                .min_w_0()
                                .child(div().flex_none().font_weight(FontWeight::MEDIUM).child(run.workflow.clone()))
                                .when(run.title != run.workflow, |d| d.child(div().min_w_0().truncate().text_color(pal.text_muted).child(run.title.clone()))),
                        )
                        .child(
                            h_flex()
                                .gap(sz(6.))
                                .text_size(sz(tokens::text::XS))
                                .text_color(pal.text_faint)
                                .child(icon("git-branch").size(sz(11.)))
                                .child(div().min_w_0().truncate().child(run.branch.clone()))
                                .child(div().flex_none().child(format!("· {}", run.event.replace('_', " "))))
                                .when_some(when, |d, w| d.child(div().flex_none().child(format!("· {w}")))),
                        ),
                )
                .child(div().flex_none().text_size(sz(tokens::text::XS)).text_color(state_color(run.state, &pal)).child(run.state.label())),
        );
    }
    col.into_any_element()
}
