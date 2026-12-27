//! The subagent map: an orchestrator chat and the agents it started, as a node graph on a canvas
//! you can drag, scroll and zoom. Running agents come first, finished ones are folded to a title
//! until you open them.
//!
//! The layout is a pure function of the agents' heights (`layout`), in canvas units. Everything
//! on screen is those units times the zoom times the interface scale, and every row of text has
//! an explicit height, so nothing can grow into its neighbour.

use super::kit::*;
use super::tokens::{self, sz};
use crate::store::Store;
use gpui_kit::component::{Sizable as _, button::Button, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use mothr_core::*;
use std::cell::Cell;
use std::collections::HashSet;
use std::rc::Rc;

pub enum AgentMapEvent {
    /// Open this chat.
    Open(SessionId),
    /// Back to the transcript.
    Close,
}

impl EventEmitter<AgentMapEvent> for AgentMap {}

const ROOT_W: f32 = 280.;
const ROOT_H: f32 = 116.;
const CARD_W: f32 = 340.;
/// An agent in full: padding, header, task, latest and the footer row.
const CARD_H: f32 = 212.;
/// What the "waiting for you" banner adds.
const NEEDS_EXTRA: f32 = 34.;
/// A finished agent, folded to its header.
const FOLDED_H: f32 = 50.;
const GAP_Y: f32 = 16.;
/// From the leader to the first column's rail.
const LEAD_GAP: f32 = 96.;
/// From a rail to its cards.
const STUB: f32 = 28.;
/// Between a column's cards and the next column's rail.
const COL_GAP: f32 = 56.;
/// How tall a column of agents grows before the next one starts: three full cards.
const COLUMN_H: f32 = 3. * CARD_H + 2. * GAP_Y;
const DOT_STEP: f32 = 28.;
/// One line of body text.
const LINE: f32 = 17.;

const ZOOM_MIN: f32 = 0.2;
const ZOOM_MAX: f32 = 1.6;
const ZOOM_STEP: f32 = 1.2;
/// Below this, the card bodies are left out: at that size they are not readable anyway.
const DETAIL_MIN: f32 = 0.4;
/// Empty room around the map when it is fitted to the view.
const FIT_MARGIN: f32 = 40.;

mod commands;

/// Where an agent sits in the order: waiting on you, running, then finished.
fn rank(s: &SessionStatus) -> u8 {
    match s {
        SessionStatus::NeedsInput => 0,
        s if s.is_live() => 1,
        _ => 2,
    }
}

/// A rectangle in canvas units.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Rect {
    x: f32,
    y: f32,
    w: f32,
    h: f32,
}

impl Rect {
    fn right(&self) -> f32 {
        self.x + self.w
    }
    #[cfg(test)]
    fn bottom(&self) -> f32 {
        self.y + self.h
    }
    fn mid_y(&self) -> f32 {
        self.y + self.h / 2.
    }
}

/// The map's geometry: the leader, the agents in columns, and the rails joining them.
#[derive(Debug)]
struct Layout {
    root: Rect,
    cards: Vec<Rect>,
    /// One per column: where its rail stands, and which cards hang from it.
    rails: Vec<Rail>,
    /// The whole map.
    size: (f32, f32),
}

#[derive(Debug)]
struct Rail {
    x: f32,
    first: usize,
    last: usize,
}

/// Place the leader and one card per entry of `heights`: columns filled top to bottom, a new one
/// when the next card would pass [`COLUMN_H`], the leader centered on the tallest column.
fn layout(heights: &[f32]) -> Layout {
    let mut cards = Vec::with_capacity(heights.len());
    let mut rails: Vec<Rail> = vec![];
    let mut tallest = 0f32;
    let (mut x, mut y) = (ROOT_W + LEAD_GAP, 0f32);
    for (i, h) in heights.iter().enumerate() {
        if y > 0. && y + h > COLUMN_H {
            tallest = tallest.max(y - GAP_Y);
            x += CARD_W + COL_GAP + STUB;
            y = 0.;
        }
        if y == 0. {
            rails.push(Rail { x: x - STUB, first: i, last: i });
        }
        rails.last_mut().expect("a rail per column").last = i;
        cards.push(Rect { x, y, w: CARD_W, h: *h });
        y += h + GAP_Y;
    }
    tallest = tallest.max(y - GAP_Y);
    let total_h = tallest.max(ROOT_H);
    // The leader and the agents are centered on each other.
    let shift = ((ROOT_H - tallest) / 2.).max(0.);
    for c in &mut cards {
        c.y += shift;
    }
    let root = Rect { x: 0., y: ((total_h - ROOT_H) / 2.).max(0.), w: ROOT_W, h: ROOT_H };
    let right = cards.last().map(|c| c.right()).unwrap_or(ROOT_W);
    Layout { root, cards, rails, size: (right, total_h) }
}

