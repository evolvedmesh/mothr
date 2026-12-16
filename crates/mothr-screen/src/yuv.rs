//! Pictures as video codecs take and give them: YUV 4:2:0, BT.709, limited range, the same on
//! every path (hardware or software, host or viewer), so colours come out as they went in.

/// How a picture's colour is laid out.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Format {
    /// Y, then U and V interleaved at half size: what GPUs encode from and decode to.
    #[default]
    Nv12,
    /// Y, U and V each a plane of its own: the software codec's.
    I420,
}

/// A picture in YUV 4:2:0. Each plane is packed: its stride is its width.
#[derive(Debug, Clone, Default)]
pub struct Picture {
    pub width: u32,
    pub height: u32,
    pub format: Format,
    /// Y; then UV (NV12) or U and V (I420).
    pub planes: [Vec<u8>; 3],
}

impl Picture {
    /// The width and height of the chroma planes.
    pub fn chroma(&self) -> (u32, u32) {
        (self.width.div_ceil(2), self.height.div_ceil(2))
    }

    /// Make room for a `width`×`height` picture in `format`, keeping the buffers.
    pub fn reshape(&mut self, width: u32, height: u32, format: Format) {
        self.width = width;
        self.height = height;
        self.format = format;
        let (w, h) = (width as usize, height as usize);
        let (cw, ch) = (w.div_ceil(2), h.div_ceil(2));
        self.planes[0].resize(w * h, 0);
        match format {
            Format::Nv12 => {
                self.planes[1].resize(cw * 2 * ch, 0);
                self.planes[2].clear();
            }
            Format::I420 => {
                self.planes[1].resize(cw * ch, 0);
                self.planes[2].resize(cw * ch, 0);
            }
        }
    }

    /// The bytes a row of plane `i` holds.
    pub fn stride(&self, i: usize) -> usize {
        let cw = self.width.div_ceil(2) as usize;
        match (i, self.format) {
            (0, _) => self.width as usize,
            (_, Format::Nv12) => cw * 2,
            (_, Format::I420) => cw,
        }
    }

    /// Fill from planes with strides of their own (a decoder's), packing them.
    ///
    /// # Safety
    /// Each `planes[i]` must point at `rows(i)` rows of `strides[i]` bytes (I420: three
    /// planes; NV12: two), readable for the call.
    pub unsafe fn copy_from_raw(&mut self, width: u32, height: u32, format: Format, planes: [*const u8; 3], strides: [i32; 3]) {
        self.reshape(width, height, format);
        let count = if format == Format::Nv12 { 2 } else { 3 };
        for i in 0..count {
            let row = self.stride(i);
            let rows = if i == 0 { height as usize } else { height.div_ceil(2) as usize };
            let stride = strides[i] as isize;
            for r in 0..rows {
                // SAFETY: the caller vouches for rows × stride bytes at planes[i].
                let src = unsafe { std::slice::from_raw_parts(planes[i].offset(r as isize * stride), row) };
                self.planes[i][r * row..(r + 1) * row].copy_from_slice(src);
            }
        }
    }

    /// Fill from four-byte pixels (`bgra`: blue first), `width`×`height`, tightly packed.
    /// On several threads for big pictures.
    pub fn convert_from(&mut self, pixels: &[u8], width: u32, height: u32, bgra: bool, format: Format) {
        self.reshape(width, height, format);
        let (w, h) = (width as usize, height as usize);
        assert!(pixels.len() >= w * h * 4, "a picture smaller than its size");
        let order = if bgra { [2, 1, 0] } else { [0, 1, 2] };
        // Bands of an even number of rows, so each band has whole chroma rows.
        let threads = if w * h >= 640 * 480 { std::thread::available_parallelism().map_or(1, |n| n.get()).min(8) } else { 1 };
        let band = (h.div_ceil(threads) + 1) & !1;
        let stride = [self.stride(0), self.stride(1), self.stride(2)];
        let [y, c1, c2] = &mut self.planes;
        let ys = y.chunks_mut(band * stride[0]);
        let c1s = c1.chunks_mut((band / 2) * stride[1].max(1));
        let mut c2s: Vec<&mut [u8]> = if format == Format::I420 { c2.chunks_mut((band / 2) * stride[2]).collect() } else { vec![] };
        std::thread::scope(|s| {
            for (i, (yb, cb)) in ys.zip(c1s).enumerate() {
                let vb = if c2s.is_empty() { None } else { Some(std::mem::take(&mut c2s[i])) };
                let rows = (i * band)..((i + 1) * band).min(h);
                let src = &pixels[rows.start * w * 4..rows.end * w * 4];
                let job = move || convert_band(src, w, rows.len(), order, yb, cb, vb, stride);
                if threads == 1 {
                    job();
                } else {
                    s.spawn(job);
                }
            }
        });
    }
}

