//! H.264 stream for viewers that can decode it (WebCodecs), instead of JPEG pictures.
//!
//! JPEGs are sent whole or as changed areas: when much of the screen moves
//! (scrolling, a window dragged), every frame costs as much as a still picture,
//! and a 1 MB/s relay carries few of them. A video codec sends only how the
//! picture moved. Measured on 1080p desktop scenes: scrolling text that took ~5 MB/s
//! as JPEG areas stays sharp at 120-200 KB/s.
//!
//! The encoder is OpenH264, in "camera" mode: its screen-content mode took ~50 ms
//! per 1080p frame against ~15. It is not built into the app: the app downloads
//! Cisco's own build from Cisco (`prepare`), as Firefox does, because Cisco's
//! H.264 patent license covers only that binary. The file is checked against the
//! known hashes of Cisco's releases before it is loaded. Until it is there (first
//! run, no Internet) viewers get JPEG pictures as before.
//!
//! One encoder per viewer, fed only frames that changed. Frames depend on the ones before, so none can be dropped after
//! encoding: the streamer skips before it instead, and the viewer asks for a
//! key frame (`keyframe` message) whenever it lost track.
//!
//! Wire format (`secure::KIND_VIDEO`): flags (u8, bit 0 = key frame), width and
//! height of the picture (u16 LE), then one H.264 access unit in Annex B format.
//! The JavaScript side is `client/src/videoStream.ts`.

use openh264::encoder::{
    BitRate, ColorPrimaries, Complexity, Encoder, EncoderConfig, FrameRate, FrameType, MatrixCoefficients, RateControlMode,
    TransferCharacteristics, UsageType, VuiConfig,
};
use openh264::formats::{BgraSliceU8, RgbaSliceU8, YUVBuffer};
use openh264::{OpenH264API, Timestamp};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

/// Codec name the viewer lists in `set_quality` (`video`) when it can decode the stream.
pub const CODEC_H264: &str = "h264";
/// Flag of a key frame, which the viewer can start decoding from.
const FLAG_KEY: u8 = 1;
/// Frame rate the rate control plans for: frames come only when the screen changes,
/// up to ~60 per second.
const PLANNED_FPS: f32 = 30.0;

/// Largest picture OpenH264 encodes ("max resolution 3840x2160 horizontal or 2160x3840 vertical").
const MAX_LONG_SIDE: f32 = 3840.0;
const MAX_SHORT_SIDE: f32 = 2160.0;

/// `scale` (the viewer's profile), lowered so that a `width` x `height` capture fits
/// the encoder: wider monitors (5120x1440, 8K) are sent smaller.
pub fn fit_scale(width: u32, height: u32, scale: f32) -> f32 {
    let (long, short) = (width.max(height) as f32, width.min(height) as f32);
    let fit = (MAX_LONG_SIDE / long).min(MAX_SHORT_SIDE / short).min(1.0);
    // A little under: sizes are rounded after scaling
    if scale * long > MAX_LONG_SIDE || scale * short > MAX_SHORT_SIDE { fit * 0.999 } else { scale }
}

/// Order of the 4 bytes of each pixel handed to the encoder.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Pixels {
    Rgba,
    Bgra,
}

/// One encoded picture.
pub struct VideoFrame {
    pub key: bool,
    pub width: u32,
    pub height: u32,
    pub data: Vec<u8>,
}

impl VideoFrame {
    /// `KIND_VIDEO` payload.
    pub fn pack(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(5 + self.data.len());
        out.push(if self.key { FLAG_KEY } else { 0 });
        out.extend_from_slice(&(self.width as u16).to_le_bytes());
        out.extend_from_slice(&(self.height as u16).to_le_bytes());
        out.extend_from_slice(&self.data);
        out
    }
}

