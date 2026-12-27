//! Drawing a COLRv1 glyph: skrifa walks the glyph's paint graph, tiny-skia puts it on pixels.

use skrifa::color::{Brush, ColorGlyphFormat, ColorPainter, ColorStop, CompositeMode, Extend, Transform as FontTransform};
use skrifa::outline::{DrawSettings, OutlinePen};
use skrifa::raw::types::BoundingBox;
use skrifa::{FontRef, GlyphId, MetadataProvider as _, prelude::LocationRef, prelude::Size};
use tiny_skia::{BlendMode, FillRule, FilterQuality, GradientStop, LinearGradient, Mask, Paint, Path, PathBuilder, Pixmap, PixmapPaint, Point, RadialGradient, Rect, Shader, SpreadMode, Transform};

/// Larger than any text; a glyph as large as that is a mistake somewhere.
const MOST: u32 = 2048;

/// A font of COLRv1 emoji.
pub struct VectorEmoji {
    font: FontRef<'static>,
    units_per_em: f32,
    /// Straight RGBA.
    palette: Vec<[u8; 4]>,
}

/// Where a drawing goes: from the glyph's origin on the baseline, in pixels, down is positive.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Frame {
    pub left: i32,
    pub top: i32,
    pub width: u32,
    pub height: u32,
}

impl VectorEmoji {
    /// `None` if it isn't one: it has bitmaps, say.
    pub fn new(data: &'static [u8]) -> Option<Self> {
        let font = FontRef::from_index(data, 0).ok()?;
        let palette = font.color_palettes().get(0)?.colors().iter().map(|c| [c.red, c.green, c.blue, c.alpha]).collect();
        let units_per_em = font.metrics(Size::unscaled(), LocationRef::default()).units_per_em as f32;
        let this = Self { font, units_per_em, palette };
        this.has(this.glyph('\u{1f600}')?).then_some(this)
    }

    pub fn glyph(&self, c: char) -> Option<u32> {
        self.font.charmap().map(c).map(|g| g.to_u32())
    }

    pub fn has(&self, glyph: u32) -> bool {
        self.font.color_glyphs().get_with_format(GlyphId::new(glyph), ColorGlyphFormat::ColrV1).is_some()
    }

    /// What `px` pixels of text need for this glyph.
    pub fn frame(&self, glyph: u32, px: f32) -> Option<Frame> {
        let id = GlyphId::new(glyph);
        let clip = self.font.color_glyphs().get(id)?.bounding_box(LocationRef::default(), Size::unscaled()).unwrap_or_else(|| {
            let line = self.font.metrics(Size::unscaled(), LocationRef::default());
            let advance = self.font.glyph_metrics(Size::unscaled(), LocationRef::default()).advance_width(id).unwrap_or(self.units_per_em);
            BoundingBox { x_min: 0., y_min: line.descent, x_max: advance, y_max: line.ascent }
        });
        let scale = px / self.units_per_em;
        let (left, top) = ((clip.x_min * scale).floor(), (-clip.y_max * scale).floor());
        let (right, bottom) = ((clip.x_max * scale).ceil(), (-clip.y_min * scale).ceil());
        let frame = Frame { left: left as i32, top: top as i32, width: (right - left) as u32, height: (bottom - top) as u32 };
        (frame.width > 0 && frame.height > 0 && frame.width <= MOST && frame.height <= MOST).then_some(frame)
    }

    /// The pixels of [`frame`](Self::frame): BGRA, not multiplied with the alpha, as GPUI wants them.
    pub fn draw(&self, glyph: u32, px: f32) -> Option<Vec<u8>> {
        let frame = self.frame(glyph, px)?;
        let scale = px / self.units_per_em;
        let mut canvas = Canvas {
            font: self,
            layers: vec![Pixmap::new(frame.width, frame.height)?],
            // Fonts count upwards from the baseline, pixels down from the top.
            transforms: vec![Transform::from_row(scale, 0., 0., -scale, -frame.left as f32, -frame.top as f32)],
            clips: Vec::new(),
        };
        self.font.color_glyphs().get(GlyphId::new(glyph))?.paint(LocationRef::default(), &mut canvas).ok()?;
        let image = canvas.layers.swap_remove(0);
        Some(
            image
                .pixels()
                .iter()
                .flat_map(|p| {
                    let c = p.demultiply();
                    [c.blue(), c.green(), c.red(), c.alpha()]
                })
                .collect(),
        )
    }

