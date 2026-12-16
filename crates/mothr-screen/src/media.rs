//! The GPUs' own H.264 encoders and decoders, through mothr-media (`native/`: a minimal FFmpeg
//! behind a small C interface), loaded at run time. Without it, or when no GPU here can do the
//! work, [`crate::codec`] uses the software codec instead.
//!
//! | | encoders, tried in order | decoders |
//! | --- | --- | --- |
//! | Linux | NVENC (NVIDIA), VA-API (AMD, Intel) | NVDEC, VA-API, then FFmpeg in software |
//! | Windows | NVENC, AMF (AMD), Media Foundation (Intel, others) | D3D11VA (every GPU), then software |
//! | macOS | VideoToolbox | VideoToolbox, then software |
//!
//! `MOTHR_MEDIA=<file>` loads that library instead of the one next to the program;
//! `MOTHR_SCREEN_SOFTWARE=1` leaves the GPU out.

use crate::yuv::{Format, Picture};
use anyhow::{Context as _, bail};
use std::ffi::{CStr, CString, c_char};
use std::path::PathBuf;
use std::ptr::NonNull;
use std::sync::{Mutex, OnceLock};

/// mothr-media's interface version this code speaks (`MM_ABI` in media.h).
const ABI: i32 = 1;

#[cfg(target_os = "linux")]
const FILE: &str = "libmothr-media.so";
#[cfg(windows)]
const FILE: &str = "mothr-media.dll";
#[cfg(target_os = "macos")]
const FILE: &str = "libmothr-media.dylib";

#[cfg(target_os = "linux")]
const ENCODERS: &[(&str, &str)] = &[("h264_nvenc", "NVENC"), ("h264_vaapi", "VA-API")];
#[cfg(windows)]
const ENCODERS: &[(&str, &str)] = &[("h264_nvenc", "NVENC"), ("h264_amf", "AMF"), ("h264_mf", "Media Foundation")];
#[cfg(target_os = "macos")]
const ENCODERS: &[(&str, &str)] = &[("h264_videotoolbox", "VideoToolbox")];

#[cfg(target_os = "linux")]
const DECODERS: &[(&str, &str)] = &[("cuda", "NVDEC"), ("vaapi", "VA-API")];
#[cfg(windows)]
const DECODERS: &[(&str, &str)] = &[("d3d11va", "D3D11VA")];
#[cfg(target_os = "macos")]
const DECODERS: &[(&str, &str)] = &[("videotoolbox", "VideoToolbox")];

#[repr(C)]
struct MmPacket {
    data: *const u8,
    size: i32,
    key: i32,
    pts: i64,
}

#[repr(C)]
struct MmPicture {
    width: i32,
    height: i32,
    format: i32,
    hardware: i32,
    planes: [*const u8; 3],
    strides: [i32; 3],
}

#[repr(C)]
struct MmEnc {
    _private: [u8; 0],
}

#[repr(C)]
struct MmDec {
    _private: [u8; 0],
}

type EncOpen = unsafe extern "C" fn(*const c_char, i32, i32, i32, i32, *mut c_char, i32) -> *mut MmEnc;
type EncSend = unsafe extern "C" fn(*mut MmEnc, *const u8, i32, *const u8, i32, i64, i32) -> i32;
type EncReceive = unsafe extern "C" fn(*mut MmEnc, *mut MmPacket) -> i32;
type EncBitrate = unsafe extern "C" fn(*mut MmEnc, i32) -> i32;
type EncClose = unsafe extern "C" fn(*mut MmEnc);
type DecOpen = unsafe extern "C" fn(*const c_char, *mut c_char, i32) -> *mut MmDec;
type DecSend = unsafe extern "C" fn(*mut MmDec, *const u8, i32) -> i32;
type DecReceive = unsafe extern "C" fn(*mut MmDec, *mut MmPicture) -> i32;
type DecClose = unsafe extern "C" fn(*mut MmDec);

/// The loaded library.
pub struct Lib {
    enc_open: EncOpen,
    enc_send: EncSend,
    enc_receive: EncReceive,
    enc_bitrate: EncBitrate,
    enc_close: EncClose,
    dec_open: DecOpen,
    dec_send: DecSend,
    dec_receive: DecReceive,
    dec_close: DecClose,
    _lib: libloading::Library,
}

/// mothr-media, loaded once; `None` when it isn't there (or the GPU is turned off).
pub fn lib() -> Option<&'static Lib> {
    static LIB: OnceLock<Option<Lib>> = OnceLock::new();
    LIB.get_or_init(|| {
        if std::env::var_os("MOTHR_SCREEN_SOFTWARE").is_some_and(|v| !v.is_empty() && v != "0") {
            tracing::info!("screen: hardware video turned off (MOTHR_SCREEN_SOFTWARE)");
            return None;
        }
        let mut why = Vec::new();
        for path in candidates() {
            if !path.is_file() {
                continue;
            }
            match load(&path) {
                Ok(lib) => {
                    tracing::info!("screen: hardware video through {}", path.display());
                    return Some(lib);
                }
                Err(e) => why.push(format!("{}: {e:#}", path.display())),
            }
        }
        if why.is_empty() {
            tracing::info!("screen: no {FILE} next to Mothr; video is encoded in software");
        } else {
            tracing::warn!("screen: couldn't load {FILE} ({}); video is encoded in software", why.join("; "));
        }
        None
    })
    .as_ref()
}

