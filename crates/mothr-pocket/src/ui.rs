//! What the screens are laid out with on top of `mothr-ui`: bars, rows and groups sized for a
//! finger.

use gpui_kit::component::{button::Button, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use mothr_ui::kit::icon;
use mothr_ui::tokens::{self, Palette, sz};

/// The height of the bar at the top of a screen.
pub const BAR: f32 = 54.;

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
    bar().h(sz(62.)).pl(sz(18.)).child(div().flex_1().text_size(sz(tokens::text::XXL)).font_weight(FontWeight::SEMIBOLD).child(title))
}

pub fn titles(title: impl Into<SharedString>, sub: Option<String>, pal: &Palette) -> Div {
    v_flex()
        .flex_1()
        .min_w_0()
        .child(div().truncate().text_size(sz(tokens::text::LG)).font_weight(FontWeight::SEMIBOLD).child(title.into()))
        .when_some(sub.filter(|s| !s.is_empty()), |d, s| d.child(div().truncate().text_size(sz(tokens::text::XS)).text_color(pal.text_faint).child(s)))
}

pub fn back() -> Stateful<Div> {
    icon_button("back", "arrow-left").on_click(|_, window, cx| crate::shell::back(window, cx))
}

/// A bare icon with room for a finger around it.
pub fn icon_button(id: impl Into<ElementId>, name: &'static str) -> Stateful<Div> {
    div()
        .id(id)
        .flex_none()
        .size(sz(42.))
        .flex()
        .items_center()
        .justify_center()
        .rounded(sz(tokens::radius::MD))
        .cursor_pointer()
        .active(|d| d.opacity(0.6))
        .child(icon(name).size(sz(20.)))
}

/// The body of a screen, scrolling, with its rows set in from the edges.
pub fn scroll(id: impl Into<ElementId>) -> Stateful<Div> {
    v_flex().id(id).flex_1().min_h_0().w_full().overflow_y_scroll()
}

/// Rows that belong together, on a surface of their own.
pub fn group(title: Option<&'static str>, rows: Vec<AnyElement>, pal: &Palette) -> Div {
    let n = rows.len();
    let line = pal.border;
    v_flex()
        .w_full()
        .gap(sz(6.))
        .when_some(title, |d, t| d.child(div().px(sz(4.)).text_size(sz(tokens::text::SM)).font_weight(FontWeight::MEDIUM).text_color(pal.text_muted).child(t)))
        .child(
            v_flex()
                .w_full()
                .rounded(sz(tokens::radius::LG))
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
        .min_h(sz(52.))
        .px(sz(14.))
        .py(sz(9.))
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

/// A quiet pill that opens something about a chat or changes how a new one starts.
pub fn chip(id: impl Into<ElementId>, icon_name: Option<&'static str>, label: impl Into<SharedString>, color: Hsla, pal: &Palette) -> Stateful<Div> {
    h_flex()
        .id(id)
        .flex_none()
        .h(sz(30.))
        .px(sz(10.))
        .gap(sz(6.))
        .items_center()
        .rounded_full()
        .border_1()
        .border_color(pal.border)
        .bg(pal.surface)
        .text_size(sz(tokens::text::SM))
        .text_color(color)
        .cursor_pointer()
        .active(|d| d.opacity(0.7))
        .when_some(icon_name, |d, n| d.child(icon(n).flex_none().size(sz(13.))))
        .child(div().max_w(sz(180.)).truncate().child(label.into()))
}

/// The one thing a screen is for.
pub fn big_button(id: impl Into<ElementId>, label: impl Into<SharedString>) -> Button {
    Button::new(id).h(sz(46.)).w_full().rounded(sz(tokens::radius::LG)).label(label)
}

/// Nothing hovers over a touch screen, but GPUI leaves the pointer where the last tap or scroll
/// was, so what is under it would stay lit until the next one. This moves the pointer off the
/// window after each. Put it once in the root.
pub fn clear_hover_after_touch() -> impl IntoElement {
    fn away(window: &mut Window, cx: &mut App) {
        window.defer(cx, |window, cx| {
            let position = point(px(-10_000.), px(-10_000.));
            window.dispatch_event(PlatformInput::MouseMove(MouseMoveEvent { position, pressed_button: None, modifiers: Modifiers::default() }), cx);
            window.refresh();
        });
    }
    canvas(
        |_, _, _| (),
        |_, _, window, _| {
            window.on_mouse_event(|_: &MouseUpEvent, phase, window, cx| {
                if phase == DispatchPhase::Bubble {
                    away(window, cx);
                }
            });
            window.on_mouse_event(|_: &ScrollEvent, phase, window, cx| {
                if phase == DispatchPhase::Bubble {
                    away(window, cx);
                }
            });
        },
    )
    .absolute()
    .size_0()
}
