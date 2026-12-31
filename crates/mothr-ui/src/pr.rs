//! A chat's pull request: the chip in its header, the panel behind it (what
//! stands between the chat's edits and a merge, its checks and review comments) and the small
//! forms to commit, start a branch, open the pull request and merge it.

use super::github::{PULL_REQUESTS, connect_body};
use super::kit::*;
use super::tokens::{self, sz};
use super::host::{HostEvent, HostRef};
use gpui_kit::component::{
    Disableable as _, Sizable as _, WindowExt as _,
    button::{Button, ButtonVariants as _},
    checkbox::Checkbox,
    dialog::DialogContent,
    h_flex,
    input::{Input, InputState, Textarea, TextareaState},
    popover::Popover,
    switch::Switch,
    v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use mothr_core::*;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

// ---------------------------------------------------------------------- what the user ticked

/// The review threads ticked to send, per chat. Until the user ticks something, the open ones
/// count as ticked.
#[derive(Default)]
struct Picks(HashMap<SessionId, (bool, HashSet<String>)>);

impl Global for Picks {}

pub fn picked(cx: &App, id: SessionId, pr: &PrDetails) -> HashSet<String> {
    match cx.try_global::<Picks>().and_then(|p| p.0.get(&id)) {
        Some((true, ids)) => ids.iter().filter(|i| pr.threads.iter().any(|t| &t.id == *i)).cloned().collect(),
        _ => pr.open_threads().map(|t| t.id.clone()).collect(),
    }
}

fn toggle_pick(cx: &mut App, id: SessionId, pr: &PrDetails, thread: &str) {
    let mut ids = picked(cx, id, pr);
    if !ids.remove(thread) {
        ids.insert(thread.to_string());
    }
    if !cx.has_global::<Picks>() {
        cx.set_global(Picks::default());
    }
    cx.global_mut::<Picks>().0.insert(id, (true, ids));
}

// ---------------------------------------------------------------------- colors and wording

fn state_color(state: PrState, pal: &tokens::Palette) -> Hsla {
    match state {
        PrState::Open => pal.success,
        PrState::Draft => pal.text_faint,
        PrState::Merged => pal.brand,
        PrState::Closed => pal.danger,
    }
}

fn state_icon(state: PrState) -> &'static str {
    match state {
        PrState::Open => "git-pull-request",
        PrState::Draft => "git-pull-request-draft",
        PrState::Merged => "git-merge",
        PrState::Closed => "git-pull-request-closed",
    }
}

fn checks_color(state: ChecksState, pal: &tokens::Palette) -> Option<Hsla> {
    match state {
        ChecksState::None => None,
        ChecksState::Pending => Some(pal.warning),
        ChecksState::Passing => Some(pal.success),
        ChecksState::Failing => Some(pal.danger),
    }
}

fn check_color(state: CheckState, pal: &tokens::Palette) -> Hsla {
    match state {
        CheckState::Passing => pal.success,
        CheckState::Failing => pal.danger,
        CheckState::Pending => pal.warning,
        CheckState::Skipped => pal.text_faint,
    }
}

fn check_icon(state: CheckState, pal: &tokens::Palette) -> AnyElement {
    let color = check_color(state, pal);
    match state {
        CheckState::Passing => icon("circle-check").size(sz(15.)).text_color(color).into_any_element(),
        CheckState::Failing => icon("circle-x").size(sz(15.)).text_color(color).into_any_element(),
        CheckState::Pending => div().size(sz(15.)).flex().items_center().justify_center().child(pulse_dot("pr-check-pulse", color)).into_any_element(),
        CheckState::Skipped => icon("circle-slash").size(sz(15.)).text_color(color).into_any_element(),
    }
}