/// The H.264 encoder of one viewer's stream.
pub struct VideoEncoder {
    encoder: Option<Encoder>,
    yuv: Option<YUVBuffer>,
    /// Target in kbit/s, changed on the running encoder (`set_bitrate`).
    bitrate_kbps: u32,
    key_wanted: bool,
    started: Instant,
    /// The running encoder was already asked to use several threads (`enable_threads`).
    threads_set: bool,
    /// Threads (and slices) per picture.
    threads: u16,
}

impl VideoEncoder {
    pub fn new(bitrate_kbps: u32) -> Self {
        Self { encoder: None, yuv: None, bitrate_kbps: bitrate_kbps.max(100), key_wanted: true, started: Instant::now(), threads_set: false, threads: encoder_threads() }
    }

    pub fn bitrate_kbps(&self) -> u32 {
        self.bitrate_kbps
    }

    /// New target, set on the running encoder: no new encoder and no key frame, which
    /// would cost 20-40 P frames just when the link got slower. If OpenH264 refuses
    /// it, the next frame starts a new encoder at the new target, as a key frame.
    pub fn set_bitrate(&mut self, kbps: u32) {
        let kbps = kbps.max(100);
        if kbps == self.bitrate_kbps {
            return;
        }
        let raising = kbps > self.bitrate_kbps;
        self.bitrate_kbps = kbps;
        // With several slices OpenH264 takes a lower target on the fly but ignores a
        // higher one (measured: frames stayed as small as at the lowest target). Raises
        // come only after the link did well for a while: a new encoder, with a key frame
        let multi_slice = self.threads_set && self.threads >= 2;
        if let Some(encoder) = &mut self.encoder
            && ((raising && multi_slice) || !apply_bitrate(encoder, kbps, raising))
        {
            self.encoder = None;
        }
    }

    /// The next frame will be a key frame.
    pub fn request_keyframe(&mut self) {
        self.key_wanted = true;
    }

    /// Encodes a `width` x `height` picture of 4-byte pixels. Odd sizes lose their
    /// last column or row (4:2:0 needs even ones).
    pub fn encode(&mut self, data: &[u8], width: u32, height: u32, pixels: Pixels) -> Result<VideoFrame, String> {
        let (w, h) = (width & !1, height & !1);
        if w < 16 || h < 16 || data.len() < width as usize * height as usize * 4 {
            return Err(format!("Immagine non valida per il video: {}x{}", width, height));
        }
        let cropped;
        let data = if (w, h) == (width, height) {
            &data[..w as usize * h as usize * 4]
        } else {
            let stride = width as usize * 4;
            cropped = (0..h as usize).flat_map(|y| &data[y * stride..y * stride + w as usize * 4]).copied().collect::<Vec<u8>>();
            &cropped[..]
        };
        let size = (w as usize, h as usize);
        let yuv = match &mut self.yuv {
            Some(yuv) if yuv_size(yuv) == size => yuv,
            slot => {
                // A new size: a new encoder, with a key frame. The wrapper would start the
                // old one over by itself, but at the target it was created with, not the
                // one set since then (`set_bitrate`)
                self.key_wanted = true;
                self.encoder = None;
                slot.insert(YUVBuffer::new(size.0, size.1))
            }
        };
        match pixels {
            Pixels::Rgba => yuv.read_rgba8(RgbaSliceU8::new(data, size)),
            Pixels::Bgra => yuv.read_bgra8(BgraSliceU8::new(data, size)),
        }
        let encoder = match &mut self.encoder {
            Some(encoder) => encoder,
            slot => {
                self.key_wanted = true;
                self.threads_set = false;
                slot.insert(new_encoder(self.bitrate_kbps)?)
            }
        };
        let at = Timestamp::from_millis(self.started.elapsed().as_millis() as u64);
        // The wrapper sets the encoder up at its first frame, with one slice on one
        // thread. That first frame is only to set it up: thrown away, then OpenH264 is
        // switched to several slices and threads and starts over, and the frame is
        // encoded again (as a key frame) for the viewer. Once per encoder
        if !std::mem::replace(&mut self.threads_set, true) && self.threads >= 2 {
            encoder.encode_at(&*yuv, at).map_err(|e| format!("Codifica H.264 non riuscita: {}", e))?;
            enable_threads(encoder, self.threads);
            // Whatever happened, the viewer never saw that frame: nothing may refer to it
            self.key_wanted = true;
        }
        if std::mem::take(&mut self.key_wanted) {
            encoder.force_intra_frame();
        }
        let stream = encoder.encode_at(&*yuv, at).map_err(|e| format!("Codifica H.264 non riuscita: {}", e))?;
        let key = matches!(stream.frame_type(), FrameType::IDR | FrameType::I);
        Ok(VideoFrame { key, width: w, height: h, data: stream.to_vec() })
    }
}

