//! Panes side by side with edges to drag: a chat and the panel beside it, or chats in split view.
//!
//! The widths are shares of the room, so they hold when the window changes size. Whoever shows the
//! panes keeps the shares; only a drag in progress lives here.

use super::tokens::{self, sz};
use gpui_kit::component::h_flex;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::cell::RefCell;
use std::rc::Rc;

struct Pane {
    share: f32,
    min: Pixels,
    content: AnyElement,
}

/// An edge being dragged: the one after pane `edge`.
struct Drag {
    edge: usize,
    from: Pixels,
    was: Vec<Pixels>,
    /// The shares it makes, once it moved.
    now: Option<Vec<f32>>,
}

#[derive(Default)]
struct PanesState {
    /// Each pane's width as last laid out.
    widths: Rc<RefCell<Vec<Pixels>>>,
    drag: Option<Drag>,
}

/// Called with the new shares (they add up to 1), or `None` to go back to the usual ones.
type OnResize = Rc<dyn Fn(Option<&[f32]>, &mut Window, &mut App)>;

/// Panes in a row. Dragging the edge between two moves room from one to the other; a double-click
/// on it asks for the usual widths. Panes that don't fit at their smallest scroll sideways.
#[derive(IntoElement)]
pub struct Panes {
    id: ElementId,
    border: Hsla,
    panes: Vec<Pane>,
    on_resize: OnResize,
}

impl Panes {
    pub fn new(id: impl Into<ElementId>, border: Hsla, on_resize: impl Fn(Option<&[f32]>, &mut Window, &mut App) + 'static) -> Self {
        Self { id: id.into(), border, panes: vec![], on_resize: Rc::new(on_resize) }
    }

    /// Add a pane on the right, `share` wide against the other panes' shares.
    pub fn pane(mut self, share: f32, min: Pixels, content: impl IntoElement) -> Self {
        self.panes.push(Pane { share, min, content: content.into_any_element() });
        self
    }
}

/// The widths after the edge behind pane `edge` moved `by`. Only the panes at that edge change, and
/// neither gets smaller than its minimum (or than it already was, where there is no room for that).
fn dragged(was: &[Pixels], mins: &[Pixels], edge: usize, by: Pixels) -> Vec<Pixels> {
    let mut out = was.to_vec();
    let (left, right) = (was[edge], was[edge + 1]);
    let least = left.min(mins[edge]);
    let most = left + right - right.min(mins[edge + 1]);
    out[edge] = (left + by).max(least).min(most);
    out[edge + 1] = left + right - out[edge];
    out
}

fn shares(widths: &[Pixels]) -> Vec<f32> {
    let total: f32 = widths.iter().map(|w| w.as_f32()).sum();
    widths.iter().map(|w| w.as_f32() / total.max(1.)).collect()
}

impl RenderOnce for Panes {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let brand = tokens::p(cx).brand;
        let state = window.use_keyed_state(self.id.clone(), cx, |_, _| PanesState::default());
        let count = self.panes.len();
        let mins: Vec<Pixels> = self.panes.iter().map(|p| p.min).collect();
        // A pane that opened or closed under the pointer ends the drag.
        if state.read(cx).drag.as_ref().is_some_and(|d| d.was.len() != count) {
            state.update(cx, |s, _| s.drag = None);
        }
        let (widths, dragging, live) = {
            let s = state.read(cx);
            (s.widths.clone(), s.drag.as_ref().map(|d| d.edge), s.drag.as_ref().and_then(|d| d.now.clone()))
        };
        widths.borrow_mut().resize(count, px(0.));

