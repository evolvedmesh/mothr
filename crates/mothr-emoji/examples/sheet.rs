//! Draw a sheet of emoji: `cargo run -p mothr-emoji --example sheet -- <font.ttf> <size> <out.png> [glyph…]`.
//! Without glyphs, every one the font has.

use tiny_skia::{IntSize, Pixmap, PixmapPaint, Transform};

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [font, px, out, glyphs @ ..] = &args[..] else { panic!("<font.ttf> <size> <out.png> [glyph…]") };
    let data: &'static [u8] = Box::leak(std::fs::read(font).unwrap().into_boxed_slice());
    let font = mothr_emoji::VectorEmoji::new(data).expect("a font with COLRv1 emoji");
    let px: f32 = px.parse().unwrap();
    let glyphs: Vec<u32> = if glyphs.is_empty() { (0..u32::from(u16::MAX)).filter(|g| font.has(*g)).collect() } else { glyphs.iter().map(|g| g.parse().unwrap()).collect() };
    let cell = (px * 1.4).ceil() as u32;
    let columns = (glyphs.len() as f32).sqrt().ceil() as u32;
    let mut sheet = Pixmap::new(columns * cell, (glyphs.len() as u32).div_ceil(columns) * cell).unwrap();
    let started = std::time::Instant::now();
    for (i, glyph) in glyphs.iter().enumerate() {
        let frame = font.frame(*glyph, px).unwrap();
        let mut image = font.draw(*glyph, px).unwrap();
        image.as_chunks_mut::<4>().0.iter_mut().for_each(|p| {
            p.swap(0, 2);
            let a = u16::from(p[3]);
            p[..3].iter_mut().for_each(|c| *c = (u16::from(*c) * a / 255) as u8);
        });
        let image = Pixmap::from_vec(image, IntSize::from_wh(frame.width, frame.height).unwrap()).unwrap();
        let (x, y) = (i as u32 % columns * cell, i as u32 / columns * cell);
        sheet.draw_pixmap(x as i32 + frame.left, y as i32 + px.round() as i32 + frame.top, image.as_ref(), &PixmapPaint::default(), Transform::identity(), None);
    }
    println!("{} emoji in {:?}", glyphs.len(), started.elapsed());
    sheet.save_png(out).unwrap();
}
