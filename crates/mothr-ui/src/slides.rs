//! A slide deck drawn natively: every slide is laid out from its Markdown at any width.

use super::host::Picture;
use super::tokens;
use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::*;
use mothr_artifacts::md::{Block, Span};
use mothr_artifacts::slides::Slide;

/// Finds a slide's picture by the address in its Markdown.
pub type Pictures<'a> = &'a dyn Fn(&str) -> Picture;

/// One slide as an element `w` pixels wide at 16:9. Sizes follow the width, so the stage and the
/// thumbnails are the same drawing at two scales.
pub fn slide_view(slide: &Slide, w: f32, picture: Pictures, pal: &tokens::Palette) -> Div {
    let k = w / 960.;
    let cover = slide.is_title_slide();
    let mut col = v_flex()
        .flex_none()
        .w(px(w))
        .h(px(w * 9. / 16.))
        .overflow_hidden()
        .bg(pal.surface)
        .text_color(pal.text)
        .px(px(70. * k))
        .py(px(52. * k))
        .gap(px(10. * k));
    if cover {
        col = col.justify_center().items_center().text_center();
    }
    let sizes = if cover { [76., 46., 38., 34., 32., 32.] } else { [56., 44., 36., 33., 32., 32.] };
    let body = if cover { 36. } else { 32. };
    col.children(slide.blocks.iter().map(|b| block_view(b, k, body, &sizes, picture, pal, cover)))
}

fn block_view(b: &Block, k: f32, body: f32, heads: &[f32; 6], picture: Pictures, pal: &tokens::Palette, cover: bool) -> AnyElement {
    let text = |spans: &[Span], size: f32, bold: bool, color: Hsla| styled_spans(spans, px(size * k), bold, color, pal);
    match b {
        Block::Heading(level, spans) => {
            let size = heads[usize::from(*level).clamp(1, 6) - 1];
            div().w_full().child(text(spans, size, true, pal.text)).pb(px(size * k * 0.12)).into_any_element()
        }
        Block::Para(spans) => div().w_full().line_height(relative(1.35)).child(text(spans, body, false, if cover { pal.text_muted } else { pal.text })).into_any_element(),
        Block::Image { src, .. } => {
            let shown = picture(src).source();
            div().w_full().children(shown.map(|s| img(s).max_h(px(260. * k)).object_fit(ObjectFit::Contain))).into_any_element()
        }
        Block::Rule => div().w_full().h(px(1.)).bg(pal.border).into_any_element(),
        Block::Quote(inner) => v_flex()
            .w_full()
            .pl(px(14. * k))
            .border_l_2()
            .border_color(pal.brand)
            .text_color(pal.text_muted)
            .gap(px(6. * k))
            .children(inner.iter().map(|b| block_view(b, k, body, heads, picture, pal, false)))
            .into_any_element(),
        Block::Code { text, .. } => v_flex()
            .w_full()
            .p(px(12. * k))
            .rounded(px(6. * k))
            .bg(pal.code_bg)
            .font_family(tokens::FONT_MONO)
            .text_size(px(24. * k))
            .children(text.lines().map(|l| div().child(if l.is_empty() { " ".to_string() } else { l.replace('\t', "    ") })))
            .into_any_element(),
        Block::List { ordered, start, items } => v_flex()
            .w_full()
            .gap(px(6. * k))
            .children(items.iter().enumerate().map(|(i, item)| {
                let marker = if *ordered { format!("{}.", start + i as u64) } else { "•".to_string() };
                h_flex()
                    .w_full()
                    .items_start()
                    .gap(px(10. * k))
                    .child(div().flex_none().min_w(px(24. * k)).text_size(px(body * k)).text_color(pal.text_muted).child(marker))
                    .child(v_flex().flex_1().min_w_0().gap(px(4. * k)).children(item.iter().map(|b| block_view(b, k, body, heads, picture, pal, false))))
            }))
            .into_any_element(),
        Block::Table { head, rows } => {
            let cell = |spans: &[Span], bold: bool| div().flex_1().min_w_0().px(px(8. * k)).py(px(5. * k)).border_1().border_color(pal.border).child(styled_spans(spans, px((body - 3.) * k), bold, pal.text, pal));
            let mut t = v_flex().w_full();
            t = t.child(h_flex().w_full().bg(pal.surface_hover).children(head.iter().map(|c| cell(c, true))));
            for r in rows {
                t = t.child(h_flex().w_full().children(r.iter().map(|c| cell(c, false))));
            }
            t.into_any_element()
        }
    }
}

/// Spans as one run of wrapped text with their bold, italic, code and link styling.
fn styled_spans(spans: &[Span], size: Pixels, bold: bool, color: Hsla, pal: &tokens::Palette) -> Div {
    let mut text = String::new();
    let mut runs = vec![];
    for s in spans {
        if s.text.is_empty() {
            continue;
        }
        text.push_str(&s.text);
        let mut f = font(if s.code { tokens::FONT_MONO } else { tokens::FONT_UI });
        if bold || s.bold {
            f.weight = FontWeight::SEMIBOLD;
        }
        if s.italic {
            f.style = FontStyle::Italic;
        }
        let c = if s.link.is_some() { pal.brand } else { color };
        runs.push(TextRun {
            len: s.text.len(),
            font: f,
            color: c,
            background_color: s.code.then_some(pal.surface_hover),
            underline: s.link.is_some().then_some(UnderlineStyle { thickness: px(1.), color: Some(c), wavy: false }),
            strikethrough: s.strike.then_some(StrikethroughStyle { thickness: px(1.), color: Some(c) }),
        });
    }
    div().text_size(size).child(StyledText::new(text).with_runs(runs))
}
