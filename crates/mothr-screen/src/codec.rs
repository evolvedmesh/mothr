//! H.264 for screens, tuned for latency: no B-frames (frames go out in the order they were
//! captured), a full frame only when the stream starts, the size changes or the viewer asks for
//! one, the bitrate following the link.
//!
//! The GPU encodes and decodes when it can ([`crate::media`]: NVENC, VA-API, AMF, Media
//! Foundation, VideoToolbox); OpenH264's real-time screen-content mode is the fallback, built in.
//! Either way pictures travel as [`Picture`]s (YUV 4:2:0, BT.709).

use crate::capture::Frame;
use crate::media::{HwEncoder, MediaDecoder};
use crate::yuv::{Format, Picture};
use anyhow::{Context as _, bail};
use fast_image_resize::images::{Image, ImageRef};
use fast_image_resize::{PixelType, ResizeAlg, ResizeOptions, Resizer};
use openh264::encoder::{BitRate, Complexity, EncoderConfig, FrameRate, FrameType, IntraFramePeriod, QpRange, RateControlMode, SpsPpsStrategy, UsageType, VuiConfig};
use openh264::formats::{YUVSlices, YUVSource as _};
use openh264::{OpenH264API, decoder::Decoder as H264Decoder, encoder::Encoder as H264Encoder};
use std::collections::VecDeque;
use std::time::{Duration, Instant};

/// The size a `w`×`h` picture is scaled to so it fits in `max_w`×`max_h`, keeping its shape,
/// never larger than it is, even on both sides (H.264's 4:2:0 needs that).
pub fn fit(w: u32, h: u32, max_w: u32, max_h: u32) -> (u32, u32) {
    let (max_w, max_h) = (max_w.max(16), max_h.max(16));
    let scale = (max_w as f64 / w as f64).min(max_h as f64 / h as f64).min(1.0);
    let even = |v: f64| ((v.round() as u32) & !1).max(16);
    (even(w as f64 * scale), even(h as f64 * scale))
}

/// The most bits a second a stream of `w`×`h` at `fps` may use when the viewer didn't set it:
/// enough for sharp text while things move. A still screen sends next to nothing whatever this
/// is: unchanged pictures aren't encoded at all.
pub fn auto_bitrate(w: u32, h: u32, fps: u32) -> u32 {
    let bits = (w as f64 * h as f64 * fps.max(1) as f64 * 0.12) as u32;
    bits.clamp(3_000_000, 60_000_000)
}

/// Encoder threads (and slices) in software: OpenH264 uses at most four.
fn threads() -> u16 {
    std::thread::available_parallelism().map(|n| n.get()).unwrap_or(1).clamp(1, 4) as u16
}

/// The lowest a stream goes on a slow link.
const FLOOR_BITRATE: u32 = 1_500_000;

/// An encoder that can't change its bitrate as it runs is opened again for a new one, at most
/// this often (each time costs a full frame).
const REOPEN_EVERY: Duration = Duration::from_secs(3);

/// Scales four-byte pixels (in either order).
pub struct Scaler {
    resizer: Resizer,
    out: Vec<u8>,
}

impl Default for Scaler {
    fn default() -> Self {
        Self { resizer: Resizer::new(), out: vec![] }
    }
}

impl Scaler {
    /// `src` (`w`×`h`) at `to_w`×`to_h`. Borrowed from `src` when no scaling is needed.
    pub fn scale<'a>(&'a mut self, src: &'a [u8], w: u32, h: u32, to_w: u32, to_h: u32) -> anyhow::Result<&'a [u8]> {
        if (w, h) == (to_w, to_h) {
            return Ok(src);
        }
        let from = ImageRef::new(w, h, src, PixelType::U8x4)?;
        self.out.resize((to_w * to_h * 4) as usize, 0);
        let mut to = Image::from_slice_u8(to_w, to_h, &mut self.out, PixelType::U8x4)?;
        self.resizer.resize(&from, &mut to, &ResizeOptions::new().resize_alg(ResizeAlg::Convolution(fast_image_resize::FilterType::Bilinear)))?;
        Ok(&self.out)
    }
}

