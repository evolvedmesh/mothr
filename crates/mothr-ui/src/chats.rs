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

/// What a chat is up to when that is worth saying before where it is from, and how loudly.
fn doing(m: &SessionMeta, subs: Subagents, pal: &tokens::Palette) -> Option<(SharedString, Hsla)> {
    let plural = |n: usize| if n == 1 { "" } else { "s" };
    if subs.waiting > 0 {
        Some((format!("{} subagent{} waiting for you", subs.waiting, plural(subs.waiting)).into(), pal.warning))
    } else if m.status == SessionStatus::NeedsInput {
        Some(("Waiting for you".into(), pal.warning))
    } else if subs.running > 0 {
        Some((format!("Orchestrating {} subagent{}", subs.running, plural(subs.running)).into(), pal.brand))
    } else if m.worktree.as_ref().is_some_and(|w| w.creating) {
        Some(("Creating worktree…".into(), pal.brand))
    } else if matches!(m.status, SessionStatus::Working | SessionStatus::Starting) {
        Some(("Working…".into(), pal.brand))
    } else if matches!(m.status, SessionStatus::Error(_)) {
        Some((m.status.label().to_string().into(), pal.danger))
    } else {
        None
    }
}

/// Part of a circle's outline, in degrees clockwise from the top.
fn arc(color: Hsla, from: f32, sweep: f32, dashed: bool) -> impl IntoElement {
    canvas(
        |_, _, _| (),
        move |b, _, window, _| {
            let width = sz(1.5);
            let r = (b.size.width.min(b.size.height) - width) / 2.;
            let at = |deg: f32| {
                let a = (deg - 90.).to_radians();
                point(b.center().x + r * a.cos(), b.center().y + r * a.sin())
            };
            let mut path = PathBuilder::stroke(width);
            if dashed {
                path = path.dash_array(&[sz(2.5), sz(3.)]);
            }
            path.move_to(at(from));
            // An arc from a point to itself is nothing: a circle takes two.
            let steps = if sweep > 180. { 2 } else { 1 };
            for i in 1..=steps {
                path.arc_to(point(r, r), px(0.), false, true, at(from + sweep * i as f32 / steps as f32));
            }
            if let Ok(path) = path.build() {
                window.paint_path(path, color);
            }
        },
    )
    .size_full()
}

/// What surrounds an agent's logo.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Ring {
    None,
    /// An arc on its way round: the agent is at work.
    Working,
    /// A breathing circle: it waits for the user.
    Waiting,
    Failed,
    /// Dashed: nothing was sent yet.
    Draft,
}

/// The agent's bare logo, wearing its chat's state as a ring.
fn mark(id: String, agent: Option<AgentKind>, ring: Ring, asleep: bool, size: f32, pal: &tokens::Palette) -> Div {
    let touch = tokens::touch();
    let logo = sz(size * if ring == Ring::None && !touch { 0.66 } else { 0.5 });
    let layer = || div().absolute().inset_0();
    let id = ElementId::Name(format!("mark-{id}").into());
    div()
        .flex_none()
        .relative()
        .size(sz(size))
        .flex()
        .items_center()
        .justify_center()
        // Rows far apart line up better on a phone when every logo stands on a disc.
        .when_some(agent.filter(|_| touch), |d, a| d.rounded_full().bg(agent_color(a).opacity(if pal.dark { 0.14 } else { 0.1 })))
        .map(|d| match ring {
            Ring::None => d,
            Ring::Working => {
                let brand = pal.brand;
                d.child(layer().child(arc(brand.opacity(0.18), 0., 360., false))).child(layer().with_animation(
                    id,
                    Animation::new(std::time::Duration::from_millis(1400)).repeat(),
                    move |d, t| d.child(arc(brand, t * 360., 100., false)),
                ))
            }
            Ring::Waiting => d.child(layer().child(arc(pal.warning, 0., 360., false)).with_animation(
                id,
                Animation::new(std::time::Duration::from_millis(1800)).repeat().with_easing(pulsating_between(0.35, 1.0)),
                |d, t| d.opacity(t),
            )),
            Ring::Failed => d.child(layer().child(arc(pal.danger, 0., 360., false))),
            Ring::Draft => d.child(layer().child(arc(pal.text_faint.opacity(0.7), 0., 360., true))),
        })
        .child(match agent {
            Some(a) => agent_logo(a).size(logo).text_color(agent_color(a).opacity(if asleep { 0.55 } else { 1. })),
            None => icon("square-pen").size(logo).text_color(pal.text_faint),
        })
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

/// Who draws what is behind a row.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Backing {
    /// The row itself: a quiet fill under the pointer.
    Own,
    /// The list, which has one tab for all its rows. `active`: the row is the one on screen.
    List { active: bool },
}