fn candidates() -> Vec<PathBuf> {
    let mut paths = Vec::new();
    if let Some(p) = std::env::var_os("MOTHR_MEDIA").filter(|p| !p.is_empty()) {
        paths.push(PathBuf::from(p));
    }
    if let Some(dir) = std::env::current_exe().ok().and_then(|e| e.parent().map(|p| p.to_path_buf())) {
        paths.push(dir.join(FILE));
        // While developing: what native/build.sh writes to target/mothr-media/out, from the
        // program in target/<profile>/ or a test or example further down.
        paths.extend(dir.ancestors().take(6).map(|a| a.join("mothr-media/out").join(FILE)));
    }
    paths
}

fn load(path: &std::path::Path) -> anyhow::Result<Lib> {
    // SAFETY: mothr-media runs no code when loaded (FFmpeg's static libraries have no
    // constructors that matter), and every symbol is checked against the interface version
    // before use; the signatures match media.h for that version.
    unsafe {
        let lib = libloading::Library::new(path)?;
        let abi: libloading::Symbol<unsafe extern "C" fn() -> i32> = lib.get(b"mm_abi\0")?;
        let version = abi();
        if version != ABI {
            bail!("interface {version}, this Mothr speaks {ABI}");
        }
        Ok(Lib {
            enc_open: *lib.get(b"mm_enc_open\0")?,
            enc_send: *lib.get(b"mm_enc_send\0")?,
            enc_receive: *lib.get(b"mm_enc_receive\0")?,
            enc_bitrate: *lib.get(b"mm_enc_bitrate\0")?,
            enc_close: *lib.get(b"mm_enc_close\0")?,
            dec_open: *lib.get(b"mm_dec_open\0")?,
            dec_send: *lib.get(b"mm_dec_send\0")?,
            dec_receive: *lib.get(b"mm_dec_receive\0")?,
            dec_close: *lib.get(b"mm_dec_close\0")?,
            _lib: lib,
        })
    }
}

fn message(buf: &[c_char]) -> String {
    // SAFETY: the library writes a NUL-terminated string into the buffer (or leaves it zeroed).
    unsafe { CStr::from_ptr(buf.as_ptr()) }.to_string_lossy().into_owned()
}

/// Encoders that failed here once aren't tried again; the one that worked is tried first.
static ENCODER_LUCK: Mutex<(Option<usize>, Vec<usize>)> = Mutex::new((None, Vec::new()));

/// One encoded frame.
pub struct Packet {
    pub data: Vec<u8>,
    pub key: bool,
    pub pts: i64,
}

/// A GPU's H.264 encoder.
pub struct HwEncoder {
    lib: &'static Lib,
    enc: NonNull<MmEnc>,
    name: &'static str,
    /// Follows a new bitrate as it runs (otherwise it has to be opened again).
    dynamic: bool,
}

// SAFETY: an encoder is used from one thread at a time (it's behind &mut self).
unsafe impl Send for HwEncoder {}

impl HwEncoder {
    /// The first GPU encoder here that takes `width`×`height` at `fps`; `None` when there's none.
    pub fn open(width: u32, height: u32, fps: u32, bitrate: u32) -> Option<Self> {
        let lib = lib()?;
        let (first, failed) = ENCODER_LUCK.lock().map(|l| l.clone()).unwrap_or_default();
        let order = first.into_iter().chain((0..ENCODERS.len()).filter(move |i| Some(*i) != first));
        for i in order.filter(|i| !failed.contains(i)) {
            let (codec, name) = ENCODERS[i];
            let c = CString::new(codec).expect("no NUL in a codec name");
            let mut err = [0 as c_char; 256];
            // SAFETY: `c` and `err` outlive the call; the library writes at most err.len() bytes.
            let enc = unsafe { (lib.enc_open)(c.as_ptr(), width as i32, height as i32, fps as i32, bitrate.min(i32::MAX as u32) as i32, err.as_mut_ptr(), err.len() as i32) };
            match NonNull::new(enc) {
                Some(enc) => {
                    if let Ok(mut l) = ENCODER_LUCK.lock() {
                        l.0 = Some(i);
                    }
                    let mut me = Self { lib, enc, name, dynamic: false };
                    // SAFETY: a live encoder.
                    me.dynamic = unsafe { (lib.enc_bitrate)(me.enc.as_ptr(), bitrate.min(i32::MAX as u32) as i32) } == 1;
                    return Some(me);
                }
                None => {
                    tracing::debug!("screen: no {name} here: {}", message(&err));
                    // A size the GPU refuses isn't the GPU missing: only a GPU that never
                    // opened is crossed off.
                    if first != Some(i)
                        && let Ok(mut l) = ENCODER_LUCK.lock()
                    {
                        l.1.push(i);
                    }
                }
            }
        }
        None
    }