fn yuv_size(yuv: &YUVBuffer) -> (usize, usize) {
    use openh264::formats::YUVSource;
    yuv.dimensions()
}

/// Cisco's OpenH264 release that is downloaded, and its file for this platform.
const CISCO_VERSION: &str = "2.7.0";
#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
const CISCO_FILE: Option<&str> = Some("libopenh264-2.7.0-linux64.8.so");
#[cfg(all(target_os = "linux", target_arch = "aarch64"))]
const CISCO_FILE: Option<&str> = Some("libopenh264-2.7.0-linux-arm64.8.so");
#[cfg(all(windows, target_arch = "x86_64"))]
const CISCO_FILE: Option<&str> = Some("openh264-2.7.0-win64.dll");
#[cfg(all(windows, target_arch = "aarch64"))]
const CISCO_FILE: Option<&str> = Some("openh264-2.7.0-win-arm64.dll");
#[cfg(not(any(
    all(target_os = "linux", any(target_arch = "x86_64", target_arch = "aarch64")),
    all(windows, any(target_arch = "x86_64", target_arch = "aarch64"))
)))]
const CISCO_FILE: Option<&str> = None;
/// Cisco publishes each file compressed with bzip2 under this address.
const CISCO_URL: &str = "https://ciscobinary.openh264.org/";
/// After a failed download (no Internet, say) the next viewer tries again after this long.
const RETRY_AFTER: Duration = Duration::from_secs(600);
/// A larger download is not one of Cisco's libraries (they are ~1-2 MB).
const MAX_DOWNLOAD: usize = 16 << 20;

/// The library, once it is on disk and checked.
static LIBRARY: OnceLock<PathBuf> = OnceLock::new();
/// The user lets the app use Cisco's codec (settings, `video_codec`).
static ENABLED: AtomicBool = AtomicBool::new(true);
/// When the last download started (`None`: none yet).
static LAST_TRY: Mutex<Option<Instant>> = Mutex::new(None);

/// Where the library lives: `NOVADESK_OPENH264` (tests, development) or the app's data folder.
fn library_path() -> Option<PathBuf> {
    if let Some(path) = std::env::var_os("NOVADESK_OPENH264") {
        return Some(PathBuf::from(path));
    }
    Some(dirs::data_local_dir()?.join(crate::channel::DIR_NAME).join("codec").join(CISCO_FILE?))
}

/// Turns the use of Cisco's codec on or off (settings). Turned on, the library is
/// downloaded now if it is not there yet.
pub fn set_enabled(enabled: bool) {
    let was = ENABLED.swap(enabled, Ordering::AcqRel);
    if enabled && !was {
        *LAST_TRY.lock().unwrap() = None;
        prepare();
    }
}

/// Whether hosts can send video now. If not, starts getting the library ready
/// in the background, for the next viewers.
pub fn available() -> bool {
    if !ENABLED.load(Ordering::Acquire) {
        return false;
    }
    if LIBRARY.get().is_some() {
        return true;
    }
    prepare();
    false
}

