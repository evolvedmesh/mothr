//! The subagent map: an orchestrator chat and the agents it started, as a node graph on a
//! draggable canvas. Running agents come first, finished ones are folded to a title until you
//! open them.

use super::kit::*;
use super::tokens::{self, sz};
use crate::store::Store;
use gpui_kit::component::{
    Sizable as _,
    button::{Button, ButtonVariants as _},
    h_flex, v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use mothr_core::*;
use std::collections::HashSet;

pub enum AgentMapEvent {
    /// Open this chat.
    Open(SessionId),
    /// Back to the transcript.
    Close,
}

impl EventEmitter<AgentMapEvent> for AgentMap {}

const ROOT_W: f32 = 280.;
const ROOT_H: f32 = 104.;
const CARD_W: f32 = 340.;
const CARD_H: f32 = 266.;
/// A finished agent, folded.
const FOLDED_H: f32 = 58.;
const GAP_X: f32 = 110.;
const GAP_Y: f32 = 16.;
const DOT_STEP: f32 = 28.;

/// Where an agent sits in the order: waiting on you, running, then finished.
fn rank(s: &SessionStatus) -> u8 {
    match s {
        SessionStatus::NeedsInput => 0,
        s if s.is_live() => 1,
        _ => 2,
    }
}

pub struct AgentMap {
    store: Entity<Store>,
    /// The orchestrator chat.
    root: SessionId,
    /// Where the canvas is moved to.
    pan: Point<Pixels>,
    /// The last mouse position while the canvas is being dragged.
    drag: Option<Point<Pixels>>,
    /// Finished agents shown in full.
    unfolded: HashSet<SessionId>,
    centered: bool,
    _sub: Subscription,
}

impl AgentMap {
    pub fn new(store: Entity<Store>, root: SessionId, cx: &mut Context<Self>) -> Self {
        let sub = cx.observe(&store, |_, _, cx| cx.notify());
        Self { store, root, pan: point(sz(48.), sz(40.)), drag: None, unfolded: HashSet::new(), centered: false, _sub: sub }
    }

    fn reset(&mut self, cx: &mut Context<Self>) {
        self.centered = false;
        cx.notify();
    }

    /// The agents in the order they're drawn.
    fn agents(&self, cx: &App) -> Vec<SessionState> {
        let mut kids: Vec<SessionState> = self.store.read(cx).children(self.root).into_iter().cloned().collect();
        // Stable: within a rank, the newest first.
        kids.reverse();
        kids.sort_by_key(|k| rank(&k.meta.status));
        kids
    }

    fn folded(&self, k: &SessionState) -> bool {
        rank(&k.meta.status) == 2 && !self.unfolded.contains(&k.meta.id)
    }
}

/// The last thing the agent said, or the step it is on.
fn latest(s: &SessionState) -> Option<String> {
    s.entries
        .iter()
        .rev()
        .find_map(|e| match e {
            Entry::Assistant { text, .. } if !text.trim().is_empty() => Some(text.trim().to_string()),
            _ => None,
        })
        .or_else(|| s.meta.subagent.as_ref().and_then(|i| i.last_tool.clone()).map(|t| format!("Running {t}")))
}

/// What a waiting agent is asking for.
fn waiting_for(s: &SessionState) -> String {
    s.entries
        .iter()
        .rev()
        .find_map(|e| match e {
            Entry::Permission(p) if p.resolved.is_none() => Some(format!("Approve: {}", p.title)),
            Entry::Question(q) if q.answers.is_none() => Some(format!("Answer: {}", q.questions.first().map(|q| q.question.as_str()).unwrap_or("a question"))),
            _ => None,
        })
        .unwrap_or_else(|| "Waiting for input".into())
}

impl Render for AgentMap {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let pal = tokens::p(cx);
        let kids = self.agents(cx);
        let root = self.store.read(cx).session(self.root).map(|s| s.meta.clone());
        let Some(root) = root else { return div().size_full().into_any_element() };
        let (running, needs) = (kids.iter().filter(|k| k.meta.status.is_live()).count(), kids.iter().filter(|k| k.meta.status == SessionStatus::NeedsInput).count());

        // Layout, in canvas units: the leader on the left, centered on the column of agents.
        let heights: Vec<f32> = kids.iter().map(|k| if self.folded(k) { FOLDED_H } else { CARD_H }).collect();
        let total_h = heights.iter().sum::<f32>() + GAP_Y * kids.len().saturating_sub(1) as f32;
        let root_y = ((total_h - ROOT_H) / 2.).max(0.);
        let col_x = ROOT_W + GAP_X;
        let mut y = if total_h < ROOT_H { (ROOT_H - total_h) / 2. } else { 0. };
        let mut placed: Vec<(f32, f32)> = vec![]; // (top, height)
        for h in &heights {
            placed.push((y, *h));
            y += h + GAP_Y;
        }
        let (content_w, content_h) = (col_x + CARD_W, total_h.max(ROOT_H));

        let edges: Vec<(Point<Pixels>, Point<Pixels>, Hsla)> = kids
            .iter()
            .zip(&placed)
            .map(|(k, (top, h))| {
                let color = match rank(&k.meta.status) {
                    0 => pal.warning,
                    1 => pal.brand,
                    _ => pal.border_strong,
                };
                (point(sz(ROOT_W), sz(root_y + ROOT_H / 2.)), point(sz(col_x), sz(top + h / 2.)), color)
            })
            .collect();

        let pan = self.pan;
        let dots = pal.border;
        let canvas_layer = canvas(
            |_, _, _| (),
            move |bounds, _, window, _| {
                // A dot grid that moves with the canvas.
                let step = sz(DOT_STEP);
                let ox = pan.x % step;
                let oy = pan.y % step;
                let mut yy = bounds.origin.y + if oy < px(0.) { oy + step } else { oy };
                while yy < bounds.origin.y + bounds.size.height {
                    let mut xx = bounds.origin.x + if ox < px(0.) { ox + step } else { ox };
                    while xx < bounds.origin.x + bounds.size.width {
                        window.paint_quad(fill(Bounds::new(point(xx, yy), size(px(1.5), px(1.5))), dots));
                        xx += step;
                    }
                    yy += step;
                }
                // Edges: a curve from the leader to each agent, with a dot where it lands.
                for (from, to, color) in &edges {
                    let (a, b) = (bounds.origin + pan + *from, bounds.origin + pan + *to);
                    let dx = (b.x - a.x) * 0.5;
                    let mut path = PathBuilder::stroke(px(2.));
                    path.move_to(a);
                    path.cubic_bezier_to(b, point(a.x + dx, a.y), point(b.x - dx, b.y));
                    if let Ok(path) = path.build() {
                        window.paint_path(path, color.opacity(0.75));
                    }
                    window.paint_quad(fill(Bounds::new(point(b.x - px(3.), b.y - px(3.)), size(px(6.), px(6.))), *color).corner_radii(px(3.)));
                    window.paint_quad(fill(Bounds::new(point(a.x - px(3.), a.y - px(3.)), size(px(6.), px(6.))), *color).corner_radii(px(3.)));
                }
            },
        )
        .absolute()
        .size_full();

        let mut nodes = div().absolute().left(pan.x).top(pan.y).w(sz(content_w)).h(sz(content_h));
        nodes = nodes.child(self.root_card(&root, kids.len(), running, needs, root_y, cx));
        for (k, (top, _)) in kids.iter().zip(&placed) {
            nodes = nodes.child(self.agent_card(k, col_x, *top, cx));
        }

        v_flex()
            .size_full()
            .child(
                h_flex()
                    .flex_none()
                    .px_4()
                    .py(sz(10.))
                    .gap(sz(10.))
                    .items_center()
                    .border_b_1()
                    .border_color(pal.border)
                    .child(icon("network").size(sz(15.)).text_color(pal.brand))
                    .child(div().font_weight(FontWeight::MEDIUM).child("Agents"))
                    .child(div().text_size(sz(tokens::text::SM)).text_color(pal.text_muted).child(if kids.is_empty() {
                        "None started yet".to_string()
                    } else {
                        format!("{running} running · {} finished", kids.len() - running)
                    }))
                    .child(div().flex_1())
                    .child(div().text_size(sz(tokens::text::XS)).text_color(pal.text_faint).child("Drag to move around"))
                    .child(Button::new("map-reset").ghost().small().icon(icon("locate-fixed")).tooltip("Center the map").on_click(cx.listener(|this, _, _, cx| this.reset(cx))))
                    .child(Button::new("map-close").small().outline().icon(icon("message-square")).label("Back to chat").on_click(cx.listener(|_, _, _, cx| cx.emit(AgentMapEvent::Close)))),
            )
            .child(
                div()
                    .id("agent-map")
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .overflow_hidden()
                    .bg(pal.code_bg)
                    .cursor(CursorStyle::OpenHand)
                    .on_mouse_down(MouseButton::Left, cx.listener(|this, ev: &MouseDownEvent, _, cx| {
                        this.drag = Some(ev.position);
                        cx.notify();
                    }))
                    .on_mouse_move(cx.listener(|this, ev: &MouseMoveEvent, _, cx| {
                        let Some(last) = this.drag else { return };
                        if ev.pressed_button != Some(MouseButton::Left) {
                            this.drag = None;
                            return;
                        }
                        this.pan += ev.position - last;
                        this.drag = Some(ev.position);
                        cx.notify();
                    }))
                    .on_mouse_up(MouseButton::Left, cx.listener(|this, _, _, cx| {
                        this.drag = None;
                        cx.notify();
                    }))
                    .on_mouse_up_out(MouseButton::Left, cx.listener(|this, _, _, cx| {
                        this.drag = None;
                        cx.notify();
                    }))
                    .on_scroll(cx.listener(|this, ev: &ScrollEvent, window, cx| {
                        this.pan += ev.delta.pixel_delta(window.line_height());
                        cx.notify();
                    }))
                    .child(canvas_layer)
                    .child(nodes),
            )
            .into_any_element()
    }
}