    pub fn name(&self) -> &'static str {
        self.name
    }

    /// Aim for `bps`; false when this encoder can't change it while it runs.
    pub fn set_bitrate(&mut self, bps: u32) -> bool {
        // SAFETY: a live encoder.
        self.dynamic && unsafe { (self.lib.enc_bitrate)(self.enc.as_ptr(), bps.min(i32::MAX as u32) as i32) } == 1
    }

    /// Encode an NV12 picture; the frames that came out (usually just this one).
    pub fn encode(&mut self, pic: &Picture, pts: i64, keyframe: bool) -> anyhow::Result<Vec<Packet>> {
        if pic.format != Format::Nv12 {
            bail!("the GPU encodes NV12");
        }
        // SAFETY: the planes are as long as their strides × rows; the library copies them
        // before returning.
        let rc = unsafe { (self.lib.enc_send)(self.enc.as_ptr(), pic.planes[0].as_ptr(), pic.stride(0) as i32, pic.planes[1].as_ptr(), pic.stride(1) as i32, pts, keyframe as i32) };
        if rc < 0 {
            bail!("{} couldn't take the picture ({rc})", self.name);
        }
        let mut out = Vec::new();
        loop {
            let mut pkt = MmPacket { data: std::ptr::null(), size: 0, key: 0, pts: 0 };
            // SAFETY: a live encoder; the packet stays valid until the next call, and is copied.
            let rc = unsafe { (self.lib.enc_receive)(self.enc.as_ptr(), &mut pkt) };
            if rc < 0 {
                bail!("{} failed ({rc})", self.name);
            }
            if rc == 0 {
                break;
            }
            // SAFETY: `size` bytes at `data`, until the next call.
            let data = unsafe { std::slice::from_raw_parts(pkt.data, pkt.size.max(0) as usize) }.to_vec();
            out.push(Packet { data, key: pkt.key != 0, pts: pkt.pts });
        }
        Ok(out)
    }
}

impl Drop for HwEncoder {
    fn drop(&mut self) {
        // SAFETY: closed once, here.
        unsafe { (self.lib.enc_close)(self.enc.as_ptr()) }
    }
}

/// An H.264 decoder from mothr-media: a GPU's, or FFmpeg's own in software.
pub struct MediaDecoder {
    lib: &'static Lib,
    dec: NonNull<MmDec>,
    name: &'static str,
}

// SAFETY: used from one thread at a time.
unsafe impl Send for MediaDecoder {}

impl MediaDecoder {
    /// The first GPU decoder here, else FFmpeg's in software; `None` without mothr-media.
    pub fn open() -> Option<Self> {
        let lib = lib()?;
        for &(hw, name) in DECODERS.iter().chain([("", "software (FFmpeg)")].iter()) {
            match Self::open_one(lib, hw, name) {
                Ok(d) => return Some(d),
                Err(e) => tracing::debug!("screen: no {name} decoder here: {e}"),
            }
        }
        None
    }

    fn open_one(lib: &'static Lib, hw: &str, name: &'static str) -> anyhow::Result<Self> {
        let c = CString::new(hw)?;
        let mut err = [0 as c_char; 256];
        // SAFETY: as for the encoder.
        let dec = unsafe { (lib.dec_open)(c.as_ptr(), err.as_mut_ptr(), err.len() as i32) };
        let dec = NonNull::new(dec).with_context(|| message(&err))?;
        Ok(Self { lib, dec, name })
    }

    pub fn name(&self) -> &'static str {
        self.name
    }

    /// Decode one frame into `out`; false when it gave no picture (yet). `hardware` says
    /// whether the GPU decoded it.
    pub fn decode(&mut self, h264: &[u8], out: &mut Picture) -> anyhow::Result<Option<bool>> {
        // SAFETY: a live decoder; the library copies the bytes.
        let rc = unsafe { (self.lib.dec_send)(self.dec.as_ptr(), h264.as_ptr(), h264.len().min(i32::MAX as usize) as i32) };
        if rc < 0 {
            bail!("the frame didn't decode ({rc})");
        }
        let mut got = None;
        loop {
            let mut pic = MmPicture { width: 0, height: 0, format: 0, hardware: 0, planes: [std::ptr::null(); 3], strides: [0; 3] };
            // SAFETY: a live decoder; the picture stays valid until the next call.
            let rc = unsafe { (self.lib.dec_receive)(self.dec.as_ptr(), &mut pic) };
            if rc < 0 {
                bail!("the frame didn't decode ({rc})");
            }
            if rc == 0 {
                return Ok(got);
            }
            let format = if pic.format == 0 { Format::Nv12 } else { Format::I420 };
            // SAFETY: the library hands planes of `strides` × rows bytes, valid until the next call.
            unsafe { out.copy_from_raw(pic.width as u32, pic.height as u32, format, pic.planes, pic.strides) };
            got = Some(pic.hardware != 0);
        }
    }
}

impl Drop for MediaDecoder {
    fn drop(&mut self) {
        // SAFETY: closed once, here.
        unsafe { (self.lib.dec_close)(self.dec.as_ptr()) }
    }
}