pub fn plural(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

// ---------------------------------------------------------------------- header triggers

/// The quiet chip in a chat's header: #number, state and checks. Opens the panel.
pub fn chip(host: HostRef, id: SessionId, pr: &PullRequest, anchor: Anchor, cx: &App) -> AnyElement {
    let pal = tokens::p(cx);
    let tint = checks_color(pr.checks, &pal).filter(|_| pr.state.is_live());
    let tip = if pr.state.is_live() { format!("Pull request #{} · {} · {}", pr.number, pr.state.label().to_lowercase(), pr.checks.label().to_lowercase()) } else { format!("Pull request #{} · {}", pr.number, pr.state.label().to_lowercase()) };
    let trigger = Button::new("pr-chip").ghost().small().tappable().h(sz(20.)).tooltip(tip).child(
        h_flex()
            .gap(sz(5.))
            .items_center()
            .text_size(tokens::note())
            .child(icon(state_icon(pr.state)).size(sz(12.)).text_color(state_color(pr.state, &pal)))
            .child(div().text_color(pal.text_muted).child(format!("#{}", pr.number)))
            .child(div().text_color(pal.text_faint).child(pr.state.label().to_lowercase()))
            .when_some(tint, |d, c| d.child(if pr.checks == ChecksState::Pending { pulse_dot("pr-chip-pulse", c).into_any_element() } else { div().flex_none().size(sz(7.)).rounded_full().bg(c).into_any_element() })),
    );
    popover("pr-chip-popover", trigger, host, id, anchor).into_any_element()
}

/// The tools button for a chat without a pull request: the way to commit, push and open one.
pub fn ship_button(host: HostRef, id: SessionId, anchor: Anchor, cx: &App) -> AnyElement {
    let pal = tokens::p(cx);
    let trigger = Button::new("pr-ship").ghost().small().tappable().h(sz(26.)).min_w(sz(28.)).tooltip("Commit, push and open a pull request").child(icon("git-pull-request").size(sz(14.)).text_color(pal.text_muted));
    popover("pr-ship-popover", trigger, host, id, anchor).into_any_element()
}

fn popover(key: &'static str, trigger: Button, host: HostRef, id: SessionId, anchor: Anchor) -> Popover {
    Popover::new(key)
        .anchor(anchor)
        // Developer hook: screenshots can't click, so MOTHR_DEV_PR=open starts it open.
        .default_open(std::env::var("MOTHR_DEV_PR").is_ok_and(|v| v == "open"))
        .trigger(trigger)
        .content(move |_, _, cx| {
            // A popover is drawn above the dialogs, so it goes before one opens.
            let state = cx.entity();
            let close: Close = Rc::new(move |window, cx| {
                state.update(cx, |state, cx| state.dismiss(window, cx));
                window.refresh();
            });
            div().w(sz(460.)).child(panel(&host, id, true, &close, cx))
        })
}

// ---------------------------------------------------------------------- the panel

/// Puts away what the panel is in, before a dialog opens over it.
pub type Close = Rc<dyn Fn(&mut Window, &mut App)>;

/// A chat's pull request, or the steps to one. `short` keeps its list to a height of its own,
/// for a popover; on a page it takes what it needs.
pub fn panel(host: &HostRef, id: SessionId, short: bool, pop: &Close, cx: &App) -> AnyElement {
    let pal = tokens::p(cx);
    let Some(meta) = host.session(id, cx).map(|s| s.meta.clone()) else { return div().into_any_element() };
    let status = host.pull_request(id, cx).cloned();
    let gh = host.github(cx).clone();
    let ready = gh.status.is_ready();
    let details = status.as_ref().and_then(|s| s.pr.clone());
    let pr = details.clone().or_else(|| meta.pr.as_ref().map(stub));
    let git = status.as_ref().map(|s| s.git.clone());
    let error = status.as_ref().and_then(|s| s.error.clone());

    let refresh = {
        let host = host.clone();
        Button::new("pr-refresh").ghost().small().tappable().icon(icon("refresh-cw")).tooltip("Check GitHub now").on_click(move |_, window, cx| {
            host.dispatch(AppCommand::PrRefresh { id }, window, cx);
        })
    };
    let head = match &pr {
        Some(pr) => {
            let url = pr.url.clone();
            h_flex()
                .px(sz(8.))
                .pb(sz(6.))
                .gap(sz(8.))
                .items_center()
                .child(icon(state_icon(pr.state)).size(sz(15.)).text_color(state_color(pr.state, &pal)))
                .child(div().flex_1().min_w_0().truncate().font_weight(FontWeight::MEDIUM).child(format!("#{} {}", pr.number, pr.title)))
                .child(div().flex_none().text_size(tokens::note()).text_color(state_color(pr.state, &pal)).child(pr.state.label()))
                .child(refresh)
                .child(Button::new("pr-open").ghost().small().tappable().icon(icon("external-link")).tooltip("Open on GitHub").on_click(move |_, _, cx| cx.open_url(&url)))
        }
        None => h_flex()
            .px(sz(8.))
            .pb(sz(6.))
            .gap(sz(8.))
            .items_center()
            .child(icon("git-pull-request").size(sz(15.)).text_color(pal.text_muted))
            .child(div().flex_1().min_w_0().truncate().font_weight(FontWeight::MEDIUM).child("Pull request"))
            .child(refresh),
    };

    let mut body = v_flex().id("pr-panel-body").gap(sz(10.)).when(short, |d| d.max_h(sz(440.)).overflow_y_scroll());
    if let Some(e) = &error {
        body = body.child(note(e.clone(), Some(pal.warning), &pal));
    }
    // What stays in view under the scrolling list: merging, or tidying up after it.
    let mut footer: Option<AnyElement> = None;
    match (&pr, &git) {
        (_, None) if pr.is_none() => body = body.child(note("Reading the checkout…", None, &pal)),
        (Some(pr), _) => {
            body = body.child(pr_sub(pr, &pal));
            let merged_or_closed = !pr.state.is_live();
            if !ready && !merged_or_closed {
                body = body.children(connect_body(host, &gh, &PULL_REQUESTS, &pal));
            } else if !merged_or_closed {
                body = body.child(checks_section(host, id, pr, &pal)).child(threads_section(host, id, pr, cx));
                footer = Some(merge_row(host, pop, id, pr, &pal));
            }
            if merged_or_closed {
                footer = Some(after_row(host, pop, id, &meta, pr, &pal));
            }
            // Local work still goes on: more commits go to the same pull request.
            if let Some(g) = git.as_ref().filter(|_| !merged_or_closed) {
                body = body.child(ship_steps(host, pop, id, g, None, &gh, &pal));
            }
        }
        (None, Some(g)) => body = body.child(ship_steps(host, pop, id, g, Some(&meta), &gh, &pal)),
        (None, None) => {}
    }
    v_flex()
        .w_full()
        .child(head)
        .child(body)
        .when_some(footer, |d, f| d.child(div().mt(sz(6.)).pt(sz(8.)).border_t_1().border_color(pal.border).child(f)))
        .into_any_element()
}

/// The little a chat remembers of its pull request, shown until the hub has read GitHub.
fn stub(p: &PullRequest) -> PrDetails {
    PrDetails {
        number: p.number,
        title: String::new(),
        url: p.url.clone(),
        state: p.state,
        head: p.head.clone(),
        base: p.base.clone(),
        checks: vec![],
        review: ReviewDecision::None,
        threads: vec![],
        mergeable: Mergeable::Unknown,
        merge_methods: vec![],
    }
}

fn note(text: impl Into<SharedString>, tone: Option<Hsla>, pal: &tokens::Palette) -> Div {
    div().px(sz(8.)).py(sz(2.)).text_size(sz(tokens::text::SM)).text_color(tone.unwrap_or(pal.text_muted)).child(text.into())
}

fn section_head(title: impl Into<SharedString>, detail: Option<String>, action: Option<Button>, pal: &tokens::Palette) -> Div {
    h_flex()
        .px(sz(8.))
        .gap(sz(8.))
        .items_center()
        .child(div().text_size(tokens::note()).font_weight(FontWeight::SEMIBOLD).text_color(pal.text_faint).child(title.into()))
        .when_some(detail, |d, t| d.child(div().text_size(tokens::note()).text_color(pal.text_faint).child(t)))
        .child(div().flex_1())
        .children(action)
}

/// Branches, and what the reviewers think.
fn pr_sub(pr: &PrDetails, pal: &tokens::Palette) -> Div {
    let decision = pr.review.label();
    h_flex()
        .px(sz(8.))
        .gap(sz(6.))
        .items_center()
        .text_size(tokens::note())
        .text_color(pal.text_faint)
        .child(icon("git-branch").size(sz(11.)))
        .child(div().min_w_0().truncate().child(pr.head.clone()))
        .child(icon("arrow-right").size(sz(11.)))
        .child(div().min_w_0().truncate().child(pr.base.clone()))
        .when_some(decision, |d, t| {
            let tone = match pr.review {
                ReviewDecision::Approved => pal.success,
                ReviewDecision::ChangesRequested => pal.warning,
                _ => pal.text_muted,
            };
            d.child(div().flex_none().child("·")).child(div().flex_none().text_color(tone).child(t))
        })
        .when(pr.mergeable == Mergeable::Conflicting, |d| d.child(div().flex_none().child("·")).child(div().flex_none().text_color(pal.warning).child("Has conflicts")))
}

fn checks_section(host: &HostRef, id: SessionId, pr: &PrDetails, pal: &tokens::Palette) -> AnyElement {
    let pal = *pal;
    if pr.checks.is_empty() {
        return v_flex().child(section_head("Checks", None, None, &pal)).child(note("No checks reported", None, &pal)).into_any_element();
    }
    let failing = pr.failing().count();
    let running = pr.checks.iter().filter(|c| c.state == CheckState::Pending).count();
    let passed = pr.checks.iter().filter(|c| c.state == CheckState::Passing).count();
    let mut parts = vec![];
    if failing > 0 {
        parts.push(format!("{failing} failing"));
    }
    if running > 0 {
        parts.push(format!("{running} running"));
    }
    if passed > 0 {
        parts.push(format!("{passed} passed"));
    }
    let fix = (failing > 0).then(|| {
        let host = host.clone();
        Button::new("pr-fix").small().tappable().icon(icon("wrench")).label("Fix failing checks").tooltip("Send the agent the failing checks and the end of their logs").on_click(move |_, window, cx| {
            host.dispatch(AppCommand::PrFixChecks { id }, window, cx);
        })
    });
    let mut list = v_flex().gap(sz(1.));
    for (i, c) in pr.checks.iter().enumerate() {
        let url = c.url.clone();
        let label = if c.workflow.is_empty() || c.workflow == c.name { c.name.clone() } else { format!("{} / {}", c.workflow, c.name) };
        list = list.child(
            h_flex()
                .id(SharedString::from(format!("pr-check-{i}")))
                .px(sz(8.))
                .py(sz(4.))
                .gap(sz(10.))
                .items_center()
                .rounded(sz(tokens::radius::MD))
                .when(!url.is_empty(), |d| d.cursor_pointer().hover(move |d| d.bg(pal.surface_hover)).on_click(move |_, _, cx| cx.open_url(&url)))
                .child(div().flex_none().child(check_icon(c.state, &pal)))
                .child(div().flex_1().min_w_0().truncate().child(label))
                .child(div().flex_none().text_size(tokens::note()).text_color(check_color(c.state, &pal)).child(c.state.label())),
        );
    }
    v_flex().gap(sz(2.)).child(section_head("Checks", Some(parts.join(" · ")), fix, &pal)).child(list).into_any_element()
}

fn threads_section(host: &HostRef, id: SessionId, pr: &PrDetails, cx: &App) -> AnyElement {
    let pal = tokens::p(cx);
    if pr.threads.is_empty() {
        return v_flex().child(section_head("Review comments", None, None, &pal)).child(note("No comments yet", None, &pal)).into_any_element();
    }
    let ticked = picked(cx, id, pr);
    let open = pr.open_threads().count();
    let send = {
        let host = host.clone();
        let ids: Vec<String> = pr.threads.iter().filter(|t| ticked.contains(&t.id)).map(|t| t.id.clone()).collect();
        let n = ids.len();
        Button::new("pr-send-comments")
            .small().tappable()
            .icon(icon("message-square-share"))
            .label(if n == 0 { "Send to the agent".to_string() } else { format!("Send {n} to the agent") })
            .disabled(n == 0)
            .tooltip("Send the ticked comments to the agent as a message")
            .on_click(move |_, window, cx| {
                host.dispatch(AppCommand::PrSendComments { id, threads: ids.clone() }, window, cx);
            })
    };
    let mut list = v_flex().gap(sz(1.));
    for t in &pr.threads {
        let first = t.comments.first();
        let url = first.map(|c| c.url.clone()).unwrap_or_default();
        let on = ticked.contains(&t.id);
        let (thread_id, pr_for_toggle) = (t.id.clone(), pr.clone());
        let by = t.comments.iter().map(|c| c.author.clone()).fold(Vec::<String>::new(), |mut a, n| {
            if !a.contains(&n) {
                a.push(n);
            }
            a
        });
        let text = first.map(|c| c.body.trim().to_string()).unwrap_or_default();
        list = list.child(
            h_flex()
                .id(SharedString::from(format!("pr-thread-{}", t.id)))
                .px(sz(8.))
                .py(sz(5.))
                .gap(sz(8.))
                .items_start()
                .rounded(sz(tokens::radius::MD))
                .hover(move |d| d.bg(pal.surface_hover))
                .child(
                    div().flex_none().pt(sz(1.)).child(Checkbox::new(SharedString::from(format!("pr-pick-{}", t.id))).checked(on).on_click(move |_, window, cx| {
                        toggle_pick(cx, id, &pr_for_toggle, &thread_id);
                        window.refresh();
                    })),
                )
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .gap(sz(1.))
                        .child(
                            h_flex()
                                .gap(sz(6.))
                                .items_center()
                                .child(
                                    div()
                                        .id(SharedString::from(format!("pr-place-{}", t.id)))
                                        .min_w_0()
                                        .truncate()
                                        .font_family(tokens::FONT_MONO)
                                        .text_size(tokens::note())
                                        .font_weight(FontWeight::MEDIUM)
                                        .when(!url.is_empty(), |d| {
                                            let url = url.clone();
                                            d.cursor_pointer().hover(move |d| d.text_color(pal.brand)).on_click(move |_, _, cx| cx.open_url(&url))
                                        })
                                        .child(t.place()),
                                )
                                .when(t.resolved, |d| d.child(div().flex_none().text_size(tokens::note()).text_color(pal.success).child("resolved")))
                                .when(t.outdated && !t.resolved, |d| d.child(div().flex_none().text_size(tokens::note()).text_color(pal.text_faint).child("outdated"))),
                        )
                        .child(div().max_h(sz(54.)).overflow_hidden().text_size(sz(tokens::text::SM)).text_color(pal.text_muted).child(text))
                        .child(
                            div()
                                .text_size(tokens::note())
                                .text_color(pal.text_faint)
                                .child(format!("{}{}", by.join(", "), if t.comments.len() > 1 { format!(" · {}", plural(t.comments.len(), "comment", "comments")) } else { String::new() })),
                        )
                ),
        );
    }
    v_flex().gap(sz(2.)).child(section_head("Review comments", Some(format!("{open} open")), Some(send), &pal)).child(list).into_any_element()
}