impl AgentMap {
    fn root_card(&self, root: &SessionMeta, total: usize, running: usize, needs: usize, top: f32, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let pal = tokens::p(cx);
        let id = root.id;
        let _ = cx;
        div()
            .absolute()
            .left_0()
            .top(sz(top))
            .w(sz(ROOT_W))
            .h(sz(ROOT_H))
            .child(
                v_flex()
                    .size_full()
                    .p(sz(14.))
                    .gap(sz(8.))
                    .rounded(sz(tokens::radius::LG))
                    .border_1()
                    .border_color(pal.border_strong)
                    .bg(pal.surface)
                    .child(
                        h_flex()
                            .gap(sz(10.))
                            .items_center()
                            .child(agent_avatar(root.agent, 30.))
                            .child(
                                v_flex()
                                    .min_w_0()
                                    .child(div().text_size(sz(tokens::text::XS)).text_color(pal.text_faint).child("LEADER"))
                                    .child(div().font_weight(FontWeight::SEMIBOLD).truncate().child(root.title.clone())),
                            ),
                    )
                    .child(
                        h_flex()
                            .gap(sz(8.))
                            .items_center()
                            .text_size(sz(tokens::text::SM))
                            .text_color(pal.text_muted)
                            .child(status_dot(ElementId::Name(format!("map-root-{id}").into()), &root.status, cx))
                            .child(root.status.label().to_string())
                            .child(div().text_color(pal.text_faint).child("·"))
                            .child(format!("{total} agents"))
                            .when(running > 0, |d| d.child(div().text_color(pal.brand).child(format!("{running} running"))))
                            .when(needs > 0, |d| d.child(div().text_color(pal.warning).child(format!("{needs} waiting")))),
                    )
                    ,
            )
    }