/// Loads Cisco's library if it is already on disk, otherwise downloads it in the
/// background (at most once every `RETRY_AFTER`).
pub fn prepare() {
    if LIBRARY.get().is_some() || !ENABLED.load(Ordering::Acquire) {
        return;
    }
    let Some(path) = library_path() else { return };
    {
        let mut last = LAST_TRY.lock().unwrap();
        if last.is_some_and(|at| at.elapsed() < RETRY_AFTER) {
            return;
        }
        *last = Some(Instant::now());
    }
    if OpenH264API::from_blob_path(&path).is_ok() {
        let _ = LIBRARY.set(path);
        return;
    }
    if std::env::var_os("NOVADESK_OPENH264").is_some() {
        eprintln!("⚠️ [NovaDesk Video] {} non è una libreria OpenH264 di Cisco riconosciuta", path.display());
        return;
    }
    std::thread::spawn(move || match download(&path) {
        Ok(()) => {
            println!("🎞️ [NovaDesk Video] Codec H.264 di Cisco pronto ({})", path.display());
            let _ = LIBRARY.set(path);
        }
        Err(e) => eprintln!("ℹ️ [NovaDesk Video] Codec H.264 non scaricato ({}): immagini JPEG per ora", e),
    });
}

/// Downloads Cisco's library to `path`, checked before it takes its place.
fn download(path: &std::path::Path) -> Result<(), String> {
    use std::io::Read;
    let file = CISCO_FILE.ok_or("piattaforma senza codec di Cisco")?;
    let url = format!("{}{}.bz2", CISCO_URL, file);
    let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().map_err(|e| e.to_string())?;
    let compressed = runtime.block_on(async {
        // reqwest comes without a TLS crypto provider here (see tauri-plugin-updater)
        let _ = rustls::crypto::ring::default_provider().install_default();
        let client = reqwest::Client::builder().timeout(Duration::from_secs(60)).build().map_err(|e| e.to_string())?;
        let response = client.get(&url).send().await.map_err(|e| e.to_string())?;
        if !response.status().is_success() {
            return Err(format!("{} da {}", response.status(), url));
        }
        let bytes = response.bytes().await.map_err(|e| e.to_string())?;
        Ok::<_, String>(bytes)
    })?;
    let mut library = Vec::new();
    bzip2::read::BzDecoder::new(&compressed[..])
        .take(MAX_DOWNLOAD as u64 + 1)
        .read_to_end(&mut library)
        .map_err(|e| format!("archivio non valido: {}", e))?;
    if library.len() > MAX_DOWNLOAD {
        return Err("file troppo grande".into());
    }
    let dir = path.parent().ok_or("cartella non valida")?;
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let partial = path.with_extension(format!("{}.part", std::process::id()));
    std::fs::write(&partial, &library).map_err(|e| e.to_string())?;
    // Checked against the hashes of Cisco's releases before it can be loaded
    if let Err(e) = OpenH264API::from_blob_path(&partial) {
        let _ = std::fs::remove_file(&partial);
        return Err(format!("non è la libreria di Cisco {} attesa: {}", CISCO_VERSION, e));
    }
    std::fs::rename(&partial, path).map_err(|e| e.to_string())
}

/// Sets `kbps` as the target and the limit of a running encoder, as `new_encoder` sets
/// them (the limit of the only layer equal to the target): the limit first when raising,
/// the target first when lowering, so the target is never above the limit. False if
/// OpenH264 refused either.
fn apply_bitrate(encoder: &mut Encoder, kbps: u32, raising: bool) -> bool {
    use openh264_sys2::{ENCODER_OPTION, ENCODER_OPTION_BITRATE, ENCODER_OPTION_MAX_BITRATE, SBitrateInfo, SPATIAL_LAYER_0, SPATIAL_LAYER_ALL};
    let Ok(bps) = i32::try_from(kbps as u64 * 1000) else { return false };
    let target = (ENCODER_OPTION_BITRATE, SPATIAL_LAYER_ALL);
    let limit = (ENCODER_OPTION_MAX_BITRATE, SPATIAL_LAYER_0);
    let order: [(ENCODER_OPTION, _); 2] = if raising { [limit, target] } else { [target, limit] };
    order.into_iter().all(|(option, layer)| {
        let mut info = SBitrateInfo { iLayer: layer, iBitrate: bps };
        // SAFETY: the encoder is initialized (it encoded a frame: `encoder` is set only
        // in `encode`) and OpenH264 reads an SBitrateInfo for these two options
        unsafe { encoder.raw_api().set_option(option, (&raw mut info).cast()) == 0 }
    })
}