fn merge_row(host: &HostRef, pop: &Close, id: SessionId, pr: &PrDetails, pal: &tokens::Palette) -> AnyElement {
    let (host, pop) = (host.clone(), pop.clone());
    let pr = pr.clone();
    let blocked = pr.mergeable == Mergeable::Conflicting;
    h_flex()
        .px(sz(8.))
        .pt(sz(2.))
        .gap(sz(8.))
        .items_center()
        .child(
            div()
                .flex_1()
                .min_w_0()
                .text_size(tokens::note())
                .text_color(if blocked { pal.warning } else { pal.text_faint })
                .child(if blocked { "Resolve the conflicts before merging".to_string() } else if pr.state == PrState::Draft { "Still a draft".to_string() } else { String::new() }),
        )
        .child(Button::new("pr-merge").small().tappable().icon(icon("git-merge")).label("Merge…").disabled(blocked || pr.state == PrState::Draft).on_click(move |_, window, cx| {
            pop(window, cx);
            open_merge(host.clone(), id, pr.clone(), window, cx);
        }))
        .into_any_element()
}

/// After a merge (or a close): what can be tidied up.
fn after_row(host: &HostRef, pop: &Close, id: SessionId, meta: &SessionMeta, pr: &PrDetails, pal: &tokens::Palette) -> AnyElement {
    let mut row = h_flex().px(sz(8.)).gap(sz(8.)).items_center().flex_wrap();
    let text = if pr.state == PrState::Merged { format!("Merged into {}.", pr.base) } else { "Closed without merging.".to_string() };
    row = row.child(div().flex_1().min_w_0().text_size(sz(tokens::text::SM)).text_color(pal.text_muted).child(text));
    if pr.state == PrState::Merged {
        if super::worktree::live(meta).is_some() {
            let (host, pop) = (host.clone(), pop.clone());
            row = row.child(Button::new("pr-remove-worktree").small().tappable().icon(icon("folder-x")).label("Remove worktree…").on_click(move |_, window, cx| {
                pop(window, cx);
                super::worktree::ask(host.clone(), id, false, window, cx);
            }));
        } else if meta.worktree.is_none() && !pr.base.is_empty() {
            let host = host.clone();
            row = row.child(Button::new("pr-switch-base").small().tappable().icon(icon("git-branch")).label(format!("Switch to {}", pr.base)).tooltip("Check out the branch it merged into and pull it").on_click(move |_, window, cx| {
                host.dispatch(AppCommand::PrSwitchToBase { id }, window, cx);
            }));
        }
    }
    row.into_any_element()
}