    fn agent_card(&self, k: &SessionState, left: f32, top: f32, cx: &mut Context<Self>) -> AnyElement {
        let pal = tokens::p(cx);
        let id = k.meta.id;
        let info = k.meta.subagent.clone().unwrap_or_default();
        let status = k.meta.status.clone();
        let rank = rank(&status);
        let needs = rank == 0;
        let folded = self.folded(k);
        let accent = match rank {
            0 => pal.warning,
            1 => pal.brand,
            _ => pal.text_faint,
        };
        let head = h_flex()
            .gap(sz(8.))
            .items_center()
            .child(status_dot(ElementId::Name(format!("map-dot-{id}").into()), &status, cx))
            .child(div().flex_1().min_w_0().font_weight(FontWeight::MEDIUM).truncate().child(k.meta.title.clone()))
            .when_some(info.agent_type.clone(), |d, t| {
                d.child(div().flex_none().px(sz(6.)).py(sz(1.)).rounded(sz(tokens::radius::XS)).bg(pal.surface_hover).text_size(sz(tokens::text::XS)).text_color(pal.text_muted).child(t))
            })
            .when(rank == 2, |d| {
                d.child(
                    div()
                        .id(ElementId::Name(format!("map-fold-{id}").into()))
                        .flex_none()
                        .size(sz(22.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded(sz(tokens::radius::SM))
                        .cursor_pointer()
                        .hover(move |d| d.bg(pal.surface_hover))
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if !this.unfolded.remove(&id) {
                                this.unfolded.insert(id);
                            }
                            cx.notify();
                        }))
                        .child(icon(if folded { "chevron-down" } else { "chevron-up" }).size(sz(14.)).text_color(pal.text_muted)),
                )
            });
        let body = (!folded).then(|| {
            let prompt = info.prompt.clone().filter(|p| !p.trim().is_empty());
            let said = latest(k);
            v_flex()
                .flex_1()
                .min_h_0()
                .gap(sz(8.))
                .child(field("Task", prompt.unwrap_or_else(|| "—".into()), 2, &pal))
                .child(field("Latest", said.unwrap_or_else(|| "Nothing yet".into()), 3, &pal))
                .when(needs, |d| {
                    d.child(
                        h_flex()
                            .gap(sz(6.))
                            .items_center()
                            .px(sz(8.))
                            .py(sz(4.))
                            .rounded(sz(tokens::radius::SM))
                            .bg(pal.warning.opacity(0.12))
                            .text_size(sz(tokens::text::XS))
                            .text_color(pal.warning)
                            .child(icon("circle-alert").size(sz(12.)))
                            .child(div().min_w_0().truncate().child(waiting_for(k))),
                    )
                })
                .child(div().flex_1())
                .child(
                    h_flex()
                        .gap(sz(8.))
                        .items_center()
                        .child(
                            div()
                                .flex_1()
                                .text_size(sz(tokens::text::XS))
                                .text_color(pal.text_faint)
                                .child(format!("{} · {} tools · {}", status.label(), info.tool_uses, format_tokens(info.tokens))),
                        )
                        .when(rank < 2, |d| {
                            let store = self.store.clone();
                            d.child(Button::new(ElementId::Name(format!("map-stop-{id}").into())).small().ghost().icon(icon("square")).tooltip("Stop this agent").on_click(move |_, window, cx| {
                                store.update(cx, |s, cx| {
                                    s.dispatch(AppCommand::Session { id, command: SessionCommand::Cancel }, window, cx);
                                });
                            }))
                        })
                        .child(
                            Button::new(ElementId::Name(format!("map-open-{id}").into()))
                                .small()
                                .outline()
                                .icon(icon("arrow-up-right"))
                                .label("Open chat")
                                .on_click(cx.listener(move |_, _, _, cx| cx.emit(AgentMapEvent::Open(id)))),
                        ),
                )
        });
        div()
            .absolute()
            .left(sz(left))
            .top(sz(top))
            .w(sz(CARD_W))
            .h(sz(if folded { FOLDED_H } else { CARD_H }))
            .child(
                v_flex()
                    .size_full()
                    .px(sz(14.))
                    .py(sz(12.))
                    .gap(sz(10.))
                    .rounded(sz(tokens::radius::LG))
                    .border_1()
                    .border_color(if needs { pal.warning.opacity(0.6) } else if rank == 1 { pal.brand.opacity(0.45) } else { pal.border })
                    .bg(pal.surface)
                    .when(rank == 2, |d| d.opacity(0.85))
                    .child(div().h(px(2.)).w(sz(28.)).rounded_full().bg(accent).when(folded, |d| d.h(px(0.))))
                    .child(head)
                    .children(body),
            )
            .into_any_element()
    }
}

