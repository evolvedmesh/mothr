//! Small shared visual building blocks: icons, agent avatars, status dots, meters.

use gpui_kit::component::{ActiveTheme as _, Icon, IconNamed, h_flex, v_flex};
use gpui_kit::*;
use super::tokens::sz;
use gpui_kit::prelude::FluentBuilder as _;
use mothr_core::*;
use std::time::Duration;

/// Any Lucide icon by name (the app embeds the full catalog).
#[derive(Clone, Copy)]
pub struct Lucide(pub &'static str);

impl IconNamed for Lucide {
    fn path(self) -> SharedString {
        format!("icons/{}.svg", self.0).into()
    }
}

pub fn icon(name: &'static str) -> Icon {
    Icon::new(Lucide(name))
}

/// Icon by runtime name (design canvas); falls back to a dot.
pub fn icon_dyn(name: &str) -> Svg {
    svg().path(SharedString::from(format!("icons/{}.svg", name.trim().to_ascii_lowercase().replace(' ', "-"))))
}

pub fn hex(c: u32) -> Hsla {
    rgb(c).into()
}

pub fn rgba_u32(c: u32) -> Hsla {
    rgba(c).into()
}

pub fn agent_color(kind: AgentKind) -> Hsla {
    hex(kind.accent())
}

/// An agent's real logo (assets/logos), drawn in the current text color unless tinted.
#[derive(Clone, Copy)]
pub struct AgentLogo(pub AgentKind);

impl IconNamed for AgentLogo {
    fn path(self) -> SharedString {
        format!("logos/{}.svg", self.0.id()).into()
    }
}

pub fn agent_logo(kind: AgentKind) -> Icon {
    Icon::new(AgentLogo(kind))
}

/// Rounded square avatar with the agent's logo on a soft tile of its brand color.
pub fn agent_avatar(kind: AgentKind, size: f32) -> Div {
    let c = agent_color(kind);
    div()
        .flex_none()
        .size(sz(size))
        .rounded(sz(size * 0.3))
        .bg(c.opacity(0.14))
        .border_1()
        .border_color(c.opacity(0.30))
        .flex()
        .items_center()
        .justify_center()
        .child(agent_logo(kind).size(sz(size * 0.6)).text_color(c))
}

pub fn status_color(status: &SessionStatus, cx: &App) -> Hsla {
    let t = cx.theme();
    match status {
        SessionStatus::Working | SessionStatus::Starting => t.primary,
        SessionStatus::NeedsInput => hex(0xF59E0B),
        SessionStatus::Error(_) => t.danger,
        SessionStatus::Idle => t.success,
        SessionStatus::Ended => t.muted_foreground.opacity(0.5),
    }
}

/// A small status dot; pulses while the agent works or waits on the user.
pub fn status_dot(id: impl Into<ElementId>, status: &SessionStatus, cx: &App) -> AnyElement {
    let color = status_color(status, cx);
    let dot = div().size(sz(7.)).rounded_full().bg(color);
    match status {
        SessionStatus::Working | SessionStatus::Starting | SessionStatus::NeedsInput => dot
            .with_animation(
                id,
                Animation::new(Duration::from_millis(1400)).repeat().with_easing(pulsating_between(0.35, 1.0)),
                |d, t| d.opacity(t),
            )
            .into_any_element(),
        _ => dot.into_any_element(),
    }
}

/// Three dots that light up one after another: an agent is at work.
pub fn working_dots(id: &str, color: Hsla) -> Div {
    h_flex().flex_none().gap(sz(3.)).items_center().children((0..3).map(|i| {
        div().size(sz(5.)).rounded_full().bg(color).with_animation(
            ElementId::Name(format!("{id}-dot-{i}").into()),
            Animation::new(Duration::from_millis(1200)).repeat(),
            move |d, t| {
                let phase = (t - i as f32 * 0.16).rem_euclid(1.0);
                d.opacity(0.28 + 0.72 * (0.5 - 0.5 * (phase * std::f32::consts::TAU).cos()))
            },
        )
    }))
}

/// "0:42", "12:05", "1:02:09".
pub fn clock(elapsed: Duration) -> String {
    let secs = elapsed.as_secs();
    match secs / 3600 {
        0 => format!("{}:{:02}", secs / 60, secs % 60),
        h => format!("{h}:{:02}:{:02}", secs / 60 % 60, secs % 60),
    }
}

/// A chat's state as a pill. Live and attention states are tinted (with `elapsed` as the
/// turn's running time); Ready and Ended stay quiet. `short` keeps only the mark, for tight
/// headers: the label moves to a tooltip.
pub fn status_pill(id: &str, status: &SessionStatus, elapsed: Option<Duration>, short: bool, cx: &App) -> Stateful<Div> {
    let pal = super::tokens::p(cx);
    let tint = match status {
        SessionStatus::Working | SessionStatus::Starting => Some(pal.brand),
        SessionStatus::NeedsInput => Some(pal.warning),
        SessionStatus::Error(_) => Some(pal.danger),
        SessionStatus::Idle | SessionStatus::Ended => None,
    };
    let mark = match status {
        SessionStatus::Working | SessionStatus::Starting => working_dots(id, pal.brand).into_any_element(),
        _ => status_dot(ElementId::Name(format!("{id}-mark").into()), status, cx),
    };
    h_flex()
        .id(ElementId::Name(format!("{id}-pill").into()))
        .flex_none()
        .h(sz(32.))
        .px(sz(if short { 10. } else { 12. }))
        .gap(sz(7.))
        .items_center()
        .rounded_full()
        .map(|d| match tint {
            // A phone's chips are fills without an outline, so the one with a state stands out.
            _ if super::tokens::touch() => d.h(sz(34.)).bg(tint.map_or(pal.surface_hover, |c| c.opacity(0.13))),
            _ => d.border_1().border_color(tint.map_or(pal.border, |c| c.opacity(0.32))).when_some(tint, |d, c| d.bg(c.opacity(0.11))),
        })
        .text_size(sz(super::tokens::text::SM))
        .font_weight(FontWeight::MEDIUM)
        .text_color(tint.unwrap_or(pal.text_muted))
        .child(mark)
        .when(short, |d| {
            let label = status.label().to_string();
            d.tooltip(move |window, cx| gpui_kit::component::tooltip::Tooltip::new(label.clone()).build(window, cx))
        })
        .when(!short, |d| d.child(status.label().to_string()))
        .when_some(elapsed, |d, e| {
            d.child(div().w(px(1.)).h(sz(12.)).bg(tint.unwrap_or(pal.border_strong).opacity(0.35)))
                .child(div().font_family(super::tokens::FONT_MONO).font_weight(FontWeight::NORMAL).text_color(pal.text_muted).child(clock(e)))
        })
}

pub fn level_color(level: UsageLevel, cx: &App) -> Hsla {
    match level {
        UsageLevel::Ok => cx.theme().success,
        UsageLevel::Warn => hex(0xF59E0B),
        UsageLevel::Critical | UsageLevel::Exhausted => cx.theme().danger,
    }
}

/// Thin horizontal meter.
pub fn meter(fraction: f32, color: Hsla, cx: &App) -> Div {
    let f = fraction.clamp(0.0, 1.0);
    div()
        .h(sz(if super::tokens::touch() { 7. } else { 5. }))
        .w_full()
        .rounded_full()
        .bg(cx.theme().muted)
        .overflow_hidden()
        .child(div().h_full().rounded_full().bg(color).w(relative(f.max(0.015))))
}

pub fn relative_time(t: chrono::DateTime<chrono::Utc>) -> String {
    let secs = (chrono::Utc::now() - t).num_seconds().max(0);
    match secs {
        0..=59 => "now".into(),
        60..=3599 => format!("{}m", secs / 60),
        3600..=86_399 => format!("{}h", secs / 3600),
        86_400..=604_799 => format!("{}d", secs / 86_400),
        _ => t.with_timezone(&chrono::Local).format("%b %d").to_string(),
    }
}

/// A section label (small caps style).
pub fn section_label(text: impl Into<SharedString>, cx: &App) -> Div {
    div()
        .text_size(super::tokens::fine())
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(cx.theme().muted_foreground)
        .child(text.into())
}

/// Text with highlighted char indices (fuzzy matches).
pub fn highlighted(text: &str, indices: &[u32], base: Hsla, hi: Hsla) -> Div {
    let mut row = h_flex().min_w_0().overflow_hidden();
    let mut run = String::new();
    let mut run_hi = false;
    let flush = |row: Div, run: &mut String, is_hi: bool, last: bool| -> Div {
        if run.is_empty() {
            return row;
        }
        let t = std::mem::take(run);
        row.child(
            div()
                // What doesn't fit ends in an ellipsis.
                .map(|d| if last { d.min_w_0().truncate() } else { d.flex_none() })
                .text_color(if is_hi { hi } else { base })
                .when(is_hi, |d| d.font_weight(FontWeight::SEMIBOLD))
                .child(t),
        )
    };
    for (i, ch) in text.chars().enumerate() {
        let h = indices.contains(&(i as u32));
        if h != run_hi {
            row = flush(row, &mut run, run_hi, false);
            run_hi = h;
        }
        run.push(ch);
    }
    flush(row, &mut run, run_hi, true)
}

/// Fade+slide-in wrapper for newly mounted content.
pub fn appear(id: impl Into<ElementId>, el: impl IntoElement + 'static) -> impl IntoElement {
    div().child(el).with_animation(
        id,
        Animation::new(Duration::from_millis(220)).with_easing(ease_out_quint()),
        |d, t| d.opacity(t).mt(sz((1.0 - t) * 6.0)),
    )
}

pub fn kbd_hint(text: &'static str, cx: &App) -> Div {
    div()
        .px(sz(5.))
        .py(sz(1.))
        .rounded(sz(4.))
        .border_1()
        .border_color(cx.theme().border)
        .text_size(super::tokens::fine())
        .text_color(cx.theme().muted_foreground)
        .child(text)
}

pub fn empty_state(icon_name: &'static str, title: &'static str, body: impl Into<SharedString>, cx: &App) -> Div {
    v_flex()
        .items_center()
        .gap_2()
        .p_6()
        .child(
            div()
                .size(sz(44.))
                .rounded(sz(12.))
                .bg(cx.theme().muted)
                .flex()
                .items_center()
                .justify_center()
                .child(icon(icon_name).size(sz(22.)).text_color(cx.theme().muted_foreground)),
        )
        .child(div().font_weight(FontWeight::SEMIBOLD).child(title))
        .child(div().text_size(super::tokens::plain()).text_color(cx.theme().muted_foreground).text_center().child(body.into()))
}

/// Mothr's mark: the app icon, a dark rounded tile with the "M" monogram and its violet dot. The
/// tile is the same in both appearances; in dark mode a hairline keeps its edge from melting into
/// the chrome.
pub fn logo_mark(size: f32, pal: &super::tokens::Palette) -> Div {
    // The icon's tile fills 824 of its 1024 px canvas (apps/desktop/macos/icon.svg).
    const TILE: f32 = 824. / 1024.;
    let full = size / TILE;
    div()
        .flex_none()
        .relative()
        .size(sz(size))
        .child(img("mothr.svg").absolute().left(sz((size - full) / 2.)).top(sz((size - full) / 2.)).size(sz(full)))
        .child(div().absolute().size_full().rounded(sz(size * 0.225)).border_1().border_color(if pal.dark { pal.border_strong } else { pal.text.opacity(0.0) }))
}

/// The track behind a set of [`segment`]s.
pub fn segment_track(pal: &super::tokens::Palette) -> Div {
    h_flex().flex_none().p(sz(2.)).gap(sz(2.)).rounded(sz(super::tokens::radius::MD)).bg(pal.surface_hover)
}

/// One option of a segmented control.
pub fn segment(id: impl Into<ElementId>, label: impl Into<SharedString>, active: bool, pal: &super::tokens::Palette) -> Stateful<Div> {
    let pal = *pal;
    div()
        .id(id)
        .h(sz(if super::tokens::touch() { 32. } else { 24. }))
        .px(sz(if super::tokens::touch() { 13. } else { 10. }))
        .flex()
        .items_center()
        .rounded(sz(super::tokens::radius::SM))
        .text_size(sz(super::tokens::text::SM))
        .cursor_pointer()
        .when(active, |d| d.bg(pal.surface).text_color(pal.text).font_weight(FontWeight::MEDIUM).shadow(super::tokens::shadow_sm(&pal)))
        .when(!active, |d| d.text_color(pal.text_muted).hover(move |d| d.text_color(pal.text)))
        .child(label.into())
}

/// A softly pulsing status dot.
pub fn pulse_dot(id: &'static str, color: Hsla) -> impl IntoElement {
    div().flex_none().size(sz(7.)).rounded_full().bg(color).with_animation(
        id,
        Animation::new(std::time::Duration::from_millis(1400)).repeat().with_easing(pulsating_between(0.35, 1.0)),
        |d, t| d.opacity(t),
    )
}

/// The small "skill" tag on slash commands that come from Mothr's skill library.
pub fn skill_tag(pal: &super::tokens::Palette) -> Div {
    div()
        .flex_none()
        .px(sz(5.))
        .h(sz(16.))
        .flex()
        .items_center()
        .rounded(sz(super::tokens::radius::XS))
        .border_1()
        .border_color(pal.border_strong)
        .text_size(sz(10.5))
        .text_color(pal.text_faint)
        .child("skill")
}

/// Slash commands matching `query`: prefix matches first, then substring matches.
pub fn rank_commands(commands: &[CommandInfo], query: &str) -> Vec<CommandInfo> {
    let q = query.to_ascii_lowercase();
    let mut prefix: Vec<CommandInfo> = vec![];
    let mut contains: Vec<CommandInfo> = vec![];
    for c in commands {
        let n = c.name.to_ascii_lowercase();
        if n.starts_with(&q) {
            prefix.push(c.clone());
        } else if !q.is_empty() && (n.contains(&q) || c.description.as_deref().is_some_and(|d| d.to_ascii_lowercase().contains(&q))) {
            contains.push(c.clone());
        }
    }
    prefix.sort_by_key(|c| c.name.len());
    prefix.extend(contains);
    prefix.truncate(8);
    prefix
}

/// Controls the desktop keeps small, large enough for a finger on a touch screen.
pub trait Tappable {
    fn tappable(self) -> Self;
}

impl Tappable for gpui_kit::component::button::Button {
    fn tappable(self) -> Self {
        use gpui_kit::component::Sizable as _;
        // The label takes its size from the button's, the rest from here.
        if super::tokens::touch() { self.large().h(sz(40.)).min_w(sz(40.)).px(sz(12.)).rounded(sz(super::tokens::radius::LG)) } else { self }
    }
}

/// What is typed into a field reads like the messages around it. The component library sets fields
/// a size smaller than the rest of the text.
impl Tappable for gpui_kit::component::input::Input {
    fn tappable(self) -> Self {
        if super::tokens::touch() {
            // Its own `h` is for text of several lines only.
            Styled::h(self, sz(46.)).px(sz(14.)).rounded(sz(super::tokens::radius::LG)).text_size(sz(super::tokens::text::READ)).line_height(sz(20.))
        } else {
            self
        }
    }
}

impl Tappable for gpui_kit::component::input::Textarea {
    fn tappable(self) -> Self {
        if super::tokens::touch() { self.text_size(sz(super::tokens::text::READ)).line_height(sz(20.)) } else { self }
    }
}

/// The picture of a button in a bar: larger where a finger has to find it.
pub fn glyph(name: &'static str) -> gpui_kit::component::Icon {
    let i = icon(name);
    if super::tokens::touch() { i.size(sz(19.)) } else { i }
}

#[cfg(test)]
mod tests {
    // Not `super::*`: GPUI's `test` attribute would shadow the standard one.
    use super::clock;
    use std::time::Duration;

    #[test]
    fn clock_shows_hours_only_when_there_are_some() {
        assert_eq!(clock(Duration::from_secs(4)), "0:04");
        assert_eq!(clock(Duration::from_secs(725)), "12:05");
        assert_eq!(clock(Duration::from_secs(3729)), "1:02:09");
    }
}