/// OpenH264, the encoder that is always there.
pub struct SoftwareEncoder {
    enc: H264Encoder,
    width: u32,
    height: u32,
    out: Vec<u8>,
    frames: u64,
}

impl SoftwareEncoder {
    pub fn new(width: u32, height: u32, fps: u32, bitrate: u32) -> anyhow::Result<Self> {
        let threads = threads();
        let config = EncoderConfig::new()
            .usage_type(UsageType::ScreenContentRealTime)
            .bitrate(BitRate::from_bps(bitrate))
            .max_frame_rate(FrameRate::from_hz(fps.max(1) as f32))
            .rate_control_mode(RateControlMode::Bitrate)
            // Every frame goes out: smooth motion. A link that can't keep up gets a lower bitrate
            // (`set_bitrate`) and, at worst, pictures dropped before encoding.
            .skip_frames(false)
            // Text stays sharp: the rate control may overshoot rather than smear it.
            .qp(QpRange::new(10, 36))
            .complexity(Complexity::Medium)
            .scene_change_detect(true)
            // Only when asked (a new viewer, a lost frame).
            .intra_frame_period(IntraFramePeriod::from_num_frames(0))
            .sps_pps_strategy(SpsPpsStrategy::ConstantId)
            .vui(VuiConfig::bt709())
            .num_threads(threads);
        let enc = H264Encoder::with_api_config(OpenH264API::from_source(), config).context("couldn't start the H.264 encoder")?;
        let mut me = Self { enc, width, height, out: vec![], frames: 0 };
        if threads > 1 {
            me.split(threads);
        }
        Ok(me)
    }

    /// Cut every picture into `n` slices, one a thread. The openh264 crate always asks for a
    /// single slice, which keeps the encoder on one core whatever its thread count: too slow
    /// for 1440p and up at 60 fps. It sets its parameters on the first frame, so that frame is
    /// a black one encoded here, and the stream starts with a full frame anyway.
    fn split(&mut self, n: u16) {
        let mut black = Picture::default();
        black.reshape(self.width, self.height, Format::I420);
        if let Err(e) = self.encode_raw(&black) {
            tracing::debug!("screen: a single slice ({e})");
            return;
        }
        let mut params = openh264_sys2::SEncParamExt::default();
        // SAFETY: the encoder is initialized (it encoded a frame); both options copy a whole
        // `SEncParamExt`, which `params` is.
        let rc = unsafe {
            let api = self.enc.raw_api();
            let got = api.get_option(openh264_sys2::ENCODER_OPTION_SVC_ENCODE_PARAM_EXT, (&mut params as *mut openh264_sys2::SEncParamExt).cast());
            if got != 0 {
                got
            } else {
                let slices = &mut params.sSpatialLayers[0].sSliceArgument;
                slices.uiSliceMode = openh264_sys2::SM_FIXEDSLCNUM_SLICE;
                slices.uiSliceNum = n as u32;
                params.iMultipleThreadIdc = n;
                api.set_option(openh264_sys2::ENCODER_OPTION_SVC_ENCODE_PARAM_EXT, (&mut params as *mut openh264_sys2::SEncParamExt).cast())
            }
        };
        if rc != 0 {
            tracing::debug!("screen: a single slice ({rc})");
        }
        self.enc.force_intra_frame();
    }