/// The steps from edits to a pull request: commit, branch, push, open.
fn ship_steps(host: &HostRef, pop: &Close, id: SessionId, g: &GitState, meta: Option<&SessionMeta>, gh: &GithubSnapshot, pal: &tokens::Palette) -> AnyElement {
    let pal = *pal;
    let step = |key: &'static str, done: bool, title: String, detail: Option<String>, action: Option<Button>| {
        h_flex()
            .px(sz(8.))
            .py(sz(4.))
            .gap(sz(10.))
            .items_center()
            .child(div().flex_none().child(if done { icon("circle-check").size(sz(15.)).text_color(pal.success) } else { icon("circle").size(sz(15.)).text_color(pal.text_faint) }))
            .child(
                v_flex()
                    .id(key)
                    .flex_1()
                    .min_w_0()
                    .child(div().truncate().child(title))
                    .when_some(detail, |d, t| d.child(div().truncate().text_size(tokens::note()).text_color(pal.text_faint).child(t))),
            )
            .children(action)
    };
    let mut col = v_flex().gap(sz(1.));
    if meta.is_some() {
        col = col.child(section_head("Open a pull request", None, None, &pal));
    } else {
        col = col.child(section_head("More work", None, None, &pal));
    }
    if !g.remote || g.github.is_none() {
        let why = if !g.remote { "This checkout has no origin to push to" } else { "The origin isn't a GitHub repo" };
        // Committing still works.
        col = col.child(note(why, Some(pal.text_muted), &pal));
    }
    let branch = g.branch.clone();
    // Commit.
    let files = g.uncommitted;
    let commit = (files > 0).then(|| {
        let (host, pop) = (host.clone(), pop.clone());
        let branch = branch.clone();
        Button::new("pr-commit").small().tappable().icon(icon("git-commit-horizontal")).label("Commit…").on_click(move |_, window, cx| {
            pop(window, cx);
            open_commit(host.clone(), id, files, branch.clone(), window, cx);
        })
    });
    col = col.child(step("pr-step-commit", files == 0, if files == 0 { "Everything is committed".to_string() } else { plural(files, "file changed", "files changed") }, branch.clone().map(|b| format!("on {b}")), commit));
    // Branch, when the checkout sits on the main branch.
    if g.on_default_branch() {
        let (host, pop) = (host.clone(), pop.clone());
        let suggested = g.suggested_branch.clone();
        let default = g.default_branch.clone().unwrap_or_default();
        col = col.child(step(
            "pr-step-branch",
            false,
            format!("On {default}, the main branch"),
            Some("Start a branch for this work before pushing".into()),
            Some(Button::new("pr-branch").small().tappable().icon(icon("git-branch")).label("Start a branch…").on_click(move |_, window, cx| {
                pop(window, cx);
                open_branch(host.clone(), id, suggested.clone(), window, cx);
            })),
        ));
        return col.into_any_element();
    }
    if !gh.status.is_ready() && let Some(connect) = connect_body(host, gh, &PULL_REQUESTS, &pal) {
        return col.child(connect).into_any_element();
    }
    let can_push = g.remote && g.github.is_some() && g.branch.is_some();
    // Push.
    let push = (can_push && (!g.pushed || g.unpushed > 0)).then(|| {
        let host = host.clone();
        Button::new("pr-push").small().tappable().icon(icon("upload")).label("Push").on_click(move |_, window, cx| {
            host.dispatch(AppCommand::GitPush { id }, window, cx);
        })
    });
    let pushed = g.pushed && g.unpushed == 0;
    col = col.child(step(
        "pr-step-push",
        pushed,
        if pushed {
            "Pushed".to_string()
        } else if g.pushed {
            plural(g.unpushed, "commit not pushed", "commits not pushed")
        } else if g.unpushed > 0 {
            format!("{} to publish", plural(g.unpushed, "commit", "commits"))
        } else {
            "Not pushed yet".to_string()
        },
        branch.clone().filter(|_| !pushed).map(|b| format!("to origin/{b}")),
        push,
    ));
    // Open.
    if let Some(meta) = meta {
        let base = g.base.clone();
        let open = (can_push && pushed).then(|| {
            let (host, pop, title) = (host.clone(), pop.clone(), meta.title.clone());
            Button::new("pr-create").small().tappable().primary().icon(icon("git-pull-request")).label("Create pull request…").on_click(move |_, window, cx| {
                pop(window, cx);
                open_create(host.clone(), id, base.clone().unwrap_or_default(), title.clone(), window, cx);
            })
        });
        col = col.child(step("pr-step-open", false, "No pull request yet".to_string(), g.base.clone().map(|b| format!("into {b}")), open));
    }
    col.into_any_element()
}

