//! What messages are made of: Markdown the way chats show it, code blocks with a copy button,
//! pictures, file chips and the small actions under a message.

use super::host::Picture;
use super::kit::*;
use super::menus;
use super::tokens::{self, sz};
use gpui_kit::component::{ActiveTheme as _, h_flex, menu::ContextMenuExt as _, tooltip::Tooltip};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use mothr_core::*;
use std::time::Duration;
use web_time::Instant;


/// How streamed agent text comes in: each chunk's words light up a few milliseconds apart and
/// reach full color over 320 ms (DESIGN.md's slowest step), so a reply flows in instead of
/// popping onto the screen a chunk at a time.
pub fn stream_motion() -> gpui_kit::component::text::TextViewMotion {
    gpui_kit::component::text::TextViewMotion::default()
        .with_stream_fade(Duration::from_millis(320))
        .with_stream_fade_stagger(Duration::from_millis(12))
        .with_stream_fade_easing(gpui_kit::base::Easing::EaseOut)
}

/// When a running turn began, going by the last message sent into it.
pub fn turn_started(s: &SessionState) -> Option<Instant> {
    if !matches!(s.meta.status, SessionStatus::Working | SessionStatus::NeedsInput) {
        return None;
    }
    let sent = s.entries.iter().rev().find_map(|e| match e {
        Entry::User { at, .. } => Some(*at),
        _ => None,
    });
    let ago = sent.and_then(|at| (chrono::Utc::now() - at).to_std().ok()).unwrap_or_default();
    Some(Instant::now().checked_sub(ago).unwrap_or_else(Instant::now))
}

pub fn shimmer_text(text: &'static str, id: impl Into<ElementId>, cx: &App) -> impl IntoElement {
    div()
        .text_size(tokens::plain())
        .text_color(cx.theme().muted_foreground)
        .child(text)
        .with_animation(id, Animation::new(Duration::from_millis(1600)).repeat().with_easing(pulsating_between(0.45, 1.0)), |d, t| d.opacity(t))
}

pub fn file_chip(path: &std::path::Path, cx: &App) -> impl IntoElement + use<> {
    let theme = cx.theme();
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let image = mime_for(path).is_some_and(|m| m.starts_with("image/"));
    h_flex()
        .gap_1()
        .px_2()
        .py(sz(3.))
        .rounded(sz(6.))
        .border_1()
        .border_color(theme.border)
        .text_size(tokens::fine())
        .items_center()
        .child(icon(if image { "image" } else { "file" }).size(sz(12.)).text_color(theme.muted_foreground))
        .child(name)
}

pub fn is_image(p: &std::path::Path) -> bool {
    mime_for(p).is_some_and(|m| m.starts_with("image/"))
}

/// A rounded, clickable image preview that fits within `max_w` × `max_h`; click opens it in
/// Mothr's image viewer. `path` names the picture for the viewer, `picture` is what to draw.
pub fn image_view(path: &std::path::Path, picture: &Picture, id: String, max_w: f32, max_h: f32, cx: &App) -> impl IntoElement + use<> {
    let theme = cx.theme();
    let open = path.to_path_buf();
    let (menu_path, menu_picture) = (path.to_path_buf(), picture.clone());
    let note = |text: String| div().p_2().text_size(tokens::fine()).text_color(theme.muted_foreground).child(text).into_any_element();
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    div()
        .id(ElementId::Name(id.into()))
        .rounded(sz(tokens::radius::MD))
        .border_1()
        .border_color(theme.border)
        .overflow_hidden()
        .cursor_pointer()
        .on_click(move |_, window, cx| window.dispatch_action(Box::new(super::lightbox::ViewImage { path: open.clone() }), cx))
        .child(match (picture, picture.source()) {
            (_, Some(source)) => img(source)
                .max_w(sz(max_w))
                .max_h(sz(max_h))
                .object_fit(ObjectFit::Contain)
                .with_fallback(move || div().p_2().text_size(tokens::fine()).child(format!("Can't preview {name}")).into_any_element())
                .into_any_element(),
            (Picture::Loading, None) => note("Loading image…".into()),
            (_, None) => note(format!("Can't preview {name}")),
        })
        .context_menu(move |m, _, _| menus::image_items(m, &menu_path, &menu_picture, true))
}

pub fn mime_for(p: &std::path::Path) -> Option<String> {
    let ext = p.extension()?.to_str()?.to_ascii_lowercase();
    Some(
        match ext.as_str() {
            "png" => "image/png",
            "jpg" | "jpeg" => "image/jpeg",
            "gif" => "image/gif",
            "webp" => "image/webp",
            "pdf" => "application/pdf",
            _ => "text/plain",
        }
        .into(),
    )
}

/// Markdown with every single newline kept as a line break, the way chat apps show it. Markdown
/// itself folds a newline inside a paragraph into a space, which turns a list of short lines into
/// one long line. Code fences keep their text as it is. Only the text before a newline decides
/// whether it gets the break (two spaces), so a reply that is still streaming only grows at its end.
pub fn soft_breaks(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + text.len() / 16);
    let mut fenced = false;
    let mut rest = text;
    while let Some(end) = rest.find('\n') {
        let line = rest[..end].strip_suffix('\r').unwrap_or(&rest[..end]);
        let marker = line.trim_start().starts_with("```") || line.trim_start().starts_with("~~~");
        if marker {
            fenced = !fenced;
        }
        out.push_str(line);
        if !fenced && !marker && !line.trim().is_empty() && !line.ends_with("  ") {
            out.push_str("  ");
        }
        out.push('\n');
        rest = &rest[end + 1..];
    }
    out.push_str(rest);
    out
}