    fn outline(&self, glyph: GlyphId) -> Option<Path> {
        let mut pen = Pen(PathBuilder::new());
        self.font.outline_glyphs().get(glyph)?.draw(DrawSettings::unhinted(Size::unscaled(), LocationRef::default()), &mut pen).ok()?;
        pen.0.finish()
    }

    fn color(&self, index: u16, alpha: f32) -> tiny_skia::Color {
        // An index outside the palette is the text's own color, which emoji have no use for.
        let [r, g, b, a] = self.palette.get(usize::from(index)).copied().unwrap_or([0, 0, 0, 255]);
        let mut color = tiny_skia::Color::from_rgba8(r, g, b, a);
        color.apply_opacity(alpha);
        color
    }

    fn shader(&self, brush: &Brush, transform: Transform) -> Option<Shader<'static>> {
        let stops = |stops: &[ColorStop]| stops.iter().map(|s| GradientStop::new(s.offset, self.color(s.palette_index, s.alpha))).collect::<Vec<_>>();
        // One that has no extent is its last color.
        let flat = |stops: &[ColorStop]| stops.last().map(|s| Shader::SolidColor(self.color(s.palette_index, s.alpha)));
        let at = |p: &skrifa::raw::types::Point<f32>| Point::from_xy(p.x, p.y);
        match brush {
            Brush::Solid { palette_index, alpha } => Some(Shader::SolidColor(self.color(*palette_index, *alpha))),
            Brush::LinearGradient { p0, p1, color_stops, extend } => LinearGradient::new(at(p0), at(p1), stops(color_stops), spread(*extend), transform).or_else(|| flat(color_stops)),
            Brush::RadialGradient { c0, r0, c1, r1, color_stops, extend } => {
                // tiny-skia starts at a point. A start with a radius moves the stops outwards,
                // which is right for circles around one center, as emoji have them.
                let start = if *r1 > 0. { (r0 / r1).clamp(0., 1.) } else { 0. };
                let stops = color_stops.iter().map(|s| GradientStop::new(start + s.offset * (1. - start), self.color(s.palette_index, s.alpha))).collect();
                RadialGradient::new(at(c0), at(c1), *r1, stops, spread(*extend), transform).or_else(|| flat(color_stops))
            }
            // No emoji has one, and tiny-skia can't: its first color.
            Brush::SweepGradient { color_stops, .. } => color_stops.first().map(|s| Shader::SolidColor(self.color(s.palette_index, s.alpha))),
        }
    }
}

struct Pen(PathBuilder);

impl OutlinePen for Pen {
    fn move_to(&mut self, x: f32, y: f32) {
        self.0.move_to(x, y);
    }
    fn line_to(&mut self, x: f32, y: f32) {
        self.0.line_to(x, y);
    }
    fn quad_to(&mut self, cx: f32, cy: f32, x: f32, y: f32) {
        self.0.quad_to(cx, cy, x, y);
    }
    fn curve_to(&mut self, ax: f32, ay: f32, bx: f32, by: f32, x: f32, y: f32) {
        self.0.cubic_to(ax, ay, bx, by, x, y);
    }
    fn close(&mut self) {
        self.0.close();
    }
}

struct Canvas<'a> {
    font: &'a VectorEmoji,
    /// The image, and the ones to be blended into the one before.
    layers: Vec<Pixmap>,
    transforms: Vec<Transform>,
    /// Each one holds those before it too. `None` leaves everything visible.
    clips: Vec<Option<Mask>>,
}

impl Canvas<'_> {
    fn transform(&self) -> Transform {
        self.transforms.last().copied().unwrap_or_default()
    }

    fn clip(&mut self, path: Option<Path>) {
        let (width, height) = (self.layers[0].width(), self.layers[0].height());
        let mask = match (path, self.clips.last().cloned().flatten()) {
            (Some(path), Some(mut mask)) => {
                mask.intersect_path(&path, FillRule::Winding, true, self.transform());
                Some(mask)
            }
            (path, _) => {
                // Nothing to draw it with (no outline) shows nothing.
                let mut mask = Mask::new(width, height);
                if let (Some(mask), Some(path)) = (&mut mask, path) {
                    mask.fill_path(&path, FillRule::Winding, true, self.transform());
                }
                mask
            }
        };
        self.clips.push(mask);
    }
}