/// Threads (and slices) for one encoder: up to 4, leaving cores to capture, the other
/// encoder and the rest of the PC. With 1 slice OpenH264 encodes on one thread only,
/// which held a 1080p frame to ~15 ms and larger screens to more than a frame's time.
fn encoder_threads() -> u16 {
    let cores = std::thread::available_parallelism().map_or(1, |n| n.get());
    (cores / 2).clamp(1, 4) as u16
}

/// Splits each picture into `threads` slices encoded in parallel. OpenH264 starts over
/// with the new setting (`WelsEncoderParamAdjust`: a thread count change resets it).
fn enable_threads(encoder: &mut Encoder, threads: u16) -> bool {
    use openh264_sys2::{ENCODER_OPTION_SVC_ENCODE_PARAM_EXT, SEncParamExt, SM_FIXEDSLCNUM_SLICE};
    if threads < 2 {
        return false;
    }
    // SAFETY: plain C struct, filled in by GetOption (it copies the encoder's own
    // parameters) and read back by SetOption; the encoder is initialized (it encoded)
    unsafe {
        let mut params: SEncParamExt = std::mem::zeroed();
        let api = encoder.raw_api();
        if api.get_option(ENCODER_OPTION_SVC_ENCODE_PARAM_EXT, (&raw mut params).cast()) != 0 {
            return false;
        }
        params.iMultipleThreadIdc = threads;
        params.sSpatialLayers[0].sSliceArgument.uiSliceMode = SM_FIXEDSLCNUM_SLICE;
        params.sSpatialLayers[0].sSliceArgument.uiSliceNum = threads as u32;
        api.set_option(ENCODER_OPTION_SVC_ENCODE_PARAM_EXT, (&raw mut params).cast()) == 0
    }
}

