//! What is behind the sidebar's rows: the tab of the page on screen, and the quiet fill under the
//! pointer.
//!
//! The tab is a piece of the page reaching into the sidebar: the page's color, its outline running
//! on into the line between the two. There is one for the whole sidebar, so choosing another row
//! moves it there: the edge in front hurries, the one behind follows, and it settles on the row.
//! It is painted below the rows from where they were just laid out ([`Tabs::row`] measures them),
//! so it is never a frame behind them, also while they scroll or move themselves.
//!
//! Rows of the chat list also glide to a new place (a chat that starts working moves up to
//! "Working") instead of jumping there.

use crate::ui::tokens::{self, Palette, sz};
use gpui_kit::*;
use mothr_core::{DraftId, SessionId};
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::time::{Duration, Instant};

/// The front edge of the moving tab, the one behind it, and coming out of the page.
const LEAD: Duration = Duration::from_millis(200);
const TRAIL: Duration = Duration::from_millis(320);
const EMERGE: Duration = Duration::from_millis(260);
/// The fill under the pointer moving to the next row, and coming or going.
const HOVER: Duration = Duration::from_millis(120);
/// A row on its way to a new place in the list.
const SHIFT: Duration = Duration::from_millis(260);

/// A row or header of the sidebar.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Key {
    Nav(&'static str),
    Group(String),
    Draft(DraftId),
    Chat(SessionId),
}

impl Key {
    /// Part of the scrolling list, rather than fixed above it.
    fn listed(&self) -> bool {
        !matches!(self, Key::Nav(_))
    }

    /// Something to choose.
    fn is_row(&self) -> bool {
        !matches!(self, Key::Group(_))
    }
}

/// A number on its way to another one, slowing down as it arrives.
#[derive(Debug, Clone, Copy)]
struct Glide {
    from: f32,
    to: f32,
    start: Instant,
    over: Duration,
}

impl Glide {
    fn rest(v: f32, now: Instant) -> Self {
        Self { from: v, to: v, start: now, over: Duration::ZERO }
    }

    fn new(from: f32, to: f32, over: Duration, now: Instant) -> Self {
        Self { from, to, start: now, over }
    }

    fn at(&self, now: Instant) -> f32 {
        if self.done(now) {
            return self.to;
        }
        let t = now.duration_since(self.start).as_secs_f32() / self.over.as_secs_f32();
        self.from + (self.to - self.from) * (1. - (1. - t).powi(4))
    }

    fn done(&self, now: Instant) -> bool {
        now.duration_since(self.start) >= self.over
    }

    /// Head for `to` from wherever it is now, unless it is going there already.
    fn head_for(&mut self, to: f32, over: Duration, now: Instant) {
        if self.to != to {
            *self = Self::new(self.at(now), to, over, now);
        }
    }
}

/// Where a row was last laid out.
struct Placed {
    frame: u64,
    /// Its place in the list's content, wherever that is scrolled to.
    y: f32,
    shift: Glide,
    fade: Glide,
    /// It starts to fade in with this frame.
    fresh: bool,
    /// Where it shows in the window, `shift` included.
    shown: Bounds<Pixels>,
    /// What tells whether the pointer is on it.
    hitbox: Option<HitboxId>,
}

/// The tab, by its row and how far its edges still are from the row's.
struct Tab {
    key: Key,
    shown: Bounds<Pixels>,
    top: Glide,
    bottom: Glide,
    /// How much of its width is out of the page.
    out: Glide,
    /// It last moved down, so its lower edge is in front.
    down: bool,
    /// It last moved between the list and the rows above it.
    crossing: bool,
}

struct Hover {
    key: Key,
    shown: Bounds<Pixels>,
    /// How far it still is from its row.
    top: Glide,
    alpha: Glide,
}

#[derive(Default)]
struct State {
    frame: u64,
    /// When the frame being drawn was begun: what wasn't at rest by then takes another one,
    /// however long this one lasts.
    began: Option<Instant>,
    placed: HashMap<Key, Placed>,
    selected: Option<Key>,
    tab: Option<Tab>,
    hover: Option<Hover>,
    /// The top of the list's content, and the part of the window it scrolls in.
    content_y: Pixels,
    viewport: Bounds<Pixels>,
}