// ---------------------------------------------------------------------- the forms

/// A dialog's width: `width`, or what a narrow window has.
pub fn fit(width: f32, window: &Window) -> Pixels {
    sz(width).min(window.viewport_size().width - sz(24.))
}

/// A dialog around a form view; the form brings its own buttons.
pub(crate) fn open_form<V: Render + 'static>(title: &'static str, width: f32, form: Entity<V>, window: &mut Window, cx: &mut App) {
    window.open_dialog(cx, move |dialog, window, _| {
        let form = form.clone();
        dialog.title(title).w(fit(width, window)).content(move |content: DialogContent, _: &mut Window, _: &mut App| content.child(form.clone()))
    });
}

/// Let a form hear from the host while it's open.
pub(crate) fn hear<V: 'static>(host: &HostRef, window: &Window, cx: &mut Context<V>, f: impl Fn(&mut V, &HostEvent, &mut Window, &mut Context<V>) + 'static) -> Subscription {
    let (view, window) = (cx.weak_entity(), window.window_handle());
    host.observe(
        Rc::new(move |ev, cx| {
            let _ = window.update(cx, |_, window, cx| view.update(cx, |v, cx| f(v, ev, window, cx)));
        }),
        cx,
    )
}

pub(crate) fn hint(text: impl Into<SharedString>, tone: Hsla) -> Div {
    div().text_size(sz(tokens::text::SM)).text_color(tone).child(text.into())
}

// ---- commit

/// A changed file in the commit form, with whether it goes in.
struct CommitFile {
    file: GitFile,
    picked: bool,
}

struct CommitForm {
    host: HostRef,
    id: SessionId,
    /// How many files the checkout says changed, until the list itself is read.
    files: usize,
    /// The files that aren't committed; None while they are being read, or when they couldn't be.
    list: Option<Vec<CommitFile>>,
    branch: Option<String>,
    message: Entity<TextareaState>,
    writing: bool,
    error: Option<String>,
    _sub: Subscription,
    _read: Task<()>,
}