impl ColorPainter for Canvas<'_> {
    fn push_transform(&mut self, t: FontTransform) {
        self.transforms.push(self.transform().pre_concat(convert(t)));
    }

    fn pop_transform(&mut self) {
        self.transforms.pop();
    }

    fn push_clip_glyph(&mut self, glyph: GlyphId) {
        self.clip(self.font.outline(glyph));
    }

    fn push_clip_box(&mut self, b: BoundingBox<f32>) {
        // The image itself is the glyph's box.
        if self.clips.is_empty() && self.transforms.len() == 1 {
            return self.clips.push(None);
        }
        self.clip(Rect::from_ltrb(b.x_min, b.y_min, b.x_max, b.y_max).map(PathBuilder::from_rect));
    }

    fn pop_clip(&mut self) {
        self.clips.pop();
    }

    fn fill(&mut self, brush: Brush<'_>) {
        let Some(shader) = self.font.shader(&brush, self.transform()) else { return };
        let Some(layer) = self.layers.last_mut() else { return };
        let Some(all) = Rect::from_xywh(0., 0., layer.width() as f32, layer.height() as f32) else { return };
        layer.fill_rect(all, &Paint { shader, ..Paint::default() }, Transform::identity(), self.clips.last().and_then(Option::as_ref));
    }

    /// Nearly everything in an emoji: a shape with a color. Quicker than a clip and a fill.
    fn fill_glyph(&mut self, glyph: GlyphId, brush_transform: Option<FontTransform>, brush: Brush<'_>) {
        let transform = self.transform();
        // The shader's transform comes on top of the path's.
        let Some(shader) = self.font.shader(&brush, brush_transform.map(convert).unwrap_or_default()) else { return };
        let (Some(path), Some(layer)) = (self.font.outline(glyph), self.layers.last_mut()) else { return };
        layer.fill_path(&path, &Paint { shader, anti_alias: true, ..Paint::default() }, FillRule::Winding, transform, self.clips.last().and_then(Option::as_ref));
    }

    fn push_layer(&mut self, _: CompositeMode) {
        if let Some(layer) = Pixmap::new(self.layers[0].width(), self.layers[0].height()) {
            self.layers.push(layer);
        }
    }

    fn pop_layer_with_mode(&mut self, mode: CompositeMode) {
        if self.layers.len() < 2 {
            return;
        }
        let (Some(top), Some(below)) = (self.layers.pop(), self.layers.last_mut()) else { return };
        let paint = PixmapPaint { opacity: 1., blend_mode: blend(mode), quality: FilterQuality::Nearest };
        // Modes that clear what the layer doesn't cover do so only inside the clip.
        let clears = matches!(mode, CompositeMode::Clear | CompositeMode::Src | CompositeMode::SrcIn | CompositeMode::DestIn | CompositeMode::SrcOut | CompositeMode::DestAtop);
        below.draw_pixmap(0, 0, top.as_ref(), &paint, Transform::identity(), self.clips.last().and_then(Option::as_ref).filter(|_| clears));
    }
}

fn convert(t: FontTransform) -> Transform {
    Transform::from_row(t.xx, t.yx, t.xy, t.yy, t.dx, t.dy)
}

fn spread(extend: Extend) -> SpreadMode {
    match extend {
        Extend::Repeat => SpreadMode::Repeat,
        Extend::Reflect => SpreadMode::Reflect,
        _ => SpreadMode::Pad,
    }
}

fn blend(mode: CompositeMode) -> BlendMode {
    use CompositeMode as C;
    match mode {
        C::Clear => BlendMode::Clear,
        C::Src => BlendMode::Source,
        C::Dest => BlendMode::Destination,
        C::DestOver => BlendMode::DestinationOver,
        C::SrcIn => BlendMode::SourceIn,
        C::DestIn => BlendMode::DestinationIn,
        C::SrcOut => BlendMode::SourceOut,
        C::DestOut => BlendMode::DestinationOut,
        C::SrcAtop => BlendMode::SourceAtop,
        C::DestAtop => BlendMode::DestinationAtop,
        C::Xor => BlendMode::Xor,
        C::Plus => BlendMode::Plus,
        C::Screen => BlendMode::Screen,
        C::Overlay => BlendMode::Overlay,
        C::Darken => BlendMode::Darken,
        C::Lighten => BlendMode::Lighten,
        C::ColorDodge => BlendMode::ColorDodge,
        C::ColorBurn => BlendMode::ColorBurn,
        C::HardLight => BlendMode::HardLight,
        C::SoftLight => BlendMode::SoftLight,
        C::Difference => BlendMode::Difference,
        C::Exclusion => BlendMode::Exclusion,
        C::Multiply => BlendMode::Multiply,
        C::HslHue => BlendMode::Hue,
        C::HslSaturation => BlendMode::Saturation,
        C::HslColor => BlendMode::Color,
        C::HslLuminosity => BlendMode::Luminosity,
        C::SrcOver | C::Unknown => BlendMode::SourceOver,
    }
}
