//! What the screens are laid out with on top of `mothr-ui`: bars, rows and groups sized for a
//! finger.

use gpui_kit::component::{Sizable as _, WindowExt as _, button::Button, h_flex, input::{AnyInputState, Input, InputState}, switch::Switch, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use mothr_ui::kit::{Tappable as _, icon};
use mothr_ui::tokens::{self, Palette, sz};

/// The height of the bar at the top of a screen.
pub const BAR: f32 = 56.;

/// The bar at the top of a screen. The screen's own padding keeps it clear of the status bar.
pub fn bar() -> Div {
    h_flex().flex_none().w_full().h(sz(BAR)).pl(sz(6.)).pr(sz(8.)).gap(sz(2.)).items_center()
}

/// The bar of a screen that was opened from another: a way back, and what it is.
pub fn title_bar(title: impl Into<SharedString>, sub: Option<String>, pal: &Palette) -> Div {
    bar().border_b_1().border_color(pal.border).child(back()).child(titles(title, sub, pal))
}

/// The bar of a tab: its name, large.
pub fn tab_bar(title: &'static str) -> Div {
    bar().h(sz(64.)).pl(sz(18.)).child(div().flex_1().text_size(sz(tokens::text::XXL)).font_weight(FontWeight::BOLD).child(title))
}

pub fn titles(title: impl Into<SharedString>, sub: Option<String>, pal: &Palette) -> Div {
    v_flex()
        .flex_1()
        .min_w_0()
        .child(div().truncate().text_size(sz(tokens::text::LG)).font_weight(FontWeight::SEMIBOLD).child(title.into()))
        .when_some(sub.filter(|s| !s.is_empty()), |d, s| d.child(div().truncate().text_size(sz(tokens::text::SM)).text_color(pal.text_muted).child(s)))
}

pub fn back() -> Stateful<Div> {
    icon_button("back", "arrow-left").on_click(|_, window, cx| crate::shell::back(window, cx))
}

/// A bare icon with room for a finger around it.
pub fn icon_button(id: impl Into<ElementId>, name: &'static str) -> Stateful<Div> {
    div()
        .id(id)
        .flex_none()
        .size(sz(44.))
        .flex()
        .items_center()
        .justify_center()
        .rounded_full()
        .cursor_pointer()
        .active(|d| d.opacity(0.5))
        .child(icon(name).size(sz(21.)))
}

/// A field that filters what is under it.
pub fn search_field(state: &Entity<InputState>, pal: &Palette) -> Input {
    let field = Input::new(state)
        .tappable()
        .cleanable(true)
        .prefix(icon("search").size(sz(17.)).text_color(pal.text_faint))
        .appearance(false)
        .rounded_full()
        .bg(pal.border.opacity(if pal.dark { 1. } else { 0.75 }));
    Styled::h(field, sz(42.))
}

/// The body of a screen, scrolling, with its rows set in from the edges.
pub fn scroll(id: impl Into<ElementId>) -> Stateful<Div> {
    v_flex().id(id).flex_1().min_h_0().w_full().overflow_y_scroll()
}

/// What the rows under it have in common.
pub fn heading(text: &'static str, pal: &Palette) -> Div {
    div().px(sz(18.)).pt(sz(20.)).pb(sz(6.)).text_size(sz(tokens::text::BASE)).font_weight(FontWeight::SEMIBOLD).text_color(pal.text_muted).child(text)
}

/// Rows that belong together, on a surface of their own.
pub fn group(title: Option<&'static str>, rows: Vec<AnyElement>, pal: &Palette) -> Div {
    let n = rows.len();
    let line = pal.border;
    v_flex()
        .w_full()
        .gap(sz(8.))
        .when_some(title, |d, t| d.child(div().px(sz(6.)).text_size(sz(tokens::text::BASE)).font_weight(FontWeight::SEMIBOLD).text_color(pal.text_muted).child(t)))
        .child(
            v_flex()
                .w_full()
                .rounded(sz(tokens::radius::XL))
                .border_1()
                .border_color(pal.border)
                .bg(pal.surface)
                .overflow_hidden()
                .children(rows.into_iter().enumerate().map(|(i, r)| div().w_full().when(i + 1 < n, |d| d.border_b_1().border_color(line)).child(r))),
        )
}

/// One row of a [`group`]: an icon, what it is, and what stands at its end.
pub fn row(id: impl Into<ElementId>, icon_name: Option<&'static str>, title: impl Into<SharedString>, sub: Option<String>, pal: &Palette) -> Stateful<Div> {
    let faint = pal.text_muted;
    h_flex()
        .id(id)
        .w_full()
        .min_h(sz(54.))
        .px(sz(16.))
        .py(sz(10.))
        .gap(sz(12.))
        .items_center()
        .when_some(icon_name, |d, n| d.child(icon(n).flex_none().size(sz(18.)).text_color(faint)))
        .child(
            v_flex()
                .flex_1()
                .min_w_0()
                .child(div().text_size(sz(tokens::text::READ)).child(title.into()))
                .when_some(sub, |d, s| d.child(div().text_size(sz(tokens::text::SM)).text_color(pal.text_muted).child(s))),
        )
}

/// A row that opens something.
pub fn link_row(id: impl Into<ElementId>, icon_name: Option<&'static str>, title: impl Into<SharedString>, sub: Option<String>, pal: &Palette, on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> Stateful<Div> {
    let hover = pal.surface_hover;
    row(id, icon_name, title, sub, pal)
        .cursor_pointer()
        .hover(move |d| d.bg(hover))
        .active(move |d| d.bg(hover))
        .on_click(on_click)
        .child(icon("chevron-right").flex_none().size(sz(16.)).text_color(pal.text_faint))
}

/// A row with a switch; the whole row takes the tap.
pub fn toggle(id: &'static str, icon_name: impl Into<Option<&'static str>>, title: &'static str, sub: &'static str, on: bool, pal: &Palette, set: impl Fn(bool, &mut Window, &mut App) + 'static) -> AnyElement {
    row(id, icon_name.into(), title, Some(sub.into()), pal)
        .cursor_pointer()
        .on_click(move |_, window, cx| {
            set(!on, window, cx);
            window.refresh();
        })
        .child(Switch::new(SharedString::from(format!("{id}-switch"))).checked(on))
        .into_any_element()
}

/// A quiet pill that opens something about a chat or changes how a new one starts.
pub fn chip(id: impl Into<ElementId>, icon_name: Option<&'static str>, label: impl Into<SharedString>, color: Hsla, pal: &Palette) -> Stateful<Div> {
    h_flex()
        .id(id)
        .flex_none()
        .h(sz(34.))
        .px(sz(13.))
        .gap(sz(7.))
        .items_center()
        .rounded_full()
        .bg(pal.surface_hover)
        .text_size(sz(tokens::text::SM))
        .font_weight(FontWeight::MEDIUM)
        .text_color(color)
        .cursor_pointer()
        .active(|d| d.opacity(0.7))
        .when_some(icon_name, |d, n| d.child(icon(n).flex_none().size(sz(15.))))
        .child(div().max_w(sz(180.)).truncate().child(label.into()))
}

/// The one thing a screen is for.
pub fn big_button(id: impl Into<ElementId>, label: impl Into<SharedString>) -> Button {
    Button::new(id).large().h(sz(48.)).w_full().rounded(sz(tokens::radius::XL)).label(label)
}

/// Nothing hovers over a touch screen, but GPUI leaves the pointer where the last tap or scroll
/// was, so what is under it would stay lit until the next one. This moves the pointer off the
/// window after each. Put it once in the root.
///
/// What scrolls is drawn again anyway, after this, so only a tap has the window redrawn: redrawing
/// all of it for every step of a scroll is what made scrolling stutter.
pub fn clear_hover_after_touch() -> impl IntoElement {
    fn away(redraw: bool, window: &mut Window, cx: &mut App) {
        window.defer(cx, move |window, cx| {
            let position = point(px(-10_000.), px(-10_000.));
            window.dispatch_event(PlatformInput::MouseMove(MouseMoveEvent { position, pressed_button: None, modifiers: Modifiers::default() }), cx);
            if redraw {
                window.refresh();
            }
        });
    }
    canvas(
        |_, _, _| (),
        |_, _, window, _| {
            window.on_mouse_event(|_: &MouseUpEvent, phase, window, cx| {
                if phase == DispatchPhase::Bubble {
                    away(true, window, cx);
                }
            });
            window.on_mouse_event(|_: &ScrollEvent, phase, window, cx| {
                if phase == DispatchPhase::Bubble {
                    away(false, window, cx);
                }
            });
        },
    )
    .absolute()
    .size_0()
}

/// How far a finger that holds a word has to go before that is meant to select more.
const HOLD_SLOP: f64 = 14.;

/// Finish what the toolkit starts when a finger rests on text: a tick when it takes hold, the word
/// whole although no finger rests perfectly still, and the word also when the finger is on the second half of its last letter. That is nearest to the gap after
/// the word, which the toolkit takes for a press on the space there. Put it once in the root.
pub fn hold_to_select() -> impl IntoElement {
    canvas(
        |_, _, _| (),
        |_, _, window, _| {
            window.on_mouse_event(|ev: &LongPressEvent, phase, window, cx| {
                if phase != DispatchPhase::Capture {
                    return;
                }
                if ev.phase == TouchPhase::Moved && (ev.position - ev.start_position).magnitude() < HOLD_SLOP {
                    cx.stop_propagation();
                }
                if ev.phase != TouchPhase::Started {
                    return;
                }
                let at = ev.start_position;
                // Once the field under the finger has had it.
                window.defer(cx, move |window, cx| {
                    if let Some(on) = last_letter(at, window, cx) {
                        let again = LongPressEvent { phase: TouchPhase::Started, start_position: on, position: on };
                        window.dispatch_event(PlatformInput::LongPress(again), cx);
                    }
                    let holds = window.focused_input(cx).is_some() || !gpui_kit::base::TextSelection::selected_text(window, cx).is_empty();
                    if holds {
                        crate::platform::platform(cx).haptic(crate::platform::Haptic::Tick);
                    }
                });
            });
        },
    )
    .absolute()
    .size_0()
}

/// The middle of the letter before the caret of the focused field, when a word ends there and
/// `at` is on that letter.
fn last_letter(at: Point<Pixels>, window: &mut Window, cx: &mut App) -> Option<Point<Pixels>> {
    let (text, caret, bounds) = match window.focused_input(cx)? {
        AnyInputState::Input(i) => letter_before(i.read(cx)),
        AnyInputState::Textarea(i) => letter_before(i.read(cx)),
        AnyInputState::Editor(i) => letter_before(i.read(cx)),
        AnyInputState::Otp(_) => return None,
    }?;
    let near = bounds.dilate(px(6.));
    (ends_word(&text, caret) && near.contains(&at)).then(|| bounds.center())
}

/// The text of a field with nothing selected, where its caret is, and the letter before that.
fn letter_before<M: gpui_kit::base::input::InputModeKind>(field: &gpui_kit::base::input::InputBaseState<M>) -> Option<(String, usize, Bounds<Pixels>)> {
    let caret = field.cursor();
    if !field.selected_range().is_empty() {
        return None;
    }
    let text = field.value().to_string();
    let letter = text.get(..caret)?.chars().next_back()?;
    let bounds = field.range_to_bounds(&(caret - letter.len_utf8()..caret))?;
    Some((text, caret, bounds))
}

/// Whether a word ends at `caret`: a letter before it and none after.
fn ends_word(text: &str, caret: usize) -> bool {
    let word = |c: char| c.is_alphanumeric() || c == '_';
    let (Some(before), Some(after)) = (text.get(..caret), text.get(caret..)) else { return false };
    before.chars().next_back().is_some_and(word) && !after.chars().next().is_some_and(word)
}

#[cfg(test)]
mod tests {
    use super::ends_word;

    #[test]
    fn a_word_ends_after_its_last_letter_only() {
        let text = "a quick, fox";
        assert!(ends_word(text, 1));
        assert!(!ends_word(text, 0));
        assert!(!ends_word(text, 2));
        assert!(!ends_word(text, 4));
        assert!(ends_word(text, 7));
        assert!(!ends_word(text, 8));
        assert!(ends_word(text, text.len()));
        assert!(!ends_word("é", 1));
        assert!(!ends_word("", 0));
    }
}