fn new_encoder(bitrate_kbps: u32) -> Result<Encoder, String> {
    let path = LIBRARY.get().ok_or("codec H.264 non ancora scaricato")?;
    let api = OpenH264API::from_blob_path(path).map_err(|e| format!("Codec H.264 non caricabile: {}", e))?;
    let config = EncoderConfig::new()
        .usage_type(UsageType::CameraVideoRealTime)
        .rate_control_mode(RateControlMode::Bitrate)
        .bitrate(BitRate::from_bps(bitrate_kbps * 1000))
        .max_frame_rate(FrameRate::from_hz(PLANNED_FPS))
        .complexity(Complexity::Low)
        // Key frames only when asked for (first frame, the viewer lost track): its scene
        // change detection sent one every ~2 s on moving content, each many times a P
        // frame, and they took most of a 110 KB/s relay (measured 7/12)
        .scene_change_detect(false)
        // Every frame must come out: the viewer acknowledges each one
        .skip_frames(false)
        // How `read_rgba8`/`read_bgra8` turn RGB into YUV (BT.601, limited range), so the
        // viewer turns it back the same way: without it WebKitGTK assumed BT.709 and
        // pure red came out as (255, 20, 0). Primaries and transfer: the screen's sRGB.
        .vui(
            VuiConfig::bt601()
                .color_primaries(ColorPrimaries::Bt709)
                .transfer_characteristics(TransferCharacteristics::Srgb)
                .matrix_coefficients(MatrixCoefficients::Smpte170M),
        );
    Encoder::with_api_config(api, config).map_err(|e| format!("Encoder H.264 non disponibile: {}", e))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The library from `NOVADESK_OPENH264`, or the one the app downloaded: without
    /// it the tests have nothing to run (no downloads from tests).
    fn ready() -> bool {
        if LIBRARY.get().is_none()
            && let Some(path) = library_path()
            && OpenH264API::from_blob_path(&path).is_ok()
        {
            let _ = LIBRARY.set(path);
        }
        let ready = LIBRARY.get().is_some();
        if !ready {
            eprintln!("Codec H.264 assente: imposta NOVADESK_OPENH264 sulla libreria di Cisco {} per provarlo", CISCO_VERSION);
        }
        ready
    }

    /// A desktop-like picture: text-like stripes over a gradient, shifted by `offset` rows.
    fn picture(w: u32, h: u32, offset: u32) -> Vec<u8> {
        let mut out = Vec::with_capacity((w * h * 4) as usize);
        for y in 0..h {
            for x in 0..w {
                let text = ((y + offset) % 20 < 12) && !(x / 7 + (y + offset) / 20).is_multiple_of(3) && x % 7 < 5;
                let v = if text { 30 } else { 200 + (x * 50 / w) as u8 };
                out.extend_from_slice(&[v, v, (y % 256) as u8, 255]);
            }
        }
        out
    }

    /// Time per frame of scrolling at 1080p and 1440p, one thread against several, and
    /// the stream still decodes. By hand: `cargo test --release --lib encode_speed -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn encode_speed() {
        if !ready() {
            return;
        }
        for (w, h) in [(1920u32, 1080u32), (2560, 1440)] {
            let frames: Vec<Vec<u8>> = (0..30).map(|i| picture(w, h, i * 7)).collect();
            for threads in [false, true] {
                let mut enc = VideoEncoder::new(8000);
                if !threads {
                    enc.threads = 1;
                }
                let first = enc.encode(&frames[0], w, h, Pixels::Rgba).unwrap();
                assert!(first.key);
                let started = Instant::now();
                let mut bytes = 0;
                let mut decoder = openh264::decoder::Decoder::with_api_config(
                    OpenH264API::from_blob_path(LIBRARY.get().unwrap()).unwrap(),
                    openh264::decoder::DecoderConfig::new(),
                ).unwrap();
                assert!(decoder.decode(&first.data).is_ok());
                let mut encode_time = Duration::ZERO;
                for f in &frames[1..] {
                    let t = Instant::now();
                    let out = enc.encode(f, w, h, Pixels::Rgba).unwrap();
                    encode_time += t.elapsed();
                    bytes += out.data.len();
                    decoder.decode(&out.data).expect("il flusso con più slice si decodifica");
                }
                println!(
                    "{}x{} {}: {:.1} ms per frame, {} KB in 29 frame (totale {:?})",
                    w, h, if threads { format!("{} thread", encoder_threads()) } else { "1 thread".into() },
                    encode_time.as_secs_f64() * 1000.0 / 29.0, bytes / 1024, started.elapsed()
                );
            }
        }
    }

    #[test]
    fn key_frames_first_on_request_and_after_bitrate_change() {
        if !ready() {
            return;
        }
        let mut enc = VideoEncoder::new(2000);
        let (w, h) = (320, 240);
        let first = enc.encode(&picture(w, h, 0), w, h, Pixels::Rgba).unwrap();
        assert!(first.key && !first.data.is_empty());
        let next = enc.encode(&picture(w, h, 4), w, h, Pixels::Rgba).unwrap();
        assert!(!next.key, "a small change is a P frame");
        assert!(next.data.len() < first.data.len());
        enc.request_keyframe();
        assert!(enc.encode(&picture(w, h, 8), w, h, Pixels::Rgba).unwrap().key);
        enc.set_bitrate(500);
        assert!(!enc.encode(&picture(w, h, 12), w, h, Pixels::Bgra).unwrap().key, "no key frame for a new target");
        assert!(!enc.encode(&picture(w, h, 16), w, h, Pixels::Bgra).unwrap().key);
    }

    /// Bytes of `frames` P frames of scrolling at `kbps`, after a key frame at 2000.
    fn scrolled_bytes(enc: &mut VideoEncoder, kbps: u32, from: u32, frames: u32) -> usize {
        let (w, h) = (640, 480);
        enc.set_bitrate(kbps);
        (from..from + frames)
            .filter_map(|i| {
                let f = enc.encode(&picture(w, h, i * 6), w, h, Pixels::Rgba).unwrap();
                // The first one shows the new target did not start over; later key frames
                // are OpenH264's own scene changes, left out of the sum
                assert!(!(f.key && i == from), "the first frame at {kbps} kbit/s is a key frame");
                (!f.key).then_some(f.data.len())
            })
            .sum()
    }

    #[test]
    fn bitrate_changes_take_effect_on_the_running_encoder() {
        if !ready() {
            return;
        }
        let mut enc = VideoEncoder::new(2000);
        let (w, h) = (640, 480);
        assert!(enc.encode(&picture(w, h, 0), w, h, Pixels::Rgba).unwrap().key);
        let high = scrolled_bytes(&mut enc, 2000, 1, 30);
        let low = scrolled_bytes(&mut enc, 200, 31, 30);
        // A raise starts a new encoder when it uses several slices (`set_bitrate`)
        let multi = enc.threads >= 2;
        let again = if multi {
            enc.set_bitrate(4000);
            assert!(enc.encode(&picture(w, h, 61 * 6), w, h, Pixels::Rgba).unwrap().key);
            scrolled_bytes(&mut enc, 4000, 62, 30)
        } else {
            scrolled_bytes(&mut enc, 4000, 61, 30)
        };
        assert!(low * 2 < high, "lower target, smaller frames: {low} vs {high}");
        assert!(again > low * 2, "raised again above the first target: {again} vs {low}");
        // A new size still starts with a key frame, at the target set last
        assert!(enc.encode(&picture(320, 240, 0), 320, 240, Pixels::Rgba).unwrap().key);
    }

    #[test]
    fn large_monitors_fit_the_encoder() {
        assert_eq!(fit_scale(1920, 1080, 1.0), 1.0);
        assert_eq!(fit_scale(3840, 2160, 1.0), 1.0);
        assert_eq!(fit_scale(5120, 1440, 0.5), 0.5);
        for (w, h) in [(5120u32, 1440u32), (7680, 2160), (1440, 5120), (7680, 4320)] {
            let s = fit_scale(w, h, 1.0);
            let (sw, sh) = ((w as f32 * s).round(), (h as f32 * s).round());
            assert!(sw.max(sh) <= 3840.0 && sw.min(sh) <= 2160.0, "{}x{} -> {}x{}", w, h, sw, sh);
            assert!(sw.max(sh) >= 3800.0 || sw.min(sh) >= 2130.0, "{}x{} -> {}x{} is smaller than needed", w, h, sw, sh);
        }
        if !ready() {
            return;
        }
        let (w, h) = (3840, 2160);
        assert!(VideoEncoder::new(8000).encode(&picture(w, h, 0), w, h, Pixels::Bgra).is_ok());
        let (w, h) = (5120, 1440);
        assert!(VideoEncoder::new(8000).encode(&picture(w, h, 0), w, h, Pixels::Bgra).is_err(), "the limit is still there");
    }

    #[test]
    fn odd_sizes_and_size_changes() {
        if !ready() {
            return;
        }
        let mut enc = VideoEncoder::new(1000);
        let f = enc.encode(&picture(321, 241, 0), 321, 241, Pixels::Rgba).unwrap();
        assert_eq!((f.width, f.height), (320, 240));
        assert!(!enc.encode(&picture(321, 241, 2), 321, 241, Pixels::Rgba).unwrap().key);
        let f = enc.encode(&picture(160, 120, 0), 160, 120, Pixels::Rgba).unwrap();
        assert!(f.key && (f.width, f.height) == (160, 120));
        let packed = f.pack();
        assert_eq!(&packed[..5], &[1, 160, 0, 120, 0]);
        assert_eq!(&packed[5..9], &[0, 0, 0, 1], "Annex B start code");
    }
}
