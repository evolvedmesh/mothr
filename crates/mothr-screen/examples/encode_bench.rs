//! How fast and how big Mothr's H.264 is on this machine, on the GPU (with mothr-media built,
//! `native/build.sh`) and in software, for a screen of text that scrolls (about the hardest a
//! desktop gets) and one that barely changes (typing).
//!
//! ```sh
//! cargo run --release -p mothr-screen --example encode_bench -- [picture.png]
//! CONVERSION=1 cargo run --release -p mothr-screen --example encode_bench   # RGBA→YUV alone
//! ```

use mothr_screen::capture::Frame;
use mothr_screen::codec::{Decoder, Video};
use mothr_screen::yuv::{Format, Picture};
use std::time::Instant;

fn main() -> anyhow::Result<()> {
    if std::env::var_os("CONVERSION").is_some() {
        conversion_cost();
        return Ok(());
    }
    let picture = std::env::args().nth(1);
    for (w, h) in [(1920u32, 1080u32), (2560, 1440), (3840, 2160)] {
        let base = match &picture {
            Some(p) => xcap::image::imageops::resize(&xcap::image::open(p)?.to_rgba8(), w, h * 2, xcap::image::imageops::FilterType::Triangle).into_raw(),
            None => synthetic(w, h * 2),
        };
        for (what, step, gpu) in [("scrolling", 6u32, true), ("typing", 0, true), ("scrolling", 6, false), ("typing", 0, false)] {
            let mut video = if gpu { Video::new((w, h), 60, 0) } else { Video::software((w, h), 60, 0) };
            let frames = 120;
            let (mut bytes, mut slowest, mut total) = (0usize, 0f64, 0f64);
            // Quality: every frame decoded (in software, the same for both) against its source.
            let mut decoder = Decoder::software()?;
            let (mut decoded, mut source) = (Picture::default(), Picture::default());
            let (mut psnr, mut measured) = (0f64, 0u32);
            for i in 0..frames {
                let off = ((i * step) % h) as usize;
                let mut data = base[off * w as usize * 4..(off + h as usize) * w as usize * 4].to_vec();
                if step == 0 {
                    // A few characters' worth of change.
                    let x = (i as usize * 12) % (w as usize - 12);
                    for y in 40..56 {
                        for px in &mut data[(y * w as usize + x) * 4..(y * w as usize + x + 10) * 4] {
                            *px = 255 - *px;
                        }
                    }
                }
                let frame = Frame { width: w, height: h, data, bgra: false };
                let t = Instant::now();
                let out = video.encode(&frame, i as u64)?;
                let ms = t.elapsed().as_secs_f64() * 1000.0;
                for f in &out {
                    if decoder.decode(&f.data, &mut decoded)? && decoded.width == w {
                        source.convert_from(&frame.data, w, h, false, Format::I420);
                        psnr += luma_psnr(&source, &decoded);
                        measured += 1;
                    }
                }
                if i > 0 {
                    slowest = slowest.max(ms);
                    total += ms;
                    bytes += out.iter().map(|f| f.data.len()).sum::<usize>();
                }
            }
            let mbps = bytes as f64 * 8.0 / ((frames - 1) as f64 / 60.0) / 1e6;
            println!("{w}x{h} {what:9} {:22}: {:.1} ms a frame (slowest {slowest:.1}), {mbps:.1} Mbit/s at 60 fps, {:.1} dB", video.encoder(), total / (frames - 1) as f64, psnr / measured.max(1) as f64);
        }
    }
    Ok(())
}

/// How close a decoded picture's luma is to the source's (decibels; 40+ is hard to tell apart).
fn luma_psnr(a: &Picture, b: &Picture) -> f64 {
    let se: f64 = a.planes[0].iter().zip(&b.planes[0]).map(|(x, y)| (*x as f64 - *y as f64).powi(2)).sum();
    let mse = se / a.planes[0].len() as f64;
    if mse == 0.0 { 99.0 } else { 10.0 * (255.0f64 * 255.0 / mse).log10() }
}

/// Lines of text-like strokes.
fn synthetic(w: u32, h: u32) -> Vec<u8> {
    let mut px = vec![0u8; (w * h * 4) as usize];
    for y in 0..h {
        for x in 0..w {
            let i = ((y * w + x) * 4) as usize;
            let glyph = (y % 22) < 14 && (x % 9) < 6 && ((x / 9 * 7 + y / 22 * 13) % 11) > 2 && ((x * 31 + y * 17) % 7) < 4;
            let (r, g, b) = if glyph { (205, 214, 244) } else { (30, 30, 46) };
            px[i..i + 4].copy_from_slice(&[r, g, b, 255]);
        }
    }
    px
}

fn conversion_cost() {
    use mothr_screen::yuv::{Format, Picture};
    for (w, h) in [(1920u32, 1080u32), (2560, 1440), (3840, 2160)] {
        let px = synthetic(w, h);
        let mut pic = Picture::default();
        let t = Instant::now();
        for _ in 0..30 {
            pic.convert_from(&px, w, h, false, Format::Nv12);
        }
        println!("{w}x{h} RGBA→NV12: {:.2} ms", t.elapsed().as_secs_f64() * 1000.0 / 30.0);
    }
}