impl CommitForm {
    /// The paths to commit, or None for everything (also while the list isn't there).
    fn paths(&self) -> Option<Vec<String>> {
        let list = self.list.as_ref()?;
        if list.iter().all(|f| f.picked) {
            return None;
        }
        // A rename goes in under both of its names.
        Some(list.iter().filter(|f| f.picked).flat_map(|f| f.file.old_path.iter().cloned().chain([f.file.path.clone()])).collect())
    }

    fn picked(&self) -> usize {
        self.list.as_ref().map_or(self.files, |l| l.iter().filter(|f| f.picked).count())
    }
}

pub fn open_commit(host: HostRef, id: SessionId, files: usize, branch: Option<String>, window: &mut Window, cx: &mut App) {
    let form = cx.new(|cx| {
        let message = cx.new(|cx| TextareaState::new(window, cx).auto_grow(4, 12).placeholder("Commit message").autocorrect(true).autocapitalize(Autocapitalize::Sentences));
        let sub = hear(&host, window, cx, move |this: &mut CommitForm, ev, window, cx| {
            if let HostEvent::PrDraft { id, what: PrDraftKind::Commit, title, body, error, .. } = ev
                && *id == this.id
            {
                this.writing = false;
                this.error = error.clone();
                if error.is_none() {
                    let text = if body.is_empty() { title.clone() } else { format!("{title}\n\n{body}") };
                    this.message.update(cx, |m, cx| m.set_value(text, window, cx));
                }
                cx.notify();
            }
        });
        message.update(cx, |m, cx| m.focus(window, cx));
        // The files that a commit would take, all of them ticked.
        let list = host.changes(id, ChangesQuery { uncommitted: true, ..Default::default() }, cx);
        let read = cx.spawn(async move |this, cx| {
            let list = list.await;
            let _ = this.update(cx, |this, cx| {
                if let Ok(c) = list {
                    this.list = Some(c.files.into_iter().map(|file| CommitFile { file, picked: true }).collect());
                    cx.notify();
                }
            });
        });
        CommitForm { host: host.clone(), id, files, list: None, branch, message, writing: false, error: None, _sub: sub, _read: read }
    });
    open_form("Commit", 520., form, window, cx);
}

impl CommitForm {
    /// The files with a checkbox each, and one to take or leave them all.
    fn render_files(&self, list: &[CommitFile], cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let pal = tokens::p(cx);
        let all = list.iter().all(|f| f.picked);
        let mut rows = v_flex().p(sz(4.));
        for (i, f) in list.iter().enumerate() {
            let file = &f.file;
            let name = file.path.rsplit('/').next().unwrap_or(&file.path).to_string();
            let folder = file.path.rsplit_once('/').map(|(d, _)| d.to_string()).unwrap_or_default();
            let (ic, color) = match file.status {
                GitFileStatus::Added => ("file-plus", pal.success),
                GitFileStatus::Deleted => ("file-minus", pal.danger),
                GitFileStatus::Renamed => ("file-symlink", pal.text_muted),
                GitFileStatus::Modified => ("file-pen", pal.text_muted),
            };
            rows = rows.child(
                h_flex()
                    .id(SharedString::from(format!("commit-file-{i}")))
                    .h(sz(28.))
                    .px(sz(8.))
                    .gap(sz(8.))
                    .items_center()
                    .rounded(sz(tokens::radius::SM))
                    .cursor_pointer()
                    .hover(move |d| d.bg(pal.surface_hover))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(f) = this.list.as_mut().and_then(|l| l.get_mut(i)) {
                            f.picked = !f.picked;
                        }
                        cx.notify();
                    }))
                    .child(Checkbox::new(SharedString::from(format!("commit-pick-{i}"))).checked(f.picked))
                    .child(icon(ic).flex_none().size(sz(13.)).text_color(color))
                    .child(div().flex_none().max_w(relative(0.55)).truncate().text_size(sz(tokens::text::SM)).child(name))
                    .child(div().flex_1().min_w_0().truncate().text_size(tokens::note()).text_color(pal.text_faint).child(folder))
                    .child(super::diff::stat_label(DiffStats { added: file.added, removed: file.removed }, &pal)),
            );
        }
        v_flex()
            .w_full()
            .rounded(sz(tokens::radius::MD))
            .border_1()
            .border_color(pal.border)
            .child(
                h_flex()
                    .id("commit-pick-all")
                    .h(sz(30.))
                    .px(sz(12.))
                    .gap(sz(8.))
                    .items_center()
                    .cursor_pointer()
                    .border_b_1()
                    .border_color(pal.border)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(l) = this.list.as_mut() {
                            l.iter_mut().for_each(|f| f.picked = !all);
                        }
                        cx.notify();
                    }))
                    .child(Checkbox::new("commit-pick-everything").checked(all))
                    .child(div().text_size(sz(tokens::text::SM)).text_color(pal.text_muted).child("All files")),
            )
            .child(div().id("commit-files").max_h(sz(220.)).overflow_y_scroll().child(rows))
    }
}