#[derive(Clone, Default)]
pub struct Tabs(Rc<RefCell<State>>);

impl Tabs {
    /// Begin a frame, with the row of the page on screen.
    pub fn begin(&self, selected: Option<Key>) {
        let mut s = self.0.borrow_mut();
        s.selected = selected;
        s.began = Some(Instant::now());
    }

    /// Another list altogether is about to show: nothing in it comes from the last one.
    pub fn forget_places(&self) {
        self.0.borrow_mut().placed.retain(|k, _| !k.listed());
    }

    /// How visible a row is by now: new ones fade in.
    fn fade(&self, key: &Key) -> f32 {
        self.0.borrow().placed.get(key).map_or(0., |p| p.fade.at(Instant::now()))
    }

    /// `row` as one of the sidebar's rows, `key`. What can be chosen also takes [`watch`].
    pub fn row(&self, key: Key, row: impl Styled + IntoElement) -> Row {
        let row = row.opacity(self.fade(&key));
        Row { key, row: row.into_any_element(), tabs: self.clone() }
    }

    /// Behind everything in the sidebar: its first child. `right`: the sidebar is right of the page.
    pub fn backdrop(&self, right: bool, pal: Palette) -> impl IntoElement + use<> {
        let (begin, tabs) = (self.clone(), self.clone());
        canvas(
            move |_, _, _| begin.0.borrow_mut().frame += 1,
            move |sidebar, _, window, _| tabs.0.borrow_mut().paint(sidebar, right, &pal, window),
        )
        .absolute()
        .size_full()
    }

    /// Fills the box the list scrolls in, to know where that is.
    pub fn viewport(&self) -> impl IntoElement + use<> {
        let tabs = self.clone();
        canvas(move |b, _, _| tabs.0.borrow_mut().viewport = b, |_, _, _, _| {}).absolute().size_full()
    }

    /// The first child of the list's content, to know how far that is scrolled.
    pub fn content(&self) -> impl IntoElement + use<> {
        let tabs = self.clone();
        canvas(move |b, _, _| tabs.0.borrow_mut().content_y = b.origin.y, |_, _, _, _| {}).absolute().top_0().left_0().size(px(0.))
    }
}

/// For a row's `on_hover`: draw the sidebar (`view`) again when the pointer comes or goes, to move
/// the fill under it.
pub fn watch(view: EntityId) -> impl Fn(&bool, &mut Window, &mut App) + 'static {
    move |_, _, cx| cx.notify(view)
}

impl State {
    /// A row was laid out at `bounds`. Returns how far from there it shows, for now.
    fn place(&mut self, key: &Key, bounds: Bounds<Pixels>, hitbox: impl FnOnce(Bounds<Pixels>) -> Option<HitboxId>, now: Instant) -> Pixels {
        let y = f32::from(bounds.origin.y - if key.listed() { self.content_y } else { px(0.) });
        let last = self.placed.get(key).filter(|p| p.frame + 1 == self.frame);
        let mut fresh = last.is_none();
        let (mut shift, mut fade) = match last {
            Some(p) => (p.shift, p.fade),
            None => (Glide::rest(0., now), Glide::new(0., 1., tokens::motion::BASE, now)),
        };
        if let Some(p) = last
            && (p.y - y).abs() > 0.5
            && key.listed()
        {
            let from = p.y + shift.at(now) - y;
            // From across the list it would fly over the others: it fades in at its new place,
            // having only the last few pixels to go.
            let far = from.abs() > f32::from(sz(64.));
            if far {
                fade = Glide::new(0., 1., SHIFT, now);
                fresh = true;
            }
            shift = Glide::new(if far { f32::from(sz(8.)) * from.signum() } else { from }, 0., SHIFT, now);
        }
        let by = px(shift.at(now));
        let shown = bounds + point(px(0.), by);
        self.placed.insert(key.clone(), Placed { frame: self.frame, y, shift, fade, fresh, shown, hitbox: hitbox(shown) });
        by
    }