/// The shape every row of a chat list shares: a mark, then a title over a quieter line.
fn frame(id: String, backing: Backing, mark: Div, title: Div, beside_title: Option<AnyElement>, under: Div, pal: &tokens::Palette) -> Stateful<Div> {
    let touch = tokens::touch();
    let hover = pal.surface_hover.opacity(0.6);
    h_flex()
        .id(ElementId::Name(id.into()))
        .relative()
        .mx_2()
        .pl(sz(8.))
        .pr(sz(10.))
        .py(sz(if touch { 10. } else { 6. }))
        .gap(sz(if touch { 12. } else { 9. }))
        .rounded(sz(tokens::radius::LG))
        .cursor_pointer()
        .items_center()
        .when(backing == Backing::Own, |d| d.hover(|d| d.bg(hover)))
        .when(touch, |d| d.active(|d| d.bg(pal.surface_hover)))
        .child(mark)
        .child(
            v_flex()
                .flex_1()
                .min_w_0()
                .gap(sz(if touch { 2. } else { 1. }))
                .child(
                    h_flex()
                        .min_w_0()
                        .gap(sz(6.))
                        .items_center()
                        .line_height(sz(if touch { 22. } else { 19. }))
                        .text_size(sz(if touch { tokens::text::READ } else { tokens::text::BASE }))
                        .child(title.flex_1().min_w_0().truncate())
                        .children(beside_title),
                )
                .child(
                    under
                        .flex()
                        .min_w_0()
                        .gap(sz(4.))
                        .items_center()
                        .line_height(sz(if touch { 18. } else { 16. }))
                        .text_size(sz(if touch { tokens::text::SM } else { tokens::text::XS }))
                        .text_color(pal.text_faint),
                ),
        )
}

fn mark_size() -> f32 {
    if tokens::touch() { 42. } else { 28. }
}

/// A chat's row.
pub fn row(m: &SessionMeta, subs: Subagents, backing: Backing, cx: &App) -> Stateful<Div> {
    let pal = tokens::p(cx);
    let active = backing == Backing::List { active: true };
    let says = doing(m, subs, &pal);
    let ring = match m.status {
        _ if subs.waiting > 0 => Ring::Waiting,
        SessionStatus::NeedsInput => Ring::Waiting,
        SessionStatus::Working | SessionStatus::Starting => Ring::Working,
        _ if subs.running > 0 => Ring::Working,
        SessionStatus::Error(_) => Ring::Failed,
        SessionStatus::Idle | SessionStatus::Ended => Ring::None,
    };
    let asleep = m.status == SessionStatus::Ended && !active;
    let unread = m.unread && !active;
    let title = div()
        .text_color(if active || unread || tokens::touch() { pal.text } else { pal.text.opacity(0.82) })
        .when(active || unread || tokens::touch(), |d| d.font_weight(if unread && tokens::touch() { FontWeight::SEMIBOLD } else { FontWeight::MEDIUM }))
        .child(SharedString::from(m.title.clone()));
    let when = h_flex()
        .flex_none()
        .gap(sz(5.))
        .items_center()
        .text_size(sz(if tokens::touch() { tokens::text::SM } else { tokens::text::XS }))
        .text_color(if unread { pal.text_muted } else { pal.text_faint })
        .when(m.pinned, |d| d.child(icon("pin").size(sz(10.)).text_color(pal.text_faint)))
        .when(unread, |d| d.child(div().flex_none().size(sz(if tokens::touch() { 8. } else { 6. })).rounded_full().bg(pal.brand)))
        .child(relative_time(m.updated_at));
    // A chat in its own worktree says which branch, unless there is something louder to say.
    let branch = worktree::live(m).filter(|_| says.is_none()).map(|w| worktree::short_branch(&w.branch).to_string());
    let under = div()
        .when_some(says, |d, (says, color)| d.child(div().flex_none().text_color(color).child(says)).child(div().flex_none().child("·")))
        .child(div().min_w_0().truncate().child(m.projects_label()))
        .when_some(branch, |d, b| {
            d.child(div().flex_none().child("·")).child(icon("git-fork").size(sz(10.)).flex_none()).child(div().flex_1().min_w_0().truncate().child(b))
        });
    frame(format!("row-{}", m.id), backing, mark(m.id.to_string(), Some(m.agent), ring, asleep, mark_size(), &pal), title, Some(when.into_any_element()), under, &pal)
        .when(subs.total > 0, |d| d.child(orchestrator_badge(m.id, subs, &pal)))
}

/// An unsent new chat's row.
pub fn draft(id: DraftId, agent: Option<AgentKind>, preview: impl Into<SharedString>, place: &str, backing: Backing, cx: &App) -> Stateful<Div> {
    let pal = tokens::p(cx);
    let active = backing == Backing::List { active: true };
    let title = div()
        .text_color(if active { pal.text } else { pal.text.opacity(0.82) })
        .when(active, |d| d.font_weight(FontWeight::MEDIUM))
        .child(preview.into());
    let says = if place.is_empty() { "Draft".to_string() } else { format!("Draft · {place}") };
    frame(format!("draft-{id}"), backing, mark(format!("draft-{id}"), agent, Ring::Draft, false, mark_size(), &pal), title, None, div().child(div().min_w_0().truncate().child(says)), &pal)
}