// BT.709, limited range, in fixed point (×2^16): Y from 16 to 235, U and V from 16 to 240.
const KR: i32 = 11966; // 0.2126 × 219/255
const KG: i32 = 40254; // 0.7152 × 219/255
const KB: i32 = 4064; // 0.0722 × 219/255
const UR: i32 = -6596; // −0.2126 / 1.8556 × 224/255
const UG: i32 = -22189; // −0.7152 / 1.8556 × 224/255
const UB: i32 = 28784; // 0.5 × 224/255
const VR: i32 = 28784;
const VG: i32 = -26145; // −0.7152 / 1.5748 × 224/255
const VB: i32 = -2639; // −0.0722 / 1.5748 × 224/255

#[inline(always)]
fn luma(r: i32, g: i32, b: i32) -> u8 {
    (((KR * r + KG * g + KB * b + 32768) >> 16) + 16) as u8
}

/// One band of rows: luma for every pixel, chroma from each 2×2 block's average.
#[allow(clippy::too_many_arguments)]
fn convert_band(src: &[u8], w: usize, rows: usize, order: [usize; 3], y: &mut [u8], c1: &mut [u8], c2: Option<&mut [u8]>, stride: [usize; 3]) {
    let [ri, gi, bi] = order;
    for r in 0..rows {
        let line = &src[r * w * 4..(r + 1) * w * 4];
        let out = &mut y[r * stride[0]..r * stride[0] + w];
        for (o, p) in out.iter_mut().zip(line.as_chunks::<4>().0) {
            *o = luma(p[ri] as i32, p[gi] as i32, p[bi] as i32);
        }
    }
    let cw = w.div_ceil(2);
    let mut c2 = c2;
    for cr in 0..rows.div_ceil(2) {
        let top = &src[(cr * 2) * w * 4..(cr * 2 + 1) * w * 4];
        let bottom = if cr * 2 + 1 < rows { &src[(cr * 2 + 1) * w * 4..(cr * 2 + 2) * w * 4] } else { top };
        for cx in 0..cw {
            let (a, b) = (cx * 2 * 4, (cx * 2 + 1).min(w - 1) * 4);
            let sum = |i: usize| top[a + i] as i32 + top[b + i] as i32 + bottom[a + i] as i32 + bottom[b + i] as i32;
            // The 2×2 average is sum / 4: fold the /4 into the shift.
            let (r, g, bl) = (sum(ri), sum(gi), sum(bi));
            let u = (((UR * r + UG * g + UB * bl + 131072) >> 18) + 128).clamp(0, 255) as u8;
            let v = (((VR * r + VG * g + VB * bl + 131072) >> 18) + 128).clamp(0, 255) as u8;
            match &mut c2 {
                Some(vp) => {
                    c1[cr * stride[1] + cx] = u;
                    vp[cr * stride[2] + cx] = v;
                }
                None => {
                    c1[cr * stride[1] + cx * 2] = u;
                    c1[cr * stride[1] + cx * 2 + 1] = v;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn solid(w: u32, h: u32, rgb: [u8; 3]) -> Vec<u8> {
        (0..w * h).flat_map(|_| [rgb[0], rgb[1], rgb[2], 255]).collect()
    }

    #[test]
    fn colours_land_where_bt709_puts_them() {
        let mut p = Picture::default();
        p.convert_from(&solid(8, 4, [255, 255, 255]), 8, 4, false, Format::Nv12);
        assert_eq!(p.planes[0][0], 235);
        assert_eq!(&p.planes[1][..2], &[128, 128]);
        p.convert_from(&solid(8, 4, [0, 0, 0]), 8, 4, false, Format::I420);
        assert_eq!((p.planes[0][0], p.planes[1][0], p.planes[2][0]), (16, 128, 128));
        // Pure red: Y 63, U 102, V 240 in BT.709 limited range.
        p.convert_from(&solid(8, 4, [255, 0, 0]), 8, 4, false, Format::I420);
        let (y, u, v) = (p.planes[0][0] as i32, p.planes[1][0] as i32, p.planes[2][0] as i32);
        assert!((y - 63).abs() <= 1 && (u - 102).abs() <= 1 && (v - 240).abs() <= 1, "{y} {u} {v}");
        // Blue first gives the same.
        p.convert_from(&solid(8, 4, [0, 0, 255]), 8, 4, true, Format::I420);
        assert!((p.planes[0][0] as i32 - 63).abs() <= 1);
    }

    #[test]
    fn big_pictures_convert_the_same_on_many_threads() {
        let (w, h) = (1282u32, 721u32);
        let px: Vec<u8> = (0..w * h * 4).map(|i| (i * 7 % 251) as u8).collect();
        let mut many = Picture::default();
        many.convert_from(&px, w, h, false, Format::Nv12);
        // The same rows converted as one band.
        let mut one = Picture::default();
        one.reshape(w, h, Format::Nv12);
        let stride = [one.stride(0), one.stride(1), one.stride(2)];
        let [y, c1, _] = &mut one.planes;
        convert_band(&px, w as usize, h as usize, [0, 1, 2], y, c1, None, stride);
        assert_eq!(many.planes[0], one.planes[0]);
        assert_eq!(many.planes[1], one.planes[1]);
        assert_eq!(many.planes[1].len(), 641 * 2 * 361);
    }
}