/// The pan that keeps the canvas point under `rel` (a position within the view) where it is when
/// the zoom changes from `old` to `new`.
fn zoom_pan(pan: Point<Pixels>, rel: Point<Pixels>, old: f32, new: f32) -> Point<Pixels> {
    rel - (rel - pan) * (new / old)
}

pub struct AgentMap {
    store: Entity<Store>,
    /// The orchestrator chat.
    root: SessionId,
    /// Where the canvas origin is, within the view.
    pan: Point<Pixels>,
    zoom: f32,
    /// The last mouse position while the canvas is being dragged.
    drag: Option<Point<Pixels>>,
    /// Finished agents shown in full.
    unfolded: HashSet<SessionId>,
    /// Where the canvas is on the window; set when it paints.
    viewport: Rc<Cell<Bounds<Pixels>>>,
    /// The map has been fitted to the view once the view has a size.
    fitted: bool,
    focus: FocusHandle,
    _sub: Subscription,
}

impl AgentMap {
    pub fn new(store: Entity<Store>, root: SessionId, cx: &mut Context<Self>) -> Self {
        let sub = cx.observe(&store, |_, _, cx| cx.notify());
        Self {
            store,
            root,
            pan: point(sz(48.), sz(40.)),
            zoom: 1.,
            drag: None,
            unfolded: HashSet::new(),
            viewport: Rc::new(Cell::new(Bounds::default())),
            fitted: false,
            focus: cx.focus_handle(),
            _sub: sub,
        }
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

    fn height_of(&self, k: &SessionState) -> f32 {
        if self.folded(k) {
            FOLDED_H
        } else if rank(&k.meta.status) == 0 {
            CARD_H + NEEDS_EXTRA
        } else {
            CARD_H
        }
    }

    fn layout(&self, kids: &[SessionState]) -> Layout {
        layout(&kids.iter().map(|k| self.height_of(k)).collect::<Vec<_>>())
    }

    /// Zoom by `factor`, keeping the point `at` (a window position) where it is.
    fn zoom_at(&mut self, factor: f32, at: Point<Pixels>, cx: &mut Context<Self>) {
        let new = (self.zoom * factor).clamp(ZOOM_MIN, ZOOM_MAX);
        if new == self.zoom {
            return;
        }
        let rel = at - self.viewport.get().origin;
        self.pan = zoom_pan(self.pan, rel, self.zoom, new);
        self.zoom = new;
        cx.notify();
    }

    /// Zoom around the middle of the view (the buttons and keys).
    fn zoom_centered(&mut self, factor: f32, cx: &mut Context<Self>) {
        let vp = self.viewport.get();
        self.zoom_at(factor, vp.origin + vp.size.center(), cx);
    }

    fn zoom_to(&mut self, zoom: f32, cx: &mut Context<Self>) {
        self.zoom_centered(zoom / self.zoom, cx);
    }

    /// Show the whole map, as large as fits (at most life size), centered.
    fn fit(&mut self, cx: &mut Context<Self>) {
        let vp = self.viewport.get().size;
        if vp.width <= px(1.) || vp.height <= px(1.) {
            return;
        }
        let kids = self.agents(cx);
        let (w, h) = self.layout(&kids).size;
        let (vw, vh) = (f32::from(vp.width), f32::from(vp.height));
        let unit = f32::from(sz(1.));
        let fit_w = (vw - 2. * unit * FIT_MARGIN) / (w * unit);
        let fit_h = (vh - 2. * unit * FIT_MARGIN) / (h * unit);
        self.zoom = fit_w.min(fit_h).clamp(ZOOM_MIN, 1.);
        let (cw, ch) = (w * unit * self.zoom, h * unit * self.zoom);
        self.pan = point(px((vw - cw) / 2.), px((vh - ch) / 2.));
        self.fitted = true;
        cx.notify();
    }

    fn key(&mut self, key: &str, cx: &mut Context<Self>) -> bool {
        let step = sz(80.);
        match key {
            "+" | "=" => self.zoom_centered(ZOOM_STEP, cx),
            "-" | "_" => self.zoom_centered(1. / ZOOM_STEP, cx),
            "0" | "f" => self.fit(cx),
            "left" => self.pan.x += step,
            "right" => self.pan.x -= step,
            "up" => self.pan.y += step,
            "down" => self.pan.y -= step,
            _ => return false,
        }
        cx.notify();
        true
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
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let pal = tokens::p(cx);
        let kids = self.agents(cx);
        let root = self.store.read(cx).session(self.root).map(|s| s.meta.clone());
        let Some(root) = root else { return div().size_full().into_any_element() };
        let (running, needs) = (kids.iter().filter(|k| k.meta.status.is_live()).count(), kids.iter().filter(|k| k.meta.status == SessionStatus::NeedsInput).count());
        if !self.fitted && self.viewport.get().size.width > px(1.) {
            self.fit(cx);
        }

        let lay = self.layout(&kids);
        let zoom = self.zoom;
        let pan = self.pan;
        // Canvas units to pixels.
        let u = move |n: f32| sz(n * zoom);

        let accent_of = |k: &SessionState| match rank(&k.meta.status) {
            0 => pal.warning,
            1 => pal.brand,
            _ => pal.border_strong,
        };
        // Lines are in canvas units; the paint closure scales them.
        let stubs: Vec<(f32, f32, f32, Hsla)> = kids.iter().zip(&lay.cards).zip(rail_xs(&lay)).map(|((k, c), x)| (x, c.x, c.mid_y(), accent_of(k))).collect();
        let rails: Vec<(f32, f32, f32)> = lay.rails.iter().map(|r| (r.x, lay.cards[r.first].mid_y(), lay.cards[r.last].mid_y())).collect();
        let trunks: Vec<(f32, f32)> = lay.rails.iter().map(|r| (r.x, (lay.cards[r.first].mid_y() + lay.cards[r.last].mid_y()) / 2.)).collect();
        let (from_x, from_y) = (lay.root.right(), lay.root.mid_y());
        let (dots, line, strong) = (pal.border, pal.border_strong, pal.text_faint);
        let viewport = self.viewport.clone();
        let weak = cx.entity().downgrade();

        let canvas_layer = canvas(
            move |bounds, _, cx| {
                if viewport.get() != bounds {
                    viewport.set(bounds);
                    weak.update(cx, |_, cx| cx.notify()).ok();
                }
            },
            move |bounds, _, window, _| {
                let at = |x: f32, y: f32| bounds.origin + pan + point(sz(x * zoom), sz(y * zoom));
                // A dot grid that moves and scales with the canvas.
                let step = (sz(DOT_STEP * zoom)).max(px(10.));
                let wrap = |v: Pixels| {
                    let r = v % step;
                    if r < px(0.) { r + step } else { r }
                };
                let mut yy = bounds.origin.y + wrap(pan.y);
                while yy < bounds.origin.y + bounds.size.height {
                    let mut xx = bounds.origin.x + wrap(pan.x);
                    while xx < bounds.origin.x + bounds.size.width {
                        window.paint_quad(fill(Bounds::new(point(xx, yy), size(px(1.5), px(1.5))), dots));
                        xx += step;
                    }
                    yy += step;
                }
                let thick = (2. * zoom).clamp(1., 2.5);
                // The leader's curve to each column's rail.
                for (rx, ry) in &trunks {
                    let (a, b) = (at(from_x, from_y), at(*rx, *ry));
                    let dx = (b.x - a.x) * 0.5;
                    let mut path = PathBuilder::stroke(px(thick));
                    path.move_to(a);
                    path.cubic_bezier_to(b, point(a.x + dx, a.y), point(b.x - dx, b.y));
                    if let Ok(path) = path.build() {
                        window.paint_path(path, line);
                    }
                }
                // The rails.
                for (rx, y0, y1) in &rails {
                    let (a, b) = (at(*rx, *y0), at(*rx, *y1));
                    window.paint_quad(fill(Bounds::new(point(a.x - px(thick / 2.), a.y), size(px(thick), b.y - a.y)), line));
                }
                // A stub to each card, and a dot where it lands.
                for (rx, cx_, cy, color) in &stubs {
                    let (a, b) = (at(*rx, *cy), at(*cx_, *cy));
                    window.paint_quad(fill(Bounds::new(point(a.x, a.y - px(thick / 2.)), size(b.x - a.x, px(thick))), color.opacity(0.75)));
                    let r = px(3.);
                    window.paint_quad(fill(Bounds::new(point(a.x - r, a.y - r), size(r * 2., r * 2.)), strong).corner_radii(r));
                    window.paint_quad(fill(Bounds::new(point(b.x - r, b.y - r), size(r * 2., r * 2.)), *color).corner_radii(r));
                }
                let r = px(3.);
                let a = at(from_x, from_y);
                window.paint_quad(fill(Bounds::new(point(a.x - r, a.y - r), size(r * 2., r * 2.)), strong).corner_radii(r));
            },
        )
        .absolute()
        .size_full();

        let detail = zoom >= DETAIL_MIN;
        let mut nodes = div().absolute().left(pan.x).top(pan.y).w(u(lay.size.0)).h(u(lay.size.1));
        nodes = nodes.child(self.root_card(&root, kids.len(), running, needs, lay.root, zoom, detail, cx));
        for (k, rect) in kids.iter().zip(&lay.cards) {
            nodes = nodes.child(self.agent_card(k, *rect, zoom, detail, cx));
        }

        let _ = window;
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
                    .child(div().flex_none().font_weight(FontWeight::MEDIUM).child("Agents"))
                    .child(div().flex_1().min_w_0().truncate().text_size(sz(tokens::text::SM)).text_color(pal.text_muted).child(if kids.is_empty() {
                        "None started yet".to_string()
                    } else {
                        format!("{running} running · {} finished", kids.len() - running)
                    }))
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
                    .track_focus(&self.focus)
                    .cursor(if self.drag.is_some() { CursorStyle::ClosedHand } else { CursorStyle::OpenHand })
                    .on_key_down(cx.listener(|this, ev: &KeyDownEvent, _, cx| {
                        if !ev.keystroke.modifiers.modified() && this.key(&ev.keystroke.key, cx) {
                            cx.stop_propagation();
                        }
                    }))
                    .on_mouse_down(MouseButton::Left, cx.listener(|this, ev: &MouseDownEvent, window, cx| {
                        window.focus(&this.focus, cx);
                        this.drag = Some(ev.position);
                        cx.notify();
                    }))
                    .on_mouse_move(cx.listener(|this, ev: &MouseMoveEvent, _, cx| {
                        let Some(last) = this.drag else { return };
                        if ev.pressed_button != Some(MouseButton::Left) {
                            this.drag = None;
                            cx.notify();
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
                        let d = ev.delta.pixel_delta(window.line_height());
                        if ev.modifiers.secondary(cx) {
                            // Ctrl (Cmd on macOS) and the wheel zoom, around the pointer.
                            this.zoom_at((f32::from(d.y) * 0.004).exp(), ev.position, cx);
                        } else {
                            // Shift turns a plain wheel sideways.
                            let d = if ev.modifiers.shift && d.x == px(0.) { point(d.y, px(0.)) } else { d };
                            this.pan += d;
                            cx.notify();
                        }
                    }))
                    .on_pinch(cx.listener(|this, ev: &PinchEvent, _, cx| this.zoom_at(1. + ev.delta, ev.position, cx)))
                    .child(canvas_layer)
                    .child(nodes)
                    .child(self.controls(cx)),
            )
            .into_any_element()
    }
}

/// Each card's rail, in card order.
fn rail_xs(lay: &Layout) -> Vec<f32> {
    let mut out = vec![0.; lay.cards.len()];
    for r in &lay.rails {
        for x in &mut out[r.first..=r.last] {
            *x = r.x;
        }
    }
    out
}

impl AgentMap {
    /// Zoom out, the level (click for 100%), zoom in, and fit to view, at the corner.
    fn controls(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let pal = tokens::p(cx);
        let tip = |t: &'static str| move |window: &mut Window, cx: &mut App| gpui_kit::component::tooltip::Tooltip::new(t).build(window, cx);
        let btn = |id: &'static str, name: &'static str| {
            div()
                .id(id)
                .size(sz(28.))
                .flex()
                .items_center()
                .justify_center()
                .rounded(sz(tokens::radius::SM))
                .cursor_pointer()
                .hover(move |d| d.bg(pal.surface_hover))
                // Pressing a control must not start moving the canvas.
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .child(icon(name).size(sz(14.)).text_color(pal.text_muted))
        };
        div().absolute().right(sz(14.)).bottom(sz(14.)).child(
            h_flex()
                .gap(sz(1.))
                .p(sz(2.))
                .items_center()
                .rounded(sz(tokens::radius::MD))
                .border_1()
                .border_color(pal.border_strong)
                .bg(pal.raised)
                .shadow(tokens::shadow_sm(&pal))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .child(btn("map-zoom-out", "minus").tooltip(tip("Zoom out  (-)")).on_click(cx.listener(|this, _, _, cx| this.zoom_centered(1. / ZOOM_STEP, cx))))
                .child(
                    div()
                        .id("map-zoom-level")
                        .h(sz(28.))
                        .min_w(sz(46.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded(sz(tokens::radius::SM))
                        .cursor_pointer()
                        .hover(move |d| d.bg(pal.surface_hover))
                        .text_size(sz(tokens::text::XS))
                        .text_color(pal.text_muted)
                        .tooltip(tip("Actual size"))
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_click(cx.listener(|this, _, _, cx| this.zoom_to(1., cx)))
                        .child(format!("{:.0}%", self.zoom * 100.)),
                )
                .child(btn("map-zoom-in", "plus").tooltip(tip("Zoom in  (+)")).on_click(cx.listener(|this, _, _, cx| this.zoom_centered(ZOOM_STEP, cx))))
                .child(div().w(sz(1.)).h(sz(16.)).mx(sz(2.)).bg(pal.border_strong))
                .child(btn("map-fit", "maximize").tooltip(tip("Fit to view  (0)")).on_click(cx.listener(|this, _, _, cx| this.fit(cx)))),
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn root_card(&self, root: &SessionMeta, total: usize, running: usize, needs: usize, at: Rect, zoom: f32, detail: bool, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let pal = tokens::p(cx);
        let id = root.id;
        let u = move |n: f32| sz(n * zoom);
        let counts = match (running, needs) {
            (0, 0) => None,
            (r, 0) => Some(format!("{r} running")),
            (0, n) => Some(format!("{n} waiting for you")),
            (r, n) => Some(format!("{r} running · {n} waiting")),
        };
        div()
            .absolute()
            .left(u(at.x))
            .top(u(at.y))
            .w(u(at.w))
            .h(u(at.h))
            .overflow_hidden()
            .rounded(u(tokens::radius::LG))
            .border_1()
            .border_color(pal.border_strong)
            .bg(pal.surface)
            .child(
                v_flex()
                    .size_full()
                    .p(u(14.))
                    .gap(u(8.))
                    .child(
                        h_flex()
                            .h(u(34.))
                            .gap(u(10.))
                            .items_center()
                            .child(agent_avatar(root.agent, 30. * zoom))
                            .child(
                                v_flex()
                                    .flex_1()
                                    .min_w_0()
                                    .child(div().h(u(12.)).text_size(u(10.)).text_color(pal.text_faint).child("LEADER"))
                                    .child(div().h(u(20.)).text_size(u(tokens::text::BASE)).font_weight(FontWeight::SEMIBOLD).truncate().child(root.title.clone())),
                            ),
                    )
                    .when(detail, |d| {
                        d.child(
                            h_flex()
                                .h(u(18.))
                                .gap(u(8.))
                                .items_center()
                                .text_size(u(tokens::text::SM))
                                .text_color(pal.text_muted)
                                .child(status_dot(ElementId::Name(format!("map-root-{id}").into()), &root.status, cx))
                                .child(div().flex_1().min_w_0().truncate().child(format!("{} · {total} agent{}", root.status.label(), if total == 1 { "" } else { "s" }))),
                        )
                        .when_some(counts, |d, c| {
                            d.child(
                                div()
                                    .h(u(18.))
                                    .truncate()
                                    .text_size(u(tokens::text::SM))
                                    .text_color(if needs > 0 { pal.warning } else { pal.brand })
                                    .child(c),
                            )
                        })
                    }),
            )
    }

    fn agent_card(&self, k: &SessionState, at: Rect, zoom: f32, detail: bool, cx: &mut Context<Self>) -> AnyElement {
        let pal = tokens::p(cx);
        let u = move |n: f32| sz(n * zoom);
        let id = k.meta.id;
        let info = k.meta.subagent.clone().unwrap_or_default();
        let status = k.meta.status.clone();
        let rank = rank(&status);
        let needs = rank == 0;
        let folded = self.folded(k);
        let head = h_flex()
            .h(u(22.))
            .gap(u(8.))
            .items_center()
            .child(status_dot(ElementId::Name(format!("map-dot-{id}").into()), &status, cx))
            .child(div().flex_1().min_w_0().text_size(u(tokens::text::BASE)).font_weight(FontWeight::MEDIUM).truncate().child(k.meta.title.clone()))
            .when_some(info.agent_type.clone().filter(|_| detail), |d, t| {
                d.child(
                    div()
                        .flex_none()
                        .max_w(u(110.))
                        .truncate()
                        .px(u(6.))
                        .h(u(18.))
                        .flex()
                        .items_center()
                        .rounded(u(tokens::radius::XS))
                        .bg(pal.surface_hover)
                        .text_size(u(tokens::text::XS))
                        .text_color(pal.text_muted)
                        .child(t),
                )
            })
            .when(rank == 2 && detail, |d| {
                d.child(
                    div()
                        .id(ElementId::Name(format!("map-fold-{id}").into()))
                        .flex_none()
                        .size(u(22.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded(u(tokens::radius::SM))
                        .cursor_pointer()
                        .hover(move |d| d.bg(pal.surface_hover))
                        .tooltip(move |window, cx| gpui_kit::component::tooltip::Tooltip::new(if folded { "Show details" } else { "Fold" }).build(window, cx))
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if !this.unfolded.remove(&id) {
                                this.unfolded.insert(id);
                            }
                            cx.notify();
                        }))
                        .child(icon(if folded { "chevron-down" } else { "chevron-up" }).size(u(14.)).text_color(pal.text_muted)),
                )
            });
        let body = (!folded && detail).then(|| {
            let prompt = info.prompt.clone().filter(|p| !p.trim().is_empty());
            let said = latest(k);
            v_flex()
                .flex_1()
                .min_h_0()
                .gap(u(8.))
                .child(field("Task", prompt.unwrap_or_else(|| "—".into()), 2, zoom, &pal))
                .child(field("Latest", said.unwrap_or_else(|| "Nothing yet".into()), 3, zoom, &pal))
                .when(needs, |d| {
                    d.child(
                        h_flex()
                            .h(u(26.))
                            .flex_none()
                            .gap(u(6.))
                            .items_center()
                            .px(u(8.))
                            .rounded(u(tokens::radius::SM))
                            .bg(pal.warning.opacity(0.12))
                            .text_size(u(tokens::text::XS))
                            .text_color(pal.warning)
                            .child(icon("circle-alert").size(u(12.)).flex_none())
                            .child(div().flex_1().min_w_0().truncate().child(waiting_for(k))),
                    )
                })
                .child(div().flex_1())
                .child(
                    h_flex()
                        .h(u(26.))
                        .flex_none()
                        .gap(u(6.))
                        .items_center()
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_size(u(tokens::text::XS))
                                .text_color(pal.text_faint)
                                .child(format!("{} · {} tools · {}", status.label(), info.tool_uses, format_tokens(info.tokens))),
                        )
                        .when(rank < 2, |d| {
                            let store = self.store.clone();
                            d.child(
                                card_button(ElementId::Name(format!("map-stop-{id}").into()), "square", None, zoom, &pal)
                                    .tooltip(|window, cx| gpui_kit::component::tooltip::Tooltip::new("Stop this agent").build(window, cx))
                                    .on_click(move |_, window, cx| {
                                        store.update(cx, |s, cx| {
                                            s.dispatch(AppCommand::Session { id, command: SessionCommand::Cancel }, window, cx);
                                        });
                                    }),
                            )
                        })
                        .child(
                            card_button(ElementId::Name(format!("map-open-{id}").into()), "arrow-up-right", Some("Open chat"), zoom, &pal)
                                .on_click(cx.listener(move |_, _, _, cx| cx.emit(AgentMapEvent::Open(id)))),
                        ),
                )
        });
        div()
            .absolute()
            .left(u(at.x))
            .top(u(at.y))
            .w(u(at.w))
            .h(u(at.h))
            .overflow_hidden()
            .rounded(u(tokens::radius::LG))
            .border_1()
            .border_color(if needs { pal.warning.opacity(0.6) } else if rank == 1 { pal.brand.opacity(0.45) } else { pal.border })
            .bg(pal.surface)
            .child(v_flex().size_full().px(u(14.)).py(u(12.)).gap(u(8.)).child(head).children(body))
            .into_any_element()
    }
}

/// A small outlined button inside a card, scaled with the map.
fn card_button(id: ElementId, icon_name: &'static str, label: Option<&'static str>, zoom: f32, pal: &tokens::Palette) -> Stateful<Div> {
    let u = move |n: f32| sz(n * zoom);
    let pal = *pal;
    div()
        .id(id)
        .flex_none()
        .h(u(24.))
        .min_w(u(24.))
        .px(u(if label.is_some() { 8. } else { 0. }))
        .gap(u(5.))
        .flex()
        .items_center()
        .justify_center()
        .rounded(u(tokens::radius::SM))
        .border_1()
        .border_color(pal.border_strong)
        .text_size(u(tokens::text::XS))
        .text_color(pal.text)
        .cursor_pointer()
        .hover(move |d| d.bg(pal.surface_hover))
        // Pressing a button must not start moving the canvas.
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .child(icon(icon_name).size(u(12.)))
        .children(label)
}

/// A small label over a few lines of text, in a box that is exactly that tall.
fn field(label: &'static str, text: String, lines: usize, zoom: f32, pal: &tokens::Palette) -> Div {
    let u = move |n: f32| sz(n * zoom);
    v_flex()
        .flex_none()
        .gap(u(2.))
        .child(div().h(u(12.)).text_size(u(10.)).font_weight(FontWeight::MEDIUM).text_color(pal.text_faint).child(label.to_uppercase()))
        .child(
            div()
                .h(u(LINE * lines as f32))
                .overflow_hidden()
                .text_size(u(tokens::text::SM))
                .line_height(u(LINE))
                .text_color(pal.text_muted)
                .line_clamp(lines)
                .child(text),
        )
}

/// Developer hook (`MOTHR_OPEN=agents` or `agents:<count>`): an orchestrator chat with agents in
/// every state, to look at the map without running one. Returns the orchestrator's id and the
/// sessions to show.
pub fn demo_sessions(count: Option<usize>) -> (SessionId, Vec<SessionState>) {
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
    // More than the six: the same ones again, with long titles, kinds and texts to stress the layout.
    let n = count.unwrap_or(agents.len());
    for i in 0..n {
        let (title, kind, prompt, status, said, tools, tokens) = agents[i % agents.len()].clone();
        let (title, kind) = if i < agents.len() {
            (title.to_string(), kind.to_string())
        } else {
            (format!("{title}, part {} of the very long running migration for the legacy ledger", i / agents.len() + 1), format!("{kind}-with-a-long-name"))
        };
        let mut m = SessionMeta::new(AgentKind::ClaudeCode, SessionKind::Chat, project.clone(), PermissionMode::Ask);
        m.title = title;
        m.parent = Some(lead_id);
        m.status = status.clone();
        m.subagent = Some(SubagentInfo {
            tool_use_id: format!("toolu_{i}"),
            agent_type: Some(kind),
            prompt: Some(if i < agents.len() { prompt.to_string() } else { format!("{prompt} {prompt} {prompt}") }),
            tokens,
            tool_uses: tools,
            ..Default::default()
        });
        let mut s = SessionState::new(m);
        if !said.is_empty() {
            let said = if i < agents.len() { said.to_string() } else { format!("{said} {said} {said} {said}") };
            s.entries.push(Entry::Assistant { id: format!("a{i}"), text: said, streaming: false });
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

#[cfg(test)]
mod tests {
    use super::{CARD_H, FOLDED_H, NEEDS_EXTRA, Rect, layout, zoom_pan};
    use gpui_kit::{point, px};

    fn overlaps(a: &Rect, b: &Rect) -> bool {
        a.x < b.right() && b.x < a.right() && a.y < b.bottom() && b.y < a.bottom()
    }

    #[test]
    fn layout_never_overlaps() {
        for n in 0..=40 {
            // Every mix of full, waiting and folded cards.
            let heights: Vec<f32> = (0..n).map(|i| [CARD_H, FOLDED_H, CARD_H + NEEDS_EXTRA][i % 3]).collect();
            let l = layout(&heights);
            assert_eq!(l.cards.len(), n);
            let all: Vec<Rect> = std::iter::once(l.root).chain(l.cards.iter().copied()).collect();
            for (i, a) in all.iter().enumerate() {
                for b in &all[i + 1..] {
                    assert!(!overlaps(a, b), "{n} agents: {a:?} overlaps {b:?}");
                }
                assert!(a.x >= 0. && a.y >= 0. && a.right() <= l.size.0 && a.bottom() <= l.size.1 + 0.01, "{n} agents: {a:?} outside {:?}", l.size);
            }
        }
    }

    #[test]
    fn layout_is_deterministic_and_columns_are_capped() {
        let heights = vec![CARD_H; 10];
        let a = layout(&heights);
        let b = layout(&heights);
        assert_eq!(a.cards, b.cards);
        // Three full cards to a column.
        assert_eq!(a.rails.len(), 4);
        assert!(a.rails.iter().all(|r| r.last - r.first < 3));
        // A rail sits between the leader or the last column and its own cards.
        assert!(a.rails[0].x >= a.root.right());
        assert!(a.rails[1].x >= a.cards[a.rails[0].last].right());
    }

    #[test]
    fn leader_is_centered_on_the_agents() {
        let l = layout(&[CARD_H, CARD_H, CARD_H]);
        let (top, bottom) = (l.cards[0].y, l.cards[2].bottom());
        assert!((l.root.mid_y() - (top + bottom) / 2.).abs() < 0.01);
        // Fewer or smaller agents than the leader: they center on it.
        let l = layout(&[FOLDED_H]);
        assert!((l.cards[0].mid_y() - l.root.mid_y()).abs() < 0.01);
    }

    #[test]
    fn zooming_keeps_the_pointer_point_fixed() {
        let pan = point(px(30.), px(-12.));
        let rel = point(px(200.), px(150.));
        let (old, new) = (1.0, 1.7);
        // The canvas point under the pointer, before and after.
        let before = (rel - pan) * (1. / old);
        let after = (rel - zoom_pan(pan, rel, old, new)) * (1. / new);
        assert!((f32::from(before.x) - f32::from(after.x)).abs() < 0.01);
        assert!((f32::from(before.y) - f32::from(after.y)).abs() < 0.01);
    }
}