    /// Aim for `bps` from the next frame on.
    pub fn set_bitrate(&mut self, bps: u32) {
        let mut info = openh264_sys2::SBitrateInfo { iLayer: openh264_sys2::SPATIAL_LAYER_ALL, iBitrate: bps.min(i32::MAX as u32) as i32 };
        // SAFETY: the encoder is initialized, and the option takes an `SBitrateInfo` it only reads.
        let rc = unsafe { self.enc.raw_api().set_option(openh264_sys2::ENCODER_OPTION_BITRATE, (&mut info as *mut openh264_sys2::SBitrateInfo).cast()) };
        if rc != 0 {
            tracing::debug!("screen: the encoder kept its bitrate ({rc})");
        }
    }

    fn encode_raw(&mut self, pic: &Picture) -> anyhow::Result<(FrameType, &[u8])> {
        let dims = (pic.width as usize, pic.height as usize);
        let src = YUVSlices::new((&pic.planes[0], &pic.planes[1], &pic.planes[2]), dims, (pic.stride(0), pic.stride(1), pic.stride(2)));
        let stream = self.enc.encode(&src)?;
        let kind = stream.frame_type();
        self.out.clear();
        stream.write_vec(&mut self.out);
        Ok((kind, &self.out))
    }

    /// Encode an I420 picture of this encoder's size: the H.264 (Annex B) and whether it is a
    /// full frame; empty when the rate control skipped it.
    pub fn encode(&mut self, pic: &Picture, keyframe: bool) -> anyhow::Result<(&[u8], bool)> {
        if (pic.width, pic.height, pic.format) != (self.width, self.height, Format::I420) {
            bail!("a {}x{} {:?} picture for a {}x{} encoder", pic.width, pic.height, pic.format, self.width, self.height);
        }
        if keyframe || self.frames == 0 {
            self.enc.force_intra_frame();
        }
        let (kind, _) = self.encode_raw(pic)?;
        let key = matches!(kind, FrameType::IDR | FrameType::I);
        if matches!(kind, FrameType::Skip | FrameType::Invalid) {
            self.out.clear();
        } else {
            self.frames += 1;
        }
        Ok((&self.out, key))
    }
}

/// What does the encoding.
enum Engine {
    Hardware(HwEncoder),
    Software(Box<SoftwareEncoder>),
}

/// One encoded frame, ready to send.
pub struct Encoded {
    pub data: Vec<u8>,
    pub keyframe: bool,
    pub width: u32,
    pub height: u32,
    /// The capture time handed in with its picture.
    pub captured_us: u64,
}

/// Encodes whatever size comes, starting over when it changes, at a bitrate that follows the
/// link: down when pictures pile up waiting to be sent, back up when they flow.
pub struct Video {
    max: (u32, u32),
    fps: u32,
    /// What the viewer asked for (0: from the size).
    asked: u32,
    /// The current aim, between [`FLOOR_BITRATE`] and the ceiling.
    target: u32,
    /// The bitrate the encoder was opened with or last told.
    applied: u32,
    /// The encoder aims higher for now, to make a still picture better.
    refining: bool,
    /// GPU encoders allowed (false: always software).
    hardware: bool,
    scaler: Scaler,
    picture: Picture,
    engine: Option<(Engine, (u32, u32))>,
    opened: Instant,
    keyframe: bool,
    /// Frames handed to the encoder and not out yet: (pts, capture time).
    pending: VecDeque<(i64, u64)>,
    next_pts: i64,
    /// Each side of the picture is this much of what fits in `max`: below 1 while this
    /// computer can't encode the full size at `fps`.
    scale: f64,
    /// Milliseconds an encode takes, smoothed.
    cost: f64,
    /// Half seconds since the size last changed.
    steady: u32,
}

/// The longest a refined frame may keep the link busy, and the most it gets, counted as the
/// bitrate it would be if every frame were its size.
const MAX_REFINE: Duration = Duration::from_millis(80);
const MAX_REFINE_BITRATE: u32 = 150_000_000;

/// How much smaller (on each side) a picture gets when encoding falls behind.
const STEP: f64 = 0.8;
/// The smallest share of the full size the stream goes down to.
const MIN_SCALE: f64 = 0.5;