    fn paint(&mut self, sidebar: Bounds<Pixels>, right: bool, pal: &Palette, window: &mut Window) {
        let now = Instant::now();
        let frame = self.frame;
        self.placed.retain(|_, p| p.frame == frame);
        self.move_tab(now);
        self.move_hover(now, window);
        // A row of the list is only seen through the list's box; on the way from or to a page's row
        // the tab crosses what is between them.
        let clip = |key: &Key, moving: bool| if key.listed() && !moving { self.viewport } else { sidebar };
        // Over the line between sidebar and page, which is just outside.
        let across = |b: Bounds<Pixels>| Bounds::new(point(b.origin.x - px(1.), b.origin.y), size(b.size.width + px(2.), b.size.height));
        if let Some(h) = &self.hover {
            let b = h.shown + point(px(0.), px(h.top.at(now)));
            let mask = ContentMask { bounds: clip(&h.key, false) };
            // In light mode `surface_hover` is all but the sidebar's own color.
            let quiet = if pal.dark { pal.surface_hover } else { pal.border };
            window.with_content_mask(Some(mask), |window| {
                window.paint_quad(fill(b, quiet.opacity(0.5 * h.alpha.at(now))).corner_radii(sz(tokens::radius::LG)));
            });
        }
        if let Some(t) = &self.tab {
            let moving = !(t.top.done(now) && t.bottom.done(now));
            let mask = ContentMask { bounds: across(clip(&t.key, moving && t.crossing)) };
            let page = if right { sidebar.left() - px(1.) } else { sidebar.right() + px(1.) };
            let rest = t.shown.size.height;
            let (mut top, mut bottom) = (t.shown.top() + px(t.top.at(now)), t.shown.bottom() + px(t.bottom.at(now)));
            if t.down {
                top = top.max(bottom - rest * 2.5);
            } else {
                bottom = bottom.min(top + rest * 2.5);
            }
            let width = (if right { t.shown.right() - page } else { page - t.shown.left() }) * t.out.at(now);
            let shape = Shape { page, into: if right { 1. } else { -1. }, width, top, bottom, rest };
            window.with_content_mask(Some(mask), |window| shape.paint(pal, window));
        }
        let now = self.began.unwrap_or(now);
        let still = self.placed.values().all(|p| p.shift.done(now) && p.fade.done(now))
            && self.tab.as_ref().is_none_or(|t| t.top.done(now) && t.bottom.done(now) && t.out.done(now))
            && self.hover.as_ref().is_none_or(|h| h.top.done(now) && h.alpha.done(now));
        if !still {
            window.request_animation_frame();
        }
    }

    /// Set the tab off to the selected row, or back into the page.
    fn move_tab(&mut self, now: Instant) {
        let target = self.selected.as_ref().and_then(|k| Some((k.clone(), self.placed.get(k)?.shown)));
        let Some((key, shown)) = target else {
            if let Some(t) = &mut self.tab {
                t.out.head_for(0., EMERGE, now);
                if t.out.done(now) {
                    self.tab = None;
                }
            }
            return;
        };
        match &mut self.tab {
            // Mostly gone already: it comes out again at the new row.
            Some(t) if t.key == key || t.out.at(now) > 0.25 => {
                if t.key != key {
                    let top = f32::from(t.shown.top() - shown.top()) + t.top.at(now);
                    let bottom = f32::from(t.shown.bottom() - shown.bottom()) + t.bottom.at(now);
                    t.down = top < 0.;
                    let (over_top, over_bottom) = if t.down { (TRAIL, LEAD) } else { (LEAD, TRAIL) };
                    t.top = Glide::new(top, 0., over_top, now);
                    t.bottom = Glide::new(bottom, 0., over_bottom, now);
                    t.crossing = t.key.listed() != key.listed();
                    t.key = key;
                }
                t.shown = shown;
                t.out.head_for(1., EMERGE, now);
            }
            _ => {
                let rest = Glide::rest(0., now);
                self.tab = Some(Tab { key, shown, top: rest, bottom: rest, out: Glide::new(0., 1., EMERGE, now), down: true, crossing: false });
            }
        }
    }