impl Render for CommitForm {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let pal = tokens::p(cx);
        let id = self.id;
        let picked = self.picked();
        let nothing = picked == 0;
        let empty = self.message.read(cx).value().trim().is_empty() || nothing;
        let total = self.list.as_ref().map_or(self.files, Vec::len);
        let on = self.branch.as_ref().map(|b| format!(" on {b}")).unwrap_or_default();
        let summary = if picked == total { format!("{} will be committed{on}.", plural(picked, "changed file", "changed files")) } else { format!("{picked} of {total} files will be committed{on}.") };
        v_flex()
            .w_full()
            .gap(sz(10.))
            .child(hint(summary, pal.text_muted))
            .when_some(self.list.as_ref().filter(|l| l.len() > 1), |d, list| d.child(self.render_files(list, cx)))
            .child(div().w_full().p(sz(8.)).rounded(sz(tokens::radius::MD)).border_1().border_color(pal.border).bg(pal.surface).child(Textarea::new(&self.message).appearance(false).tappable()))
            .when_some(self.error.clone(), |d, e| d.child(hint(e, pal.warning)))
            .child(
                h_flex()
                    .gap(sz(8.))
                    .items_center()
                    .child(
                        Button::new("commit-write")
                            .small().tappable()
                            .icon(icon("wand-sparkles"))
                            .label("Write message")
                            .loading(self.writing)
                            .tooltip("Have a small model describe the changes")
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.writing = true;
                                this.error = None;
                                this.host.dispatch(AppCommand::PrDraft { id, what: PrDraftKind::Commit, generate: true }, window, cx);
                                cx.notify();
                            })),
                    )
                    .child(div().flex_1())
                    .child(Button::new("commit-cancel").ghost().label("Cancel").on_click(|_, window, cx| window.close_dialog(cx)))
                    .child(Button::new("commit-go").primary().tappable().label("Commit").disabled(empty).on_click(cx.listener(move |this, _, window, cx| {
                        let message = this.message.read(cx).value().to_string();
                        window.close_dialog(cx);
                        let paths = this.paths();
                        this.host.dispatch(AppCommand::GitCommit { id, message, paths }, window, cx);
                    }))),
            )
    }
}

// ---- branch

struct BranchForm {
    host: HostRef,
    id: SessionId,
    name: Entity<InputState>,
}

pub fn open_branch(host: HostRef, id: SessionId, suggested: String, window: &mut Window, cx: &mut App) {
    let form = cx.new(|cx| {
        let name = cx.new(|cx| InputState::new(window, cx).placeholder("Branch name").default_value(suggested));
        name.update(cx, |n, cx| n.focus(window, cx));
        BranchForm { host, id, name }
    });
    open_form("Start a branch", 460., form, window, cx);
}

impl Render for BranchForm {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let pal = tokens::p(cx);
        let id = self.id;
        let empty = self.name.read(cx).value().trim().is_empty();
        v_flex()
            .w_full()
            .gap(sz(10.))
            .child(hint("This checkout is on the main branch. The branch starts here and keeps your changes; the pull request comes from it.", pal.text_muted))
            .child(Input::new(&self.name).tappable())
            .child(
                h_flex()
                    .gap(sz(8.))
                    .justify_end()
                    .child(Button::new("branch-cancel").ghost().label("Cancel").on_click(|_, window, cx| window.close_dialog(cx)))
                    .child(Button::new("branch-go").primary().tappable().label("Start branch").disabled(empty).on_click(cx.listener(move |this, _, window, cx| {
                        let name = this.name.read(cx).value().trim().to_string();
                        window.close_dialog(cx);
                        this.host.dispatch(AppCommand::GitStartBranch { id, name }, window, cx);
                    }))),
            )
    }
}

// ---- create

struct CreateForm {
    host: HostRef,
    id: SessionId,
    title: Entity<InputState>,
    body: Entity<TextareaState>,
    base: Entity<InputState>,
    draft: bool,
    writing: bool,
    error: Option<String>,
    _sub: Subscription,
}

pub fn open_create(host: HostRef, id: SessionId, base: String, fallback_title: String, window: &mut Window, cx: &mut App) {
    let form = cx.new(|cx| {
        let title = cx.new(|cx| InputState::new(window, cx).placeholder("Title").autocorrect(true).autocapitalize(Autocapitalize::Sentences).default_value(fallback_title));
        let body = cx.new(|cx| TextareaState::new(window, cx).auto_grow(6, 14).placeholder("Description").autocorrect(true).autocapitalize(Autocapitalize::Sentences));
        let base = cx.new(|cx| InputState::new(window, cx).placeholder("Base branch").default_value(base));
        let sub = hear(&host, window, cx, move |this: &mut CreateForm, ev, window, cx| {
            if let HostEvent::PrDraft { id, what: PrDraftKind::PullRequest, title, body, generated, error } = ev
                && *id == this.id
            {
                let asked = this.writing;
                this.writing = false;
                this.error = error.clone();
                // What the hub fills in on its own never replaces what was typed; a requested draft does.
                let blank = this.title.read(cx).value().trim().is_empty() || this.body.read(cx).value().trim().is_empty();
                if (asked || blank) && !title.is_empty() && (*generated || asked || blank) {
                    this.title.update(cx, |t, cx| t.set_value(title.clone(), window, cx));
                    this.body.update(cx, |b, cx| b.set_value(body.clone(), window, cx));
                }
                cx.notify();
            }
        });
        // The repo's template and the commits fill in the fields at once.
        host.dispatch(AppCommand::PrDraft { id, what: PrDraftKind::PullRequest, generate: false }, window, cx);
        title.update(cx, |t, cx| t.focus(window, cx));
        CreateForm { host: host.clone(), id, title, body, base, draft: false, writing: false, error: None, _sub: sub }
    });
    open_form("Create pull request", 600., form, window, cx);
}