impl Video {
    /// Frames no larger than `max`; `bitrate` 0 picks one from the size. On the GPU when it can.
    pub fn new(max: (u32, u32), fps: u32, bitrate: u32) -> Self {
        Self {
            max,
            fps,
            asked: bitrate,
            target: 0,
            applied: 0,
            refining: false,
            hardware: true,
            scaler: Scaler::default(),
            picture: Picture::default(),
            engine: None,
            opened: Instant::now(),
            keyframe: false,
            pending: VecDeque::new(),
            next_pts: 0,
            scale: 1.0,
            cost: 0.0,
            steady: 0,
        }
    }

    /// Always in software.
    pub fn software(max: (u32, u32), fps: u32, bitrate: u32) -> Self {
        Self { hardware: false, ..Self::new(max, fps, bitrate) }
    }

    /// The size a `w`×`h` capture is streamed at.
    pub fn size_for(&self, w: u32, h: u32) -> (u32, u32) {
        let (fw, fh) = fit(w, h, self.max.0, self.max.1);
        if self.scale >= 1.0 {
            return (fw, fh);
        }
        fit(w, h, (fw as f64 * self.scale) as u32, (fh as f64 * self.scale) as u32)
    }

    /// What encodes now: the GPU's encoder by name, or "software".
    pub fn encoder(&self) -> &'static str {
        match &self.engine {
            Some((Engine::Hardware(e), _)) => e.name(),
            Some((Engine::Software(_), _)) => "software (OpenH264)",
            None => "none yet",
        }
    }

    /// Keep up with the frame rate: a smaller picture when encoding one takes most of a
    /// frame's time, the full one again once there's room for it. Called every half second.
    fn pace(&mut self) {
        self.steady = self.steady.saturating_add(1);
        let budget = 1000.0 / self.fps.max(1) as f64;
        let next = if self.cost > budget * 0.85 && self.scale > MIN_SCALE {
            (self.scale * STEP).max(MIN_SCALE)
        // A step up costs about 1/STEP² (1.56×) as much: room for it, and a while since the
        // last change so it doesn't flip back and forth.
        } else if self.cost < budget * 0.45 && self.scale < 1.0 && self.steady >= 6 {
            (self.scale / STEP).min(1.0)
        } else {
            return;
        };
        tracing::info!("screen: encoding takes {:.1} ms, streaming at {:.0}% size", self.cost, next * 100.0);
        self.scale = next;
        self.steady = 0;
        // The next size is unknown until it's measured.
        self.cost = 0.0;
    }

    /// The share of the full size streamed now (1: all of it).
    pub fn scale(&self) -> f64 {
        self.scale
    }

    fn ceiling(&self, w: u32, h: u32) -> u32 {
        if self.asked > 0 { self.asked } else { auto_bitrate(w, h, self.fps) }
    }

    pub fn keyframe(&mut self) {
        self.keyframe = true;
    }

    /// The bitrate aimed at now.
    pub fn bitrate(&self) -> u32 {
        self.target
    }

    /// Follow the link: `congested` when pictures had to be dropped for want of room to send.
    pub fn adapt(&mut self, congested: bool) {
        self.pace();
        let Some((_, (w, h))) = &self.engine else { return };
        let ceiling = self.ceiling(*w, *h);
        let next = if congested { (self.target as f64 * 0.7) as u32 } else { (self.target as f64 * 1.15) as u32 };
        self.target = next.clamp(FLOOR_BITRATE.min(ceiling), ceiling);
        if congested {
            tracing::debug!("screen: the link is full, down to {} kbit/s", self.target / 1000);
        }
        self.apply_bitrate();
    }

    /// Tell the encoder about the aim, or open it again when it can't follow (rarely, and
    /// only for a real change).
    fn apply_bitrate(&mut self) {
        if self.target == self.applied {
            return;
        }
        let Some((engine, _)) = &mut self.engine else { return };
        match engine {
            Engine::Software(e) => {
                e.set_bitrate(self.target);
                self.applied = self.target;
            }
            Engine::Hardware(e) => {
                if e.set_bitrate(self.target) {
                    self.applied = self.target;
                } else {
                    let change = (self.target as f64 / self.applied.max(1) as f64 - 1.0).abs();
                    // Down at once when the link chokes (a full frame on a choked link is still
                    // better than a growing backlog); up only now and then.
                    let down = self.target < self.applied && change > 0.25;
                    if (down || change > 0.3) && self.opened.elapsed() >= REOPEN_EVERY {
                        self.engine = None;
                    }
                }
            }
        }
    }

    fn open(&mut self, w: u32, h: u32) -> anyhow::Result<()> {
        let ceiling = self.ceiling(w, h);
        self.target = if self.target == 0 { ceiling } else { self.target.min(ceiling) };
        let engine = match self.hardware.then(|| HwEncoder::open(w, h, self.fps, self.target)).flatten() {
            Some(e) => Engine::Hardware(e),
            None => Engine::Software(Box::new(SoftwareEncoder::new(w, h, self.fps, self.target)?)),
        };
        if self.engine.as_ref().is_none_or(|(old, _)| std::mem::discriminant(old) != std::mem::discriminant(&engine)) {
            let name = match &engine {
                Engine::Hardware(e) => e.name(),
                Engine::Software(_) => "software (OpenH264)",
            };
            tracing::info!("screen: encoding {w}x{h} at {} kbit/s on {name}", self.target / 1000);
        }
        self.engine = Some((engine, (w, h)));
        self.applied = self.target;
        self.opened = Instant::now();
        self.refining = false;
        // A new encoder starts with a full frame; nothing from the old one is coming.
        self.keyframe = true;
        self.pending.clear();
        Ok(())
    }

    /// Encode a picture that stopped changing again, better: with the bits the link has had
    /// time for since the last frame (`since`), instead of one frame's share.
    pub fn refine(&mut self, frame: &Frame, captured_us: u64, since: Duration) -> anyhow::Result<Vec<Encoded>> {
        // Not all of it, and never much: whatever comes next waits behind this frame.
        let time = since.mul_f64(0.8).min(MAX_REFINE);
        let share = (time.as_secs_f64() * self.fps as f64).max(1.0);
        let aim = ((self.target as f64 * share) as u32).min(MAX_REFINE_BITRATE);
        if aim > self.target && self.tell(aim) {
            self.refining = true;
        }
        let cost = self.cost;
        let out = self.compress(frame, captured_us);
        // One bigger frame now and then says nothing about keeping up.
        self.cost = cost;
        out
    }

    /// Tell the encoder to aim for `bps`; false when it can't as it runs.
    fn tell(&mut self, bps: u32) -> bool {
        match &mut self.engine {
            Some((Engine::Hardware(e), _)) => e.set_bitrate(bps),
            Some((Engine::Software(e), _)) => {
                e.set_bitrate(bps);
                true
            }
            None => false,
        }
    }

    /// Encode a captured picture; the frames that came out (usually just this one).
    pub fn encode(&mut self, frame: &Frame, captured_us: u64) -> anyhow::Result<Vec<Encoded>> {
        // Moving again: one frame's share each. (Not between refined frames: an encoder that is
        // told so holds the last one's size against the next.)
        if std::mem::take(&mut self.refining) {
            self.tell(self.applied);
        }
        self.compress(frame, captured_us)
    }

    fn compress(&mut self, frame: &Frame, captured_us: u64) -> anyhow::Result<Vec<Encoded>> {
        let (w, h) = self.size_for(frame.width, frame.height);
        if self.engine.as_ref().is_none_or(|(_, size)| *size != (w, h)) {
            self.open(w, h)?;
        }
        let started = Instant::now();
        let keyframe = std::mem::take(&mut self.keyframe);
        // Even sizes: a picture of odd width or height is scaled by under a pixel.
        let pixels = self.scaler.scale(&frame.data, frame.width, frame.height, w, h)?;
        let mut out = Vec::new();
        let (engine, _) = self.engine.as_mut().expect("opened above");
        match engine {
            Engine::Hardware(enc) => {
                self.picture.convert_from(pixels, w, h, frame.bgra, Format::Nv12);
                let pts = self.next_pts;
                self.next_pts += 1;
                self.pending.push_back((pts, captured_us));
                match enc.encode(&self.picture, pts, keyframe) {
                    Ok(packets) => {
                        for p in packets {
                            // The capture time of the picture this frame is.
                            while self.pending.front().is_some_and(|(q, _)| *q < p.pts) {
                                self.pending.pop_front();
                            }
                            let captured = self.pending.front().filter(|(q, _)| *q == p.pts).map_or(captured_us, |(_, c)| *c);
                            out.push(Encoded { data: p.data, keyframe: p.key, width: w, height: h, captured_us: captured });
                        }
                    }
                    Err(e) => {
                        // The GPU gave up (a driver reset, a lost device): software from here.
                        tracing::warn!("screen: {e:#}; encoding in software from now on");
                        self.hardware = false;
                        self.engine = None;
                        return Ok(out);
                    }
                }
            }
            Engine::Software(enc) => {
                self.picture.convert_from(pixels, w, h, frame.bgra, Format::I420);
                let (bytes, key) = enc.encode(&self.picture, keyframe)?;
                if !bytes.is_empty() {
                    out.push(Encoded { data: bytes.to_vec(), keyframe: key, width: w, height: h, captured_us });
                }
            }
        }
        let ms = started.elapsed().as_secs_f64() * 1000.0;
        // Full frames cost more and are rare: they don't decide the size.
        if !keyframe {
            self.cost = if self.cost == 0.0 { ms } else { self.cost * 0.8 + ms * 0.2 };
        }
        Ok(out)
    }
}