    fn move_hover(&mut self, now: Instant, window: &Window) {
        let under = self.placed.iter().find(|(k, p)| k.is_row() && self.selected.as_ref() != Some(k) && p.hitbox.is_some_and(|h| h.is_hovered(window)));
        let Some((key, shown)) = under.map(|(k, p)| (k.clone(), p.shown)) else {
            if let Some(h) = &mut self.hover {
                // Where it fades it stays with its row, which may be scrolling.
                if let Some(p) = self.placed.get(&h.key) {
                    h.shown = p.shown;
                }
                h.alpha.head_for(0., HOVER, now);
                if h.alpha.done(now) {
                    self.hover = None;
                }
            }
            return;
        };
        match &mut self.hover {
            Some(h) if h.key == key || h.key.listed() == key.listed() => {
                if h.key != key {
                    h.top = Glide::new(f32::from(h.shown.top() - shown.top()) + h.top.at(now), 0., HOVER, now);
                    h.key = key;
                }
                h.shown = shown;
                h.alpha.head_for(1., HOVER, now);
            }
            _ => self.hover = Some(Hover { key, shown, top: Glide::rest(0., now), alpha: Glide::new(0., 1., HOVER, now) }),
        }
    }
}

/// The tab's outline: rounded where it ends in the sidebar, and running out along the page's edge
/// where it comes from.
struct Shape {
    page: Pixels,
    /// Which way the sidebar is from the page's edge: 1 or -1.
    into: f32,
    width: Pixels,
    top: Pixels,
    bottom: Pixels,
    /// The row's own height: more than that and the tab is being stretched.
    rest: Pixels,
}

impl Shape {
    fn trace(&self, mut path: PathBuilder, inset: Pixels) -> Option<Path<Pixels>> {
        let at = |into: Pixels, y: Pixels| point(self.page + into * self.into, y);
        let height = self.bottom - self.top;
        let round = sz(tokens::radius::LG).min(self.width / 2.).min(height / 2.);
        // Pulled along, it runs out wider into the page, as something soft would.
        let flare = (sz(10.) + (height - self.rest).max(px(0.)) * 0.12).min(sz(18.)).min(self.width / 2.);
        let (top, bottom, end) = (self.top + inset, self.bottom - inset, self.width - inset);
        path.move_to(at(inset, top - flare));
        path.curve_to(at(flare, top), at(inset, top));
        path.line_to(at(end - round, top));
        path.curve_to(at(end, top + round), at(end, top));
        path.line_to(at(end, bottom - round));
        path.curve_to(at(end - round, bottom), at(end, bottom));
        path.line_to(at(flare, bottom));
        path.curve_to(at(inset, bottom + flare), at(inset, bottom));
        path.build().ok()
    }

    fn paint(&self, pal: &Palette, window: &mut Window) {
        if self.width < px(1.) || self.bottom <= self.top {
            return;
        }
        if let Some(body) = self.trace(PathBuilder::fill(), px(0.)) {
            window.paint_path(body, pal.bg);
        }
        if let Some(line) = self.trace(PathBuilder::stroke(px(1.)), px(0.5)) {
            window.paint_path(line, pal.border_strong);
        }
    }
}

/// See [`Tabs::row`].
pub struct Row {
    key: Key,
    row: AnyElement,
    tabs: Tabs,
}

impl IntoElement for Row {
    type Element = Self;

    fn into_element(self) -> Self {
        self
    }
}

impl Element for Row {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(&mut self, _: Option<&GlobalElementId>, _: Option<&InspectorElementId>, window: &mut Window, cx: &mut App) -> (LayoutId, ()) {
        (self.row.request_layout(window, cx), ())
    }

    fn prepaint(&mut self, _: Option<&GlobalElementId>, _: Option<&InspectorElementId>, bounds: Bounds<Pixels>, _: &mut (), window: &mut Window, cx: &mut App) {
        let by = self.tabs.0.borrow_mut().place(&self.key, bounds, |b| Some(window.insert_hitbox(b, HitboxBehavior::Normal).id), Instant::now());
        window.with_element_offset(point(px(0.), by), |window| self.row.prepaint(window, cx));
    }