/// Markdown styling for agent replies: comfortable rhythm and framed code blocks.
pub fn markdown_style(cx: &App) -> gpui_kit::component::text::TextViewStyle {
    let pal = tokens::p(cx);
    // The top padding leaves room for the language label and the copy button.
    let code = StyleRefinement::default()
        .bg(pal.code_bg)
        .border_color(pal.border)
        .rounded(sz(tokens::radius::MD))
        .pt(sz(28.));
    gpui_kit::component::text::TextViewStyle {
        paragraph_gap: rems(0.8),
        highlight_theme: cx.theme().highlight_theme.clone(),
        code_block: code,
        ..Default::default()
    }
}

/// How long a copy button shows its check.
const COPIED_FOR: Duration = Duration::from_millis(1500);

/// The corner of a fenced code block: its language, and a copy button that appears while the
/// message is hovered (`group`) and turns into a check for a moment once it has copied the code,
/// without the fence.
pub fn code_block_actions(group: SharedString) -> impl Fn(&gpui_kit::base::text::CodeBlock, &mut Window, &mut App) -> Div + Send + Sync + 'static {
    move |block, window, cx| {
        let pal = tokens::p(cx);
        let code = block.code();
        let key = format!("copy-code-{group}-{}", block.span.map_or(0, |s| s.start));
        let copied = window.use_keyed_state(ElementId::Name(key.clone().into()), cx, |_, _| false);
        let done = *copied.read(cx);
        let button = div()
            .id(ElementId::Name(key.clone().into()))
            .size(sz(24.))
            .flex()
            .items_center()
            .justify_center()
            .rounded(sz(tokens::radius::SM))
            .cursor_pointer()
            .tooltip(move |window, cx| Tooltip::new(if done { "Copied" } else { "Copy code" }).build(window, cx))
            .on_click(move |_, window, cx| {
                menus::write_clipboard(&code, cx);
                copied.update(cx, |c, cx| {
                    *c = true;
                    cx.notify();
                });
                let copied = copied.clone();
                window
                    .spawn(cx, async move |cx| {
                        cx.background_executor().timer(COPIED_FOR).await;
                        copied.update(cx, |c, cx| {
                            *c = false;
                            cx.notify();
                        });
                    })
                    .detach();
            });
        let button = if done {
            button.child(
                div()
                    .child(icon("check").size(sz(14.)).text_color(pal.success))
                    .with_animation(
                        ElementId::Name(format!("{key}-in").into()),
                        Animation::new(tokens::motion::FAST).with_easing(ease_out_quint()),
                        |d, t| d.opacity(t),
                    ),
            )
        } else {
            button
                .text_color(pal.text_faint)
                .hover(move |d| d.bg(pal.surface_hover).text_color(pal.text))
                .when(!tokens::touch(), |d| d.invisible().group_hover(group.clone(), |d| d.visible()))
                .child(icon("copy").size(sz(14.)))
        };
        // Out of flow, so the library's own backing for this corner collapses to nothing and
        // the block's background shows through.
        h_flex()
            .absolute()
            .top_0()
            .right_0()
            .gap(sz(4.))
            .items_center()
            .children(block.lang().filter(|l| !l.is_empty()).map(|lang| {
                div().font_family(tokens::FONT_UI).text_size(tokens::note()).text_color(pal.text_faint).child(lang)
            }))
            .child(button)
    }
}

/// The row of [`msg_action`]s under a message: there on hover, or always where nothing hovers.
pub fn msg_actions(group: SharedString) -> Div {
    // A finger's larger targets hang out, so the pictures in them line up with the text.
    h_flex().gap(sz(2.)).map(|d| if tokens::touch() { d.mx(sz(-8.)) } else { d.invisible().group_hover(group, |d| d.visible()) })
}

/// Small icon button shown under a message.
pub fn msg_action(id: ElementId, icon_name: &'static str, tip: &'static str, pal: &tokens::Palette) -> Stateful<Div> {
    let pal = *pal;
    div()
        .id(id)
        .size(sz(if tokens::touch() { 32. } else { 28. }))
        .flex()
        .items_center()
        .justify_center()
        .rounded(sz(tokens::radius::MD))
        .text_color(pal.text_faint)
        .cursor_pointer()
        .hover(move |d| d.bg(pal.surface_hover).text_color(pal.text))
        .tooltip(move |window, cx| Tooltip::new(tip).build(window, cx))
        .child(icon(icon_name).size(sz(15.)))
}

#[cfg(test)]
mod tests {
    use super::soft_breaks;

    #[test]
    fn a_single_newline_becomes_a_line_break() {
        assert_eq!(soft_breaks("1\n2\n3"), "1  \n2  \n3");
        assert_eq!(soft_breaks("one\n\ntwo"), "one  \n\ntwo");
    }

    #[test]
    fn code_fences_keep_their_text() {
        let text = "intro\n```py\nx = 1\ny = 2\n```\nafter\nlast";
        assert_eq!(soft_breaks(text), "intro  \n```py\nx = 1\ny = 2\n```\nafter  \nlast");
    }

    #[test]
    fn a_growing_reply_only_grows_at_its_end() {
        let full = "a\nb\n```\nc\n```\nd\n";
        let whole = soft_breaks(full);
        for end in 0..=full.len() {
            let head = soft_breaks(&full[..end]);
            assert!(whole.starts_with(&head), "cut at {end}: {head:?} vs {whole:?}");
        }
    }

    #[test]
    fn breaks_are_not_added_twice() {
        assert_eq!(soft_breaks("a  \nb\r\nc"), "a  \nb  \nc");
    }

}
