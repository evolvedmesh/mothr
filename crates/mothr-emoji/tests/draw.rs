//! Android 15's emoji fonts (`fonts/`, cut down to a few emoji) through GPUI's text system.
#![cfg(not(any(target_os = "android", target_os = "ios", target_family = "wasm")))]

use gpui::{Bounds, DevicePixels, FontRun, LineLayout, PlatformTextSystem, RenderGlyphParams, font, px};
use gpui_wgpu::CosmicTextSystem;
use mothr_emoji::{EmojiText, VectorEmoji};
use std::borrow::Cow;
use std::sync::Arc;

const VECTOR: &[u8] = include_bytes!("fonts/vector.ttf");
const FLAGS: &[u8] = include_bytes!("fonts/flags.ttf");
const LATIN: &[u8] = include_bytes!("../../mothr-ui/assets/fonts/Geist-400.ttf");

fn text() -> EmojiText {
    let inner = CosmicTextSystem::new_without_system_fonts("Geist");
    inner.add_fonts([LATIN, VECTOR, FLAGS].map(Cow::Borrowed).into()).unwrap();
    EmojiText::new(Arc::new(inner), Some(VECTOR))
}

fn line(text_system: &EmojiText, text: &str) -> LineLayout {
    let font_id = text_system.font_id(&font("Geist")).unwrap();
    text_system.layout_line(text, px(16.), &[FontRun { len: text.len(), font_id }])
}

/// The glyphs that show, each with its box and its pixels.
fn draw(text_system: &EmojiText, text: &str) -> Vec<(Bounds<DevicePixels>, Vec<[u8; 4]>)> {
    let line = line(text_system, text);
    let glyphs = line.runs.iter().flat_map(|run| run.glyphs.iter().map(|g| (run.font_id, g)));
    glyphs
        .filter_map(|(font_id, glyph)| {
            assert!(glyph.is_emoji, "{text}: {glyph:?}");
            let params = RenderGlyphParams { font_id, glyph_id: glyph.id, font_size: px(16.), subpixel_variant: Default::default(), scale_factor: 3., is_emoji: true, subpixel_rendering: false, dilation: 0 };
            let bounds = text_system.glyph_raster_bounds(&params).unwrap();
            if bounds.size.width.0 == 0 {
                return None;
            }
            let (size, bgra) = text_system.rasterize_glyph(&params, bounds).unwrap();
            assert_eq!((size, bgra.len() as i32), (bounds.size, size.width.0 * size.height.0 * 4));
            Some((bounds, bgra.as_chunks::<4>().0.to_vec()))
        })
        .collect()
}

/// How much of the picture is nearly this color (red, green, blue).
fn share(pixels: &[[u8; 4]], rgb: [u8; 3]) -> f32 {
    let near = |p: &&[u8; 4]| p[3] > 200 && [p[2], p[1], p[0]].iter().zip(rgb).all(|(a, b)| a.abs_diff(b) < 40);
    pixels.iter().filter(near).count() as f32 / pixels.len() as f32
}

#[test]
fn a_face_is_a_yellow_disc_on_the_line() {
    let drawn = draw(&text(), "😀");
    let [(bounds, pixels)] = &drawn[..] else { panic!("{} glyphs", drawn.len()) };
    // 48 pixels of text: about as large as that, most of it above the baseline.
    assert!((45..=64).contains(&bounds.size.width.0) && (45..=64).contains(&bounds.size.height.0), "{bounds:?}");
    assert!(bounds.origin.y.0 < -35 && bounds.origin.y.0 + bounds.size.height.0 > 0, "{bounds:?}");
    assert!(share(pixels, [255, 200, 50]) > 0.4, "{}", share(pixels, [255, 200, 50]));
    assert_eq!(pixels[0][3], 0, "the corner is empty");
}

#[test]
fn joined_emoji_are_one_picture() {
    let text = text();
    assert_eq!(draw(&text, "👋🏽").len(), 1);
    let fire = draw(&text, "❤️‍🔥");
    assert_eq!(fire.len(), 1);
    assert!(fire[0].1.iter().any(|p| p[3] == 255));
}

/// Those of countries come from the second font, as bitmaps, which GPUI alone takes for letters.
#[test]
fn flags_are_drawn_in_color() {
    let text = text();
    let us = draw(&text, "🇺🇸");
    assert_eq!(us.len(), 1);
    assert!(share(&us[0].1, [200, 30, 50]) > 0.1 && share(&us[0].1, [240, 240, 240]) > 0.1);
    let england = draw(&text, "🏴\u{e0067}\u{e0062}\u{e0065}\u{e006e}\u{e0067}\u{e007f}");
    assert_eq!(england.len(), 1);
    assert!(share(&england[0].1, [240, 240, 240]) > 0.2, "not the black flag");
}

#[test]
fn letters_are_left_alone() {
    let text = text();
    assert!(line(&text, "map").runs.iter().flat_map(|r| &r.glyphs).all(|g| !g.is_emoji));
    assert!(line(&text, "Hi 🇺🇸").runs[0].glyphs.iter().all(|g| !g.is_emoji));
}

#[test]
fn a_font_without_vector_emoji_is_none() {
    assert!(VectorEmoji::new(FLAGS).is_none());
    assert!(VectorEmoji::new(LATIN).is_none());
    assert!(VectorEmoji::new(b"not a font").is_none());
}