impl Render for CreateForm {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let pal = tokens::p(cx);
        let id = self.id;
        let empty = self.title.read(cx).value().trim().is_empty() || self.base.read(cx).value().trim().is_empty();
        let draft = self.draft;
        let field = |label: &'static str, el: AnyElement| v_flex().gap(sz(4.)).child(div().text_size(tokens::note()).text_color(pal.text_faint).child(label)).child(el);
        v_flex()
            .w_full()
            .gap(sz(10.))
            .child(field("Title", Input::new(&self.title).tappable().into_any_element()))
            .child(field(
                "Description",
                div().w_full().p(sz(8.)).rounded(sz(tokens::radius::MD)).border_1().border_color(pal.border).bg(pal.surface).child(Textarea::new(&self.body).appearance(false).tappable()).into_any_element(),
            ))
            .child(field("Merge into", div().w(sz(220.)).child(Input::new(&self.base).tappable()).into_any_element()))
            .when_some(self.error.clone(), |d, e| d.child(hint(e, pal.warning)))
            .child(
                h_flex()
                    .gap(sz(8.))
                    .items_center()
                    .child(
                        Button::new("pr-write")
                            .small().tappable()
                            .icon(icon("wand-sparkles"))
                            .label("Write title and description")
                            .loading(self.writing)
                            .tooltip("Have a small model describe the commits and changes")
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.writing = true;
                                this.error = None;
                                this.host.dispatch(AppCommand::PrDraft { id, what: PrDraftKind::PullRequest, generate: true }, window, cx);
                                cx.notify();
                            })),
                    )
                    .child(div().flex_1())
                    .child(
                        h_flex()
                            .gap(sz(8.))
                            .items_center()
                            .text_color(pal.text_muted)
                            .child(Switch::new("pr-draft").checked(draft).on_change(cx.listener(|this, v: &bool, _, cx| {
                                this.draft = *v;
                                cx.notify();
                            })))
                            .child("Draft"),
                    )
                    .child(Button::new("pr-cancel").ghost().label("Cancel").on_click(|_, window, cx| window.close_dialog(cx)))
                    .child(Button::new("pr-go").primary().tappable().label("Create").disabled(empty).on_click(cx.listener(move |this, _, window, cx| {
                        let command = AppCommand::PrCreate {
                            id,
                            title: this.title.read(cx).value().trim().to_string(),
                            body: this.body.read(cx).value().to_string(),
                            base: Some(this.base.read(cx).value().trim().to_string()),
                            draft: this.draft,
                        };
                        window.close_dialog(cx);
                        this.host.dispatch(command, window, cx);
                    }))),
            )
    }
}

// ---- merge

struct MergeForm {
    host: HostRef,
    id: SessionId,
    pr: PrDetails,
    methods: Vec<MergeMethod>,
    method: MergeMethod,
}

/// Ask how to merge, then merge. Offers only what the repo allows.
pub fn open_merge(host: HostRef, id: SessionId, pr: PrDetails, window: &mut Window, cx: &mut App) {
    let methods = if pr.merge_methods.is_empty() { MergeMethod::ALL.to_vec() } else { pr.merge_methods.clone() };
    let method = methods[0];
    let form = cx.new(|_| MergeForm { host, id, pr, methods, method });
    open_form("Merge pull request", 480., form, window, cx);
}

impl Render for MergeForm {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let pal = tokens::p(cx);
        let (id, method) = (self.id, self.method);
        let checks = self.pr.checks_state();
        let warn = match (checks, self.pr.review) {
            (ChecksState::Failing, _) => Some("Some checks are failing."),
            (ChecksState::Pending, _) => Some("Checks are still running."),
            (_, ReviewDecision::ChangesRequested) => Some("Changes were requested in a review."),
            (_, ReviewDecision::ReviewRequired) => Some("A review is still required."),
            _ => None,
        };
        let mut options = segment_track(&pal);
        for m in self.methods.clone() {
            options = options.child(segment(SharedString::from(format!("merge-{m:?}")), m.label(), m == method, &pal).on_click(cx.listener(move |this, _, _, cx| {
                this.method = m;
                cx.notify();
            })));
        }
        v_flex()
            .w_full()
            .gap(sz(10.))
            .child(hint(format!("Merge #{} into {} on GitHub. Mothr can't undo it.", self.pr.number, self.pr.base), pal.text_muted))
            .child(h_flex().child(options))
            .when_some(warn, |d, w| d.child(h_flex().gap(sz(8.)).items_center().text_color(pal.warning).child(icon("triangle-alert").size(sz(15.))).child(div().text_size(sz(tokens::text::SM)).child(w))))
            .child(
                h_flex()
                    .gap(sz(8.))
                    .justify_end()
                    .child(Button::new("merge-cancel").ghost().label("Cancel").on_click(|_, window, cx| window.close_dialog(cx)))
                    .child(Button::new("merge-go").primary().tappable().label("Merge").on_click(cx.listener(move |this, _, window, cx| {
                        window.close_dialog(cx);
                        this.host.dispatch(AppCommand::PrMerge { id, method }, window, cx);
                    }))),
            )
    }
}

/// Developer hook (`MOTHR_OPEN=pr:<form>`): open a form for screenshots.
pub fn dev_form(form: &str, host: HostRef, id: SessionId, window: &mut Window, cx: &mut App) {
    let Some(meta) = host.session(id, cx).map(|s| s.meta.clone()) else { return };
    match form {
        "commit" => open_commit(host, id, 3, Some("mothr/fix-login-redirect".into()), window, cx),
        "branch" => open_branch(host, id, "mothr/tidy-the-notes".into(), window, cx),
        "create" => open_create(host, id, "main".into(), meta.title, window, cx),
        "merge" => {
            let pr = PrDetails {
                number: 12,
                title: meta.title,
                url: String::new(),
                state: PrState::Open,
                head: "mothr/fix-login-redirect".into(),
                base: "main".into(),
                checks: vec![PrCheck { name: "test".into(), state: CheckState::Failing, workflow: "CI".into(), url: String::new() }],
                review: ReviewDecision::Approved,
                threads: vec![],
                mergeable: Mergeable::Clean,
                merge_methods: vec![MergeMethod::Squash, MergeMethod::Merge],
            };
            open_merge(host, id, pr, window, cx)
        }
        _ => {}
    }
}