enum Decoding {
    Media(MediaDecoder),
    Software(H264Decoder),
}

/// Decodes a stream: on the GPU when it can, in software otherwise.
pub struct Decoder {
    dec: Decoding,
    /// Whether the last picture came from the GPU.
    hardware: bool,
}

impl Decoder {
    /// The best decoder here.
    pub fn new() -> anyhow::Result<Self> {
        if let Some(d) = MediaDecoder::open() {
            return Ok(Self { dec: Decoding::Media(d), hardware: false });
        }
        Self::software()
    }

    /// OpenH264's, always there.
    pub fn software() -> anyhow::Result<Self> {
        Ok(Self { dec: Decoding::Software(H264Decoder::new().context("couldn't start the H.264 decoder")?), hardware: false })
    }

    /// What decodes, for the log.
    pub fn name(&self) -> String {
        match &self.dec {
            Decoding::Media(d) if self.hardware => d.name().to_string(),
            Decoding::Media(d) if d.name().starts_with("software") => d.name().to_string(),
            Decoding::Media(d) => format!("{} (in software for now)", d.name()),
            Decoding::Software(_) => "software (OpenH264)".into(),
        }
    }

    /// Decode one frame into `out`; false when it gave no picture.
    pub fn decode(&mut self, h264: &[u8], out: &mut Picture) -> anyhow::Result<bool> {
        match &mut self.dec {
            Decoding::Media(d) => match d.decode(h264, out)? {
                Some(hw) => {
                    self.hardware = hw;
                    Ok(true)
                }
                None => Ok(false),
            },
            Decoding::Software(d) => {
                let Some(yuv) = d.decode(h264)? else { return Ok(false) };
                let (w, h) = yuv.dimensions();
                let (sy, su, sv) = yuv.strides();
                let planes = [yuv.y().as_ptr(), yuv.u().as_ptr(), yuv.v().as_ptr()];
                // SAFETY: the decoder's planes hold `strides` × rows bytes, alive for this call.
                unsafe { out.copy_from_raw(w as u32, h as u32, Format::I420, planes, [sy as i32, su as i32, sv as i32]) };
                Ok(true)
            }
        }
    }
}