    fn paint(&mut self, _: Option<&GlobalElementId>, _: Option<&InspectorElementId>, _: Bounds<Pixels>, _: &mut (), _: &mut (), window: &mut Window, cx: &mut App) {
        // It was built before it was known to be new here, so it doesn't have its opacity yet.
        let appearing = self.tabs.0.borrow().placed.get(&self.key).is_some_and(|p| p.fresh);
        if !appearing {
            self.row.paint(window, cx);
        }
    }
}

#[cfg(test)]
mod tests {
    // Not `*`: GPUI's own `test` would come along.
    use super::{EMERGE, Key, LEAD, SHIFT, State, TRAIL};
    use gpui_kit::{Bounds, Pixels, point, px, size};
    use mothr_core::SessionId;
    use std::time::Instant;

    fn at(y: f32) -> Bounds<Pixels> {
        Bounds::new(point(px(8.), px(y)), size(px(250.), px(48.)))
    }

    /// One frame of a list of `rows`, by their place in the window.
    fn frame(s: &mut State, rows: &[(&Key, f32)], now: Instant) {
        s.frame += 1;
        for (key, y) in rows {
            s.place(key, at(*y), |_| None, now);
        }
        let frame = s.frame;
        s.placed.retain(|_, p| p.frame == frame);
        s.move_tab(now);
    }

    fn chat(n: u128) -> Key {
        Key::Chat(SessionId::from_u128(n))
    }

    #[test]
    fn the_front_edge_of_the_tab_leads() {
        let (a, b, start) = (chat(1), chat(2), Instant::now());
        let rows = [(&a, 100.), (&b, 300.)];
        let mut s = State { selected: Some(a.clone()), ..State::default() };
        frame(&mut s, &rows, start);
        let settled = start + EMERGE;
        frame(&mut s, &rows, settled);
        s.selected = Some(b.clone());
        frame(&mut s, &rows, settled);
        let edges = |s: &State, now| s.tab.as_ref().map(|t| (t.top.at(now), t.bottom.at(now))).unwrap();
        assert_eq!(edges(&s, settled), (-200., -200.), "it starts from the row it was on");
        let (top, bottom) = edges(&s, settled + LEAD / 2);
        assert!(top < bottom && bottom < 0., "down: the lower edge is ahead");
        assert_eq!(edges(&s, settled + TRAIL), (0., 0.));
        // Back up before it arrived: on from where it is, with the upper edge in front.
        s.selected = Some(a.clone());
        let turned = settled + LEAD / 2;
        frame(&mut s, &rows, turned);
        let (up_top, up_bottom) = edges(&s, turned);
        assert!((up_top - (top + 200.)).abs() < 0.01 && (up_bottom - (bottom + 200.)).abs() < 0.01);
    }

    #[test]
    fn the_tab_goes_back_into_the_page_with_its_row() {
        let (a, start) = (chat(1), Instant::now());
        let mut s = State { selected: Some(a.clone()), ..State::default() };
        frame(&mut s, &[(&a, 100.)], start);
        // Its group was folded away.
        frame(&mut s, &[], start + EMERGE);
        assert!(s.tab.is_some());
        frame(&mut s, &[], start + EMERGE * 2);
        assert!(s.tab.is_none());
    }

    #[test]
    fn rows_glide_to_a_new_place_but_not_with_the_scrolling() {
        let (a, start) = (chat(1), Instant::now());
        let mut s = State::default();
        frame(&mut s, &[(&a, 100.)], start);
        s.content_y = px(-40.);
        frame(&mut s, &[(&a, 60.)], start);
        assert_eq!(s.placed[&a].shift.at(start), 0., "only scrolled");
        frame(&mut s, &[(&a, 110.)], start);
        assert_eq!(s.placed[&a].shift.at(start), -50., "shows where it was");
        assert_eq!(s.placed[&a].shift.at(start + SHIFT), 0.);
        // Far away it fades in instead of crossing the list.
        let later = start + SHIFT;
        frame(&mut s, &[(&a, 900.)], later);
        assert!(s.placed[&a].shift.at(later).abs() < 20.);
        assert_eq!(s.placed[&a].fade.at(later), 0.);
    }
}
