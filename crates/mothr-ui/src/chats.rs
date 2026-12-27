//! A chat in a list: who runs it, what it is doing, and where. The list around it adds what a
//! click, a drag or a menu does.

use super::kit::*;
use super::tokens::{self, sz};
use super::worktree;
use gpui_kit::component::{h_flex, tooltip::Tooltip, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use mothr_core::*;

/// How many of a chat's subagents run, how many it has, and how many wait for the user.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Subagents {
    pub running: usize,
    pub total: usize,
    pub waiting: usize,
}

/// What a row's second line says, and how loudly.
fn doing(m: &SessionMeta, subs: Subagents, pal: &tokens::Palette) -> (SharedString, Hsla) {
    let waiting = |n: usize| format!("{n} subagent{} waiting for you", if n == 1 { "" } else { "s" });
    if subs.waiting > 0 {
        (waiting(subs.waiting).into(), pal.warning)
    } else if m.status == SessionStatus::NeedsInput {
        ("Waiting for you".into(), pal.warning)
    } else if subs.running > 0 {
        (format!("Orchestrating {} subagent{}", subs.running, if subs.running == 1 { "" } else { "s" }).into(), pal.brand)
    } else if m.worktree.as_ref().is_some_and(|w| w.creating) {
        ("Creating worktree…".into(), pal.brand)
    } else if matches!(m.status, SessionStatus::Working | SessionStatus::Starting) {
        ("Working…".into(), pal.brand)
    } else {
        (format!("{} · {}", m.projects_label(), relative_time(m.updated_at)).into(), pal.text_faint)
    }
}

/// The agent's avatar with the chat's status on its corner, over a list in `ground`.
pub fn avatar(m: &SessionMeta, size: f32, ground: Hsla, cx: &App) -> Div {
    div().flex_none().relative().child(agent_avatar(m.agent, size)).child(
        div()
            .absolute()
            .bottom(sz(-2.))
            .right(sz(-2.))
            .p(sz(2.))
            .rounded_full()
            .bg(ground)
            .child(status_dot(ElementId::Name(format!("dot-{}", m.id).into()), &m.status, cx)),
    )
}

/// How many subagents run, of how many.
pub fn orchestrator_badge(id: SessionId, subs: Subagents, pal: &tokens::Palette) -> Stateful<Div> {
    let Subagents { running, total, .. } = subs;
    h_flex()
        .id(ElementId::Name(format!("orch-{id}").into()))
        .flex_none()
        .gap(sz(4.))
        .px(sz(6.))
        .h(sz(20.))
        .items_center()
        .rounded_full()
        .bg(if running > 0 { pal.brand_soft } else { pal.surface_hover })
        .text_size(sz(tokens::text::XS))
        .text_color(if running > 0 { pal.brand } else { pal.text_faint })
        .tooltip(move |window, cx| Tooltip::new(format!("Orchestrator · {running} of {total} subagents running")).build(window, cx))
        .child(icon("network").size(sz(11.)))
        .child(if running > 0 { format!("{running}/{total}") } else { total.to_string() })
}

/// A chat's row. `active` is the chat on screen beside the list.
pub fn row(m: &SessionMeta, subs: Subagents, active: bool, cx: &App) -> Stateful<Div> {
    let pal = tokens::p(cx);
    let touch = tokens::touch();
    let (says, color) = doing(m, subs, &pal);
    let quiet = color == pal.text_faint;
    // A chat in its own worktree says which branch, quietly, before where it is from.
    let branch = worktree::live(m).filter(|_| quiet).map(|w| worktree::short_branch(&w.branch).to_string());
    h_flex()
        .id(ElementId::Name(format!("row-{}", m.id).into()))
        .relative()
        .mx_2()
        .pl(sz(10.))
        .pr_2()
        .py(sz(if touch { 9. } else { 7. }))
        .gap(sz(if touch { 12. } else { 10. }))
        .rounded(sz(tokens::radius::MD))
        .cursor_pointer()
        .items_center()
        .when(active, |d| d.bg(pal.surface_hover))
        .when(!active, |d| d.hover(|d| d.bg(pal.surface_hover.opacity(0.6))))
        .when(active, |d| d.child(div().absolute().left(sz(0.)).top(sz(9.)).bottom(sz(9.)).w(sz(2.5)).rounded_full().bg(pal.brand)))
        .child(avatar(m, if touch { 36. } else { 26. }, pal.chrome, cx))
        .child(
            v_flex()
                .flex_1()
                .min_w_0()
                .gap(sz(1.))
                .child(
                    div()
                        .text_size(sz(if touch { tokens::text::READ } else { tokens::text::BASE }))
                        .truncate()
                        .text_color(if active || m.unread { pal.text } else { pal.text.opacity(0.88) })
                        .when(m.unread || active, |d| d.font_weight(FontWeight::MEDIUM))
                        .child(SharedString::from(m.title.clone())),
                )
                .child(
                    h_flex()
                        .min_w_0()
                        .gap(sz(4.))
                        .items_center()
                        .text_size(sz(if touch { tokens::text::SM } else { tokens::text::XS }))
                        .text_color(color)
                        .when_some(branch, |d, b| d.child(icon("git-fork").size(sz(10.)).flex_none()).child(div().max_w(sz(96.)).flex_none().truncate().child(b)).child(div().flex_none().child("·")))
                        .child(div().min_w_0().truncate().child(says)),
                ),
        )
        .when(subs.total > 0, |d| d.child(orchestrator_badge(m.id, subs, &pal)))
        .when(m.unread && !active, |d| d.child(div().flex_none().size(sz(if touch { 8. } else { 6. })).rounded_full().bg(pal.brand)))
        .when(m.pinned, |d| d.child(icon("pin").size(sz(11.)).text_color(pal.text_faint)))
}