/// BT.709 limited-range YUV to RGB, for a pixel of a decoded picture (tests and the probe).
pub fn rgb_at(pic: &Picture, x: u32, y: u32) -> [u8; 3] {
    let yv = pic.planes[0][(y * pic.width + x) as usize] as f32;
    let (cx, cy) = ((x / 2) as usize, (y / 2) as usize);
    let (u, v) = match pic.format {
        Format::Nv12 => {
            let i = cy * pic.stride(1) + cx * 2;
            (pic.planes[1][i] as f32, pic.planes[1][i + 1] as f32)
        }
        Format::I420 => (pic.planes[1][cy * pic.stride(1) + cx] as f32, pic.planes[2][cy * pic.stride(2) + cx] as f32),
    };
    let (yf, uf, vf) = ((yv - 16.0) * 255.0 / 219.0, (u - 128.0) * 255.0 / 224.0, (v - 128.0) * 255.0 / 224.0);
    let r = yf + 1.5748 * vf;
    let g = yf - 0.1873 * uf - 0.4681 * vf;
    let b = yf + 1.8556 * uf;
    [r.clamp(0.0, 255.0) as u8, g.clamp(0.0, 255.0) as u8, b.clamp(0.0, 255.0) as u8]
}

/// A decoded picture as RGBA (tests and the probe; the viewer converts on the GPU).
pub fn to_rgba(pic: &Picture) -> Vec<u8> {
    let mut out = Vec::with_capacity((pic.width * pic.height * 4) as usize);
    for y in 0..pic.height {
        for x in 0..pic.width {
            let [r, g, b] = rgb_at(pic, x, y);
            out.extend_from_slice(&[r, g, b, 255]);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn split_picture(w: u32, h: u32) -> Frame {
        // Left half red, right half blue.
        let mut px = vec![0u8; (w * h * 4) as usize];
        for (i, p) in px.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            let x = i as u32 % w;
            p.copy_from_slice(if x < w / 2 { &[220, 20, 20, 255] } else { &[20, 20, 220, 255] });
        }
        Frame { width: w, height: h, data: px, bgra: false }
    }

    /// Encode with `video`, decode with `dec`, check the colours.
    fn round_trip(mut video: Video, mut dec: Decoder) {
        let (w, h) = (320u32, 240u32);
        let frame = split_picture(w, h);
        let mut pic = Picture::default();
        let mut shown = false;
        for i in 0..5 {
            for f in video.encode(&frame, i).unwrap() {
                assert_eq!((f.width, f.height), (w, h));
                if i == 0 {
                    assert!(f.keyframe, "the first frame is a full one ({})", video.encoder());
                }
                shown |= dec.decode(&f.data, &mut pic).unwrap();
            }
        }
        assert!(shown, "no picture from {} through {}", video.encoder(), dec.name());
        assert_eq!((pic.width, pic.height), (w, h));
        let (left, right) = (rgb_at(&pic, 40, 120), rgb_at(&pic, 280, 120));
        assert!(left[0] > 150 && left[2] < 90, "{left:?}");
        assert!(right[2] > 150 && right[0] < 90, "{right:?}");
    }

    #[test]
    fn a_picture_survives_software_encoding() {
        round_trip(Video::software((1920, 1080), 30, 0), Decoder::software().unwrap());
    }

    /// The GPU's encoder and decoder, where this computer has them (with mothr-media built).
    #[test]
    fn a_picture_survives_the_gpu() {
        if crate::media::lib().is_none() {
            eprintln!("no mothr-media: skipped");
            return;
        }
        let (video, decoder) = (Video::new((1920, 1080), 30, 0), Decoder::new().unwrap());
        eprintln!("decoding on {}", decoder.name());
        round_trip(video, decoder);
    }

    #[test]
    fn the_bitrate_follows_the_link() {
        let frame = Frame { width: 640, height: 480, data: vec![90; 640 * 480 * 4], bgra: false };
        let mut video = Video::software((1920, 1080), 60, 8_000_000);
        video.encode(&frame, 0).unwrap();
        assert_eq!(video.bitrate(), 8_000_000);
        for _ in 0..20 {
            video.adapt(true);
        }
        assert_eq!(video.bitrate(), FLOOR_BITRATE);
        for _ in 0..40 {
            video.adapt(false);
        }
        assert_eq!(video.bitrate(), 8_000_000, "never above what was asked");
        video.encode(&frame, 1).unwrap();
    }

    #[test]
    fn a_still_picture_gets_sharper() {
        // Noise is the hardest there is: one frame's bits don't get near it.
        let mut seed = 7u32;
        let data = (0..640 * 480 * 4)
            .map(|_| {
                seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                (seed >> 24) as u8
            })
            .collect();
        let frame = Frame { width: 640, height: 480, data, bgra: false };
        let mut source = Picture::default();
        source.convert_from(&frame.data, 640, 480, false, Format::I420);
        let off = |p: &Picture| p.planes[0].iter().zip(&source.planes[0]).map(|(a, b)| (*a as f64 - *b as f64).powi(2)).sum::<f64>();
        let (mut video, mut dec, mut pic) = (Video::software((640, 480), 60, 2_000_000), Decoder::software().unwrap(), Picture::default());
        for i in 0..20 {
            for f in video.encode(&frame, i).unwrap() {
                dec.decode(&f.data, &mut pic).unwrap();
            }
        }
        let before = off(&pic);
        for i in 20..26 {
            for f in video.refine(&frame, i, Duration::from_millis(150)).unwrap() {
                assert!(!f.keyframe);
                dec.decode(&f.data, &mut pic).unwrap();
            }
        }
        assert!(off(&pic) <= before, "{} then {}", before, off(&pic));
        assert_eq!(video.bitrate(), 2_000_000);
    }

    #[test]
    fn a_slow_computer_streams_smaller_pictures() {
        let mut video = Video::software((3840, 2160), 60, 0);
        assert_eq!(video.size_for(3840, 2160), (3840, 2160));
        // 25 ms a frame at 60 fps (16.7 ms): smaller, down to half each side at most.
        for _ in 0..4 {
            video.cost = 25.0;
            video.pace();
        }
        assert_eq!(video.scale(), MIN_SCALE);
        assert_eq!(video.size_for(3840, 2160), (1920, 1080));
        // Plenty of room: back up, but only after a while at each size.
        video.cost = 4.0;
        video.pace();
        assert_eq!(video.scale(), MIN_SCALE);
        for _ in 0..40 {
            video.cost = 4.0;
            video.pace();
        }
        assert_eq!(video.scale(), 1.0);
    }

    #[test]
    fn bigger_screens_are_scaled_down() {
        let frame = Frame { width: 640, height: 480, data: vec![128; 640 * 480 * 4], bgra: true };
        let mut video = Video::software((320, 320), 30, 0);
        let out = video.encode(&frame, 0).unwrap();
        assert_eq!((out[0].width, out[0].height), (320, 240));
    }

    #[test]
    fn pictures_fit_and_stay_even() {
        assert_eq!(fit(3840, 2160, 1920, 1080), (1920, 1080));
        assert_eq!(fit(1920, 1080, 3840, 2160), (1920, 1080));
        assert_eq!(fit(2560, 1600, 1920, 1080), (1728, 1080));
        assert_eq!(fit(1366, 767, 4000, 4000), (1366, 766));
    }
}
