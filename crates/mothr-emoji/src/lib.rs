//! Emoji in GPUI from Android's own fonts, so the app doesn't have to bring one.
//!
//! Since Android 13 its emoji font holds vector drawings (COLRv1), which GPUI's text system finds
//! and lays out but can't draw. [`EmojiText`] goes around that text system and draws them.

mod paint;

use anyhow::{Context as _, Result};
use gpui::{
    Bounds, DevicePixels, Font, FontId, FontMetrics, FontRun, GlyphId, LineLayout, MissingGlyphSink, Pixels, PlatformTextSystem, RenderGlyphParams, Size,
    TextRenderingMode, point, size,
};
pub use paint::VectorEmoji;
use std::borrow::Cow;
use std::sync::Arc;

/// In every emoji font, and in no font of flags alone.
const FACE: char = '\u{1f600}';
/// The first letter of a flag: Android has the flags in a font of their own.
const FLAG_LETTER: char = '\u{1f1e6}';

/// A text system that draws color emoji too.
pub struct EmojiText {
    inner: Arc<dyn PlatformTextSystem>,
    /// The vector emoji font, which `inner` has as well.
    vector: Option<VectorEmoji>,
}

impl EmojiText {
    /// Around `inner`, once it has its fonts. `emoji` is the emoji font among them; one with
    /// bitmaps, as Android had until 12, is left to `inner`.
    pub fn new(inner: Arc<dyn PlatformTextSystem>, emoji: Option<&'static [u8]>) -> Self {
        Self { inner, vector: emoji.and_then(VectorEmoji::new) }
    }

    /// The vector font, if this glyph is one of its drawings.
    fn drawing(&self, params: &RenderGlyphParams) -> Option<(&VectorEmoji, u32, f32)> {
        let vector = self.vector.as_ref().filter(|_| params.is_emoji)?;
        let ours = self.inner.glyph_for_char(params.font_id, FACE)?.0 == vector.glyph(FACE)?;
        (ours && vector.has(params.glyph_id.0)).then(|| (vector, params.glyph_id.0, f32::from(params.font_size) * params.scale_factor))
    }

    /// Whether it is Android's font of flags. `inner` knows emoji fonts by one name only.
    fn is_flags(&self, font: FontId) -> bool {
        self.inner.glyph_for_char(font, FLAG_LETTER).is_some() && self.inner.glyph_for_char(font, 'm').is_none()
    }
}

impl PlatformTextSystem for EmojiText {
    fn glyph_raster_bounds(&self, params: &RenderGlyphParams) -> Result<Bounds<DevicePixels>> {
        let Some((font, glyph, px)) = self.drawing(params) else { return self.inner.glyph_raster_bounds(params) };
        let at = font.frame(glyph, px).unwrap_or_default();
        Ok(Bounds { origin: point(at.left.into(), at.top.into()), size: size((at.width as i32).into(), (at.height as i32).into()) })
    }

    fn rasterize_glyph(&self, params: &RenderGlyphParams, bounds: Bounds<DevicePixels>) -> Result<(Size<DevicePixels>, Vec<u8>)> {
        let Some((font, glyph, px)) = self.drawing(params) else { return self.inner.rasterize_glyph(params, bounds) };
        let bgra = font.draw(glyph, px).with_context(|| format!("can't draw emoji glyph {glyph}"))?;
        Ok((bounds.size, bgra))
    }

    fn layout_line(&self, text: &str, font_size: Pixels, runs: &[FontRun]) -> LineLayout {
        let mut line = self.inner.layout_line(text, font_size, runs);
        // Most lines have none: don't look at their fonts.
        if self.vector.is_some() && text.chars().any(|c| ('\u{1f1e6}'..='\u{1f1ff}').contains(&c) || c == '\u{1f3f4}') {
            for run in &mut line.runs {
                if self.is_flags(run.font_id) {
                    run.glyphs.iter_mut().for_each(|g| g.is_emoji = true);
                }
            }
        }
        line
    }

    // The rest is `inner`'s.

    fn add_fonts(&self, fonts: Vec<Cow<'static, [u8]>>) -> Result<()> {
        self.inner.add_fonts(fonts)
    }
    fn set_missing_glyph_sink(&self, sink: Option<Arc<dyn MissingGlyphSink>>) {
        self.inner.set_missing_glyph_sink(sink);
    }
    fn all_font_names(&self) -> Vec<String> {
        self.inner.all_font_names()
    }
    fn font_id(&self, descriptor: &Font) -> Result<FontId> {
        self.inner.font_id(descriptor)
    }
    fn prewarm_fonts(&self, font_ids: &[FontId]) {
        self.inner.prewarm_fonts(font_ids);
    }
    fn font_metrics(&self, font_id: FontId) -> FontMetrics {
        self.inner.font_metrics(font_id)
    }
    fn typographic_bounds(&self, font_id: FontId, glyph_id: GlyphId) -> Result<Bounds<f32>> {
        self.inner.typographic_bounds(font_id, glyph_id)
    }
    fn advance(&self, font_id: FontId, glyph_id: GlyphId) -> Result<Size<f32>> {
        self.inner.advance(font_id, glyph_id)
    }
    fn glyph_for_char(&self, font_id: FontId, ch: char) -> Option<GlyphId> {
        self.inner.glyph_for_char(font_id, ch)
    }
    fn recommended_rendering_mode(&self, font_id: FontId, font_size: Pixels) -> TextRenderingMode {
        self.inner.recommended_rendering_mode(font_id, font_size)
    }
    fn glyph_dilation_for_color(&self, color: gpui::Hsla) -> u8 {
        self.inner.glyph_dilation_for_color(color)
    }
}