/// A small label over a few lines of text.
fn field(label: &'static str, text: String, lines: usize, pal: &tokens::Palette) -> Div {
    v_flex()
        .gap(sz(2.))
        .child(div().text_size(sz(10.)).font_weight(FontWeight::MEDIUM).text_color(pal.text_faint).child(label.to_uppercase()))
        .child(div().text_size(sz(tokens::text::SM)).text_color(pal.text_muted).line_clamp(lines).child(text))
}

/// Developer hook (`MOTHR_OPEN=agents`): an orchestrator chat with agents in every state, to look
/// at the map without running one. Returns the orchestrator's id and the sessions to show.
pub fn demo_sessions() -> (SessionId, Vec<SessionState>) {
    let project = std::path::PathBuf::from("~/projects/billing");
    let mut lead = SessionMeta::new(AgentKind::ClaudeCode, SessionKind::Chat, project.clone(), PermissionMode::Ask);
    lead.title = "Refactor the billing module".into();
    lead.status = SessionStatus::Working;
    let lead_id = lead.id;
    let mut out = vec![SessionState::new(lead)];
    let agents: [(&str, &str, &str, SessionStatus, &str, u64, u64); 6] = [
        ("Explore the invoice flow", "Explore", "Map how an invoice moves from checkout to the ledger and list every module it touches.", SessionStatus::Working, "Found 4 callers of `Ledger::post`; reading `invoice/mod.rs` next.", 14, 48_200),
        ("Write the schema migration", "general-purpose", "Add the `currency` column to `invoices` and backfill it from the account's region.", SessionStatus::NeedsInput, "The migration is drafted; I need to run it against a scratch database.", 9, 31_900),
        ("Update the tests", "general-purpose", "Fix the tests that assume USD and add cases for EUR and JPY.", SessionStatus::Working, "Running `cargo test -p billing` (3 failing).", 22, 76_400),
        ("Audit dependencies", "Explore", "Check which billing crates pin an old `rust_decimal`.", SessionStatus::Ended, "Only `tax-rules` pins 1.30; everything else is on 1.36.", 7, 18_300),
        ("Lint pass", "general-purpose", "Run clippy over the billing crates and fix what it finds.", SessionStatus::Ended, "Clippy is clean.", 5, 9_100),
        ("Draft the changelog", "general-purpose", "Write the changelog entry.", SessionStatus::Error("Subagent failed".into()), "", 2, 3_000),
    ];
    for (i, (title, kind, prompt, status, said, tools, tokens)) in agents.into_iter().enumerate() {
        let mut m = SessionMeta::new(AgentKind::ClaudeCode, SessionKind::Chat, project.clone(), PermissionMode::Ask);
        m.title = title.into();
        m.parent = Some(lead_id);
        m.status = status.clone();
        m.subagent = Some(SubagentInfo {
            tool_use_id: format!("toolu_{i}"),
            agent_type: Some(kind.into()),
            prompt: Some(prompt.into()),
            tokens,
            tool_uses: tools,
            ..Default::default()
        });
        let mut s = SessionState::new(m);
        if !said.is_empty() {
            s.entries.push(Entry::Assistant { id: format!("a{i}"), text: said.into(), streaming: false });
        }
        if status == SessionStatus::NeedsInput {
            s.entries.push(Entry::Permission(PermissionRequest {
                id: "p1".into(),
                tool_call_id: None,
                title: "Run `psql -f migrations/0042_currency.sql`".into(),
                detail: None,
                kind: ToolKind::Execute,
                options: vec![],
                resolved: None,
                diffs: vec![],
            }));
        }
        out.push(s);
    }
    (lead_id, out)
}