        let mut row = h_flex().id("row").size_full().overflow_x_scroll();
        for (i, pane) in self.panes.into_iter().enumerate() {
            let share = live.as_ref().map_or(pane.share, |l| l[i]);
            let measured = widths.clone();
            let edge = (i > 0).then(|| {
                let (state, widths, on_resize) = (state.clone(), widths.clone(), self.on_resize.clone());
                div()
                    .id("edge")
                    .absolute()
                    .top_0()
                    // Around the hairline, which is the pane's first pixel.
                    .left(px(0.5) - sz(4.))
                    .w(sz(8.))
                    .h_full()
                    .flex()
                    .justify_center()
                    .occlude()
                    .cursor_col_resize()
                    .group("edge")
                    .child(div().h_full().map(|d| if dragging == Some(i - 1) { d.w(sz(2.)).bg(brand) } else { d.w(px(1.)).bg(self.border) }).group_hover("edge", |d| d.w(sz(2.)).bg(brand)))
                    .on_mouse_down(MouseButton::Left, move |ev, window, cx| {
                        cx.stop_propagation();
                        if ev.click_count == 2 {
                            state.update(cx, |s, _| s.drag = None);
                            return on_resize(None, window, cx);
                        }
                        let was = widths.borrow().clone();
                        state.update(cx, |s, cx| {
                            s.drag = Some(Drag { edge: i - 1, from: ev.position.x, was, now: None });
                            cx.notify();
                        });
                    })
            });
            row = row.child(
                div()
                    .id(("pane", i))
                    .relative()
                    .h_full()
                    .flex_basis(px(0.))
                    // Flex leaves room unused when what is left to grow adds up to less than 1.
                    .flex_grow(share.max(0.001) * 1000.)
                    .flex_shrink_1()
                    .min_w(pane.min)
                    .when(i > 0, |d| d.pl(px(1.)))
                    .child(canvas(move |b, _, _| if let Some(w) = measured.borrow_mut().get_mut(i) { *w = b.size.width }, |_, _, _, _| {}).absolute().inset_0())
                    .child(pane.content)
                    .children(edge),
            );
        }

        div().id(self.id).relative().size_full().child(row).when(dragging.is_some(), |d| {
            // The pointer means nothing else meanwhile, and may leave the panes.
            let on_resize = self.on_resize;
            let listen = canvas(
                |_, _, _| {},
                move |_, _, window, _| {
                    window.on_mouse_event({
                        let (state, on_resize) = (state.clone(), on_resize.clone());
                        move |ev: &MouseMoveEvent, phase, window, cx| {
                            if phase != DispatchPhase::Capture {
                                return;
                            }
                            if !ev.dragging() {
                                return finish(&state, &on_resize, window, cx);
                            }
                            state.update(cx, |s, cx| {
                                if let Some(d) = &mut s.drag {
                                    let by = ev.position.x - d.from;
                                    if d.now.is_some() || by != px(0.) {
                                        d.now = Some(shares(&dragged(&d.was, &mins, d.edge, by)));
                                        cx.notify();
                                    }
                                }
                            });
                        }
                    });
                    window.on_mouse_event(move |ev: &MouseUpEvent, phase, window, cx| {
                        if phase == DispatchPhase::Capture && ev.button == MouseButton::Left {
                            finish(&state, &on_resize, window, cx);
                        }
                    });
                },
            );
            d.child(div().id("dragging").absolute().inset_0().occlude().cursor_col_resize().child(listen.size_full()))
        })
    }
}

/// The edge was let go: hand over what it made, if it moved.
fn finish(state: &Entity<PanesState>, on_resize: &OnResize, window: &mut Window, cx: &mut App) {
    let drag = state.update(cx, |s, cx| {
        cx.notify();
        s.drag.take()
    });
    if let Some(now) = drag.and_then(|d| d.now) {
        on_resize(Some(&now), window, cx);
    }
}

#[cfg(test)]
mod tests {
    use super::{dragged, shares};
    use gpui_kit::{Pixels, px};

    fn drag(was: &[f32], min: f32, edge: usize, by: f32) -> Vec<f32> {
        let was: Vec<Pixels> = was.iter().map(|w| px(*w)).collect();
        dragged(&was, &vec![px(min); was.len()], edge, px(by)).into_iter().map(|w| w.as_f32()).collect()
    }

    #[test]
    fn an_edge_moves_room_between_its_two_panes() {
        assert_eq!(drag(&[500., 500., 500.], 300., 0, 100.), [600., 400., 500.]);
        assert_eq!(drag(&[500., 500., 500.], 300., 1, -150.), [500., 350., 650.]);
    }

    #[test]
    fn panes_stop_at_their_smallest() {
        assert_eq!(drag(&[500., 500.], 300., 0, 900.), [700., 300.]);
        assert_eq!(drag(&[500., 500.], 300., 0, -900.), [300., 700.]);
        // No room for either to give: nothing moves.
        assert_eq!(drag(&[300., 300.], 300., 0, 50.), [300., 300.]);
        assert_eq!(drag(&[200., 200.], 300., 0, 50.), [200., 200.]);
    }

    #[test]
    fn shares_add_up_to_one() {
        assert_eq!(shares(&[px(600.), px(200.)]), [0.75, 0.25]);
        assert_eq!(shares(&[px(0.), px(0.)]), [0., 0.], "before the first layout");
    }
}
