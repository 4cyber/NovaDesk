use std::collections::HashMap;
use std::io::Write;
use std::process::{Child, ChildStdin, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncReadExt};
use tokio::sync::watch;
use zbus::blocking::{Connection, Proxy};
use zbus::zvariant::{OwnedObjectPath, OwnedValue, Value};

use crate::input::MutterSession;
use crate::pwcapture::{Frame, FrameSlot, FrameSpec, PipeWireCapture};

const RD_BUS: &str = "org.gnome.Mutter.RemoteDesktop";
const SC_BUS: &str = "org.gnome.Mutter.ScreenCast";

/// Encoder settings shared with the encoder thread; `version` changes on every update.
#[derive(Clone, Copy)]
struct EncoderSettings {
    quality: u8,
    scale: f32,
    version: u32,
}

/// Native GNOME/Mutter screen cast linked to a RemoteDesktop session.
/// The cursor is embedded in the video stream and the linked session allows
/// absolute pointer motion and keysym injection on the exact same monitor.
/// Frames come from a native PipeWire consumer (see `pwcapture`) and are
/// JPEG-encoded by a gst-launch process fed through its stdin.
pub struct MutterScreenCastStream {
    /// Monitor being streamed (`None`: the primary one).
    connector: Option<String>,
    conn: Connection,
    rd_session_path: OwnedObjectPath,
    stream_path: String,
    pub width: u32,
    pub height: u32,
    settings: Arc<Mutex<EncoderSettings>>,
    stop: Arc<AtomicBool>,
    /// The viewer gets a video stream: the frames go to it raw (`raw_frames`), and the
    /// JPEG encoder thread leaves them alone.
    video: Arc<AtomicBool>,
    capture: Option<PipeWireCapture>,
    encoder_thread: Option<std::thread::JoinHandle<()>>,
    frame_rx: watch::Receiver<Option<Vec<u8>>>,
}

impl MutterScreenCastStream {
    /// Streams the monitor plugged into `connector` (`None`: the primary one).
    pub async fn start(
        quality: u8,
        scale: f32,
        connector: Option<String>,
    ) -> Result<Self, Box<dyn std::error::Error + Send + Sync>> {
        let record = connector.clone();
        let (conn, rd_session_path, stream_path, node_id, width, height) =
            tokio::task::spawn_blocking(move || Self::create_linked_session(record.as_deref()))
                .await
                .map_err(|e| e.to_string())??;

        println!(
            "🚀 [NovaDesk Wayland] PipeWire stream attivo (Node: {}, {}x{}, cursore incorporato)",
            node_id, width, height
        );

        let capture = tokio::task::spawn_blocking(move || -> Result<PipeWireCapture, String> {
            let capture = PipeWireCapture::start(node_id, true)?;
            if capture.slot.wait_negotiated(Duration::from_secs(3)) {
                return Ok(capture);
            }
            // Should a PipeWire/Mutter version reject max-framerate 0/0, keep
            // streaming at the limited rate rather than not at all
            eprintln!("ℹ️ [NovaDesk PipeWire] Formato senza limite di framerate rifiutato, uso quello standard");
            drop(capture);
            PipeWireCapture::start(node_id, false)
        })
        .await
        .map_err(|e| e.to_string())??;

        let settings = Arc::new(Mutex::new(EncoderSettings { quality, scale, version: 0 }));
        let stop = Arc::new(AtomicBool::new(false));
        let video = Arc::new(AtomicBool::new(false));
        let (frame_tx, frame_rx) = watch::channel::<Option<Vec<u8>>>(None);
        let encoder_thread = {
            let slot = capture.slot.clone();
            let settings = settings.clone();
            let stop = stop.clone();
            let video = video.clone();
            let rt = tokio::runtime::Handle::current();
            std::thread::Builder::new()
                .name("novadesk-encoder".into())
                .spawn(move || run_encoder(slot, settings, stop, video, Arc::new(frame_tx), rt))?
        };

        Ok(Self {
            connector,
            conn,
            rd_session_path,
            stream_path,
            width,
            height,
            settings,
            stop,
            video,
            capture: Some(capture),
            encoder_thread: Some(encoder_thread),
            frame_rx,
        })
    }

    #[allow(clippy::type_complexity)]
    fn create_linked_session(connector: Option<&str>) -> Result<(Connection, OwnedObjectPath, String, u32, u32, u32), String> {
        let conn = Connection::session().map_err(|e| e.to_string())?;

        let rd_proxy = Proxy::new(&conn, RD_BUS, "/org/gnome/Mutter/RemoteDesktop", RD_BUS)
            .map_err(|e| e.to_string())?;
        let rd_session_path: OwnedObjectPath =
            rd_proxy.call("CreateSession", &()).map_err(|e| e.to_string())?;
        let rd_session = Proxy::new(&conn, RD_BUS, &rd_session_path, "org.gnome.Mutter.RemoteDesktop.Session")
            .map_err(|e| e.to_string())?;
        let rd_session_id: String = rd_session.get_property("SessionId").map_err(|e| e.to_string())?;

        let sc_proxy = Proxy::new(&conn, SC_BUS, "/org/gnome/Mutter/ScreenCast", SC_BUS)
            .map_err(|e| e.to_string())?;
        let mut session_props: HashMap<&str, Value> = HashMap::new();
        session_props.insert("remote-desktop-session-id", Value::from(rd_session_id.as_str()));
        let sc_session_path: OwnedObjectPath = sc_proxy
            .call("CreateSession", &(session_props,))
            .map_err(|e| e.to_string())?;
        let sc_session = Proxy::new(&conn, SC_BUS, &sc_session_path, "org.gnome.Mutter.ScreenCast.Session")
            .map_err(|e| e.to_string())?;

        // cursor-mode: 0 = hidden, 1 = embedded, 2 = metadata
        let mut record_props: HashMap<&str, Value> = HashMap::new();
        record_props.insert("cursor-mode", Value::U32(1));
        let stream_path: OwnedObjectPath = sc_session
            .call("RecordMonitor", &(connector.unwrap_or(""), record_props))
            .map_err(|e| e.to_string())?;

        let stream_proxy = Proxy::new(&conn, SC_BUS, &stream_path, "org.gnome.Mutter.ScreenCast.Stream")
            .map_err(|e| e.to_string())?;
        let mut stream_added = stream_proxy
            .receive_signal("PipeWireStreamAdded")
            .map_err(|e| e.to_string())?;

        // A linked screen cast session is started through its RemoteDesktop session
        let () = rd_session.call("Start", &()).map_err(|e| e.to_string())?;

        let node_id: u32 = match stream_added.next() {
            Some(msg) => {
                let (id,): (u32,) = msg.body().deserialize().map_err(|e| e.to_string())?;
                id
            }
            None => return Err("Timeout waiting for PipeWire stream node from Mutter".into()),
        };

        let (width, height) = stream_proxy
            .get_property::<HashMap<String, OwnedValue>>("Parameters")
            .ok()
            .and_then(|params| params.get("size").and_then(|v| <(i32, i32)>::try_from(v.clone()).ok()))
            .map(|(w, h)| (w.max(1) as u32, h.max(1) as u32))
            .unwrap_or((1920, 1080));

        Ok((conn, rd_session_path.clone(), stream_path.to_string(), node_id, width, height))
    }

    /// Input session bound to this stream. Mutter maps absolute pointer
    /// coordinates as `stream_x / monitor_scale` in logical layout mode, so
    /// their range is the monitor's physical resolution, not the stream size
    /// (with 125% scaling: stream 1728x1152, pointer range 2160x1440).
    pub fn input_session(&self) -> MutterSession {
        let (w, h) = monitor_physical_size(&self.conn, self.connector.as_deref()).unwrap_or((self.width, self.height));
        println!("🖱️ [NovaDesk Wayland] Spazio coordinate puntatore: {}x{}", w, h);
        MutterSession::linked(
            self.conn.clone(),
            self.rd_session_path.clone(),
            self.stream_path.clone(),
            w,
            h,
        )
    }

    /// Applies new quality/scale: the encoder restarts and re-encodes the last frame.
    pub fn reconfigure(&mut self, quality: u8, scale: f32) {
        let mut s = self.settings.lock().unwrap();
        s.quality = quality;
        s.scale = scale;
        s.version = s.version.wrapping_add(1);
    }

    /// Switches between the JPEG stream (`next_frame`) and raw frames (`raw_frames`).
    pub fn set_video(&self, on: bool) {
        self.video.store(on, Ordering::Release);
    }

    /// The captured frames, packed 4 bytes per pixel with the pointer drawn in, for
    /// the video stream (see `set_video`). `None` once the capture has stopped.
    pub fn raw_frames(&self) -> Option<Arc<FrameSlot>> {
        self.capture.as_ref().map(|c| c.slot.clone())
    }

    /// Waits for a frame that has not been returned yet (never resends duplicates).
    pub async fn next_frame(&mut self) -> Result<Vec<u8>, Box<dyn std::error::Error + Send + Sync>> {
        loop {
            // `changed()` marks the value as seen, so the frame is read right after it
            self.frame_rx
                .changed()
                .await
                .map_err(|_| "cattura o encoder terminati")?;
            if let Some(frame) = self.frame_rx.borrow_and_update().as_ref() {
                return Ok(frame.clone());
            }
        }
    }

    fn shutdown(&mut self) {
        self.stop.store(true, Ordering::Release);
        // Dropping the capture closes the frame slot, which also wakes the encoder thread
        self.capture.take();
    }

    pub async fn stop(&mut self) {
        self.shutdown();
        if let Some(t) = self.encoder_thread.take() {
            let _ = tokio::task::spawn_blocking(move || t.join()).await;
        }
        let conn = self.conn.clone();
        let session_path = self.rd_session_path.clone();
        let _ = tokio::task::spawn_blocking(move || {
            if let Ok(proxy) = Proxy::new(&conn, RD_BUS, &session_path, "org.gnome.Mutter.RemoteDesktop.Session") {
                let _ = proxy.call::<_, _, ()>("Stop", &());
            }
        }).await;
    }
}

impl Drop for MutterScreenCastStream {
    fn drop(&mut self) {
        self.shutdown();
    }
}

type DisplayMode = (String, i32, i32, f64, f64, Vec<f64>, HashMap<String, OwnedValue>);
type DisplayMonitor = ((String, String, String, String), Vec<DisplayMode>, HashMap<String, OwnedValue>);
type LogicalMonitor = (i32, i32, f64, u32, bool, Vec<(String, String, String, String)>, HashMap<String, OwnedValue>);

fn display_state(conn: &Connection) -> Option<(Vec<DisplayMonitor>, Vec<LogicalMonitor>)> {
    let proxy = Proxy::new(
        conn,
        "org.gnome.Mutter.DisplayConfig",
        "/org/gnome/Mutter/DisplayConfig",
        "org.gnome.Mutter.DisplayConfig",
    ).ok()?;
    let (_serial, monitors, logical, _props): (u32, Vec<DisplayMonitor>, Vec<LogicalMonitor>, HashMap<String, OwnedValue>) =
        proxy.call("GetCurrentState", &()).ok()?;
    Some((monitors, logical))
}

/// Current mode resolution of a monitor, rotated like its logical monitor.
fn physical_size(monitors: &[DisplayMonitor], logical: &LogicalMonitor, connector: &str) -> Option<(u32, u32)> {
    let monitor = monitors.iter().find(|m| m.0.0 == connector)?;
    let mode = monitor.1.iter().find(|mode| {
        mode.6.get("is-current").and_then(|v| bool::try_from(v).ok()).unwrap_or(false)
    })?;
    let (w, h) = (mode.1.max(1) as u32, mode.2.max(1) as u32);
    // Transforms 1, 3, 5, 7 rotate by 90/270 degrees
    Some(if logical.3 % 2 == 1 { (h, w) } else { (w, h) })
}

/// Physical resolution of the monitor on `connector` (`None`: the primary one,
/// what `RecordMonitor("")` streams), from org.gnome.Mutter.DisplayConfig.
fn monitor_physical_size(conn: &Connection, connector: Option<&str>) -> Option<(u32, u32)> {
    let (monitors, logical) = display_state(conn)?;
    let wanted = match connector {
        Some(c) => logical.iter().find(|l| l.5.iter().any(|m| m.0 == c))?,
        None => logical.iter().find(|l| l.4).or(logical.first())?,
    };
    physical_size(&monitors, wanted, &wanted.5.first()?.0)
}

/// A monitor of the GNOME Wayland session.
pub struct WaylandMonitor {
    pub connector: String,
    pub name: String,
    /// Logical position in the desktop layout.
    pub x: i32,
    pub y: i32,
    /// Physical resolution.
    pub width: u32,
    pub height: u32,
    pub primary: bool,
}

/// Monitors of the session, as Mutter lays them out (`None` outside GNOME Wayland).
pub fn wayland_monitors() -> Option<Vec<WaylandMonitor>> {
    let conn = Connection::session().ok()?;
    let (monitors, logical) = display_state(&conn)?;
    let list = logical
        .iter()
        .filter_map(|l| {
            let connector = l.5.first()?.0.clone();
            let (width, height) = physical_size(&monitors, l, &connector)?;
            let name = monitors
                .iter()
                .find(|m| m.0.0 == connector)
                .and_then(|m| m.2.get("display-name"))
                .and_then(|v| String::try_from(v.try_clone().ok()?).ok())
                .unwrap_or_else(|| connector.clone());
            Some(WaylandMonitor { connector, name, x: l.0, y: l.1, width, height, primary: l.4 })
        })
        .collect();
    Some(list)
}

/// A running gst-launch JPEG encoder for one frame size/format and settings.
struct Encoder {
    child: Child,
    stdin: ChildStdin,
    spec: FrameSpec,
    version: u32,
}

impl Drop for Encoder {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// Encoder thread: feeds the newest captured frame to gst-launch, restarting
/// it when the frame size or the settings change. Writes block while the
/// encoder is busy, and frames captured meanwhile are dropped by the slot.
fn run_encoder(
    slot: Arc<FrameSlot>,
    settings: Arc<Mutex<EncoderSettings>>,
    stop: Arc<AtomicBool>,
    video: Arc<AtomicBool>,
    frame_tx: Arc<watch::Sender<Option<Vec<u8>>>>,
    rt: tokio::runtime::Handle,
) {
    let mut encoder: Option<Encoder> = None;
    // Last frame sent, re-encoded when the settings change on a static screen
    let mut last: Option<Frame> = None;
    let mut failures = 0u32;

    while !stop.load(Ordering::Acquire) {
        if video.load(Ordering::Acquire) {
            // The video stream takes the frames itself
            drop(encoder.take());
            if let Some(old) = last.take() {
                slot.recycle(old.data);
            }
            std::thread::sleep(Duration::from_millis(100));
            continue;
        }
        let Some(next) = slot.take(Duration::from_millis(100)) else { break };
        let current = *settings.lock().unwrap();
        let outdated = |e: &Option<Encoder>| e.as_ref().is_some_and(|e| e.version != current.version);
        let frame = match next {
            Some(f) => {
                if let Some(old) = last.take() {
                    slot.recycle(old.data);
                }
                f
            }
            None if outdated(&encoder) && last.is_some() => last.take().unwrap(),
            None => continue,
        };

        if encoder.as_ref().is_none_or(|e| e.spec != frame.spec || e.version != current.version) {
            // Stop the old encoder before starting the new one
            drop(encoder.take());
            match spawn_encoder(frame.spec, current, &frame_tx, &rt) {
                Ok(e) => encoder = Some(e),
                Err(e) => {
                    eprintln!("⚠️ [NovaDesk Wayland] {}", e);
                    break;
                }
            }
        }

        let enc = encoder.as_mut().unwrap();
        if enc.stdin.write_all(&frame.data).is_err() {
            // Encoder died: restart it with the next frame, give up if it keeps failing
            encoder = None;
            failures += 1;
            if failures >= 10 {
                eprintln!("⚠️ [NovaDesk Wayland] Encoder GStreamer terminato ripetutamente");
                break;
            }
            std::thread::sleep(Duration::from_millis(200));
        } else {
            failures = 0;
        }
        last = Some(frame);
    }
}

fn spawn_encoder(
    spec: FrameSpec,
    settings: EncoderSettings,
    frame_tx: &Arc<watch::Sender<Option<Vec<u8>>>>,
    rt: &tokio::runtime::Handle,
) -> Result<Encoder, String> {
    let scale = if settings.scale > 0.05 && settings.scale < 0.98 { settings.scale } else { 1.0 };
    // Even dimensions keep videoconvert/jpegenc on their fast paths
    let out_w = (((spec.width as f32 * scale) as u32) & !1).max(2);
    let out_h = (((spec.height as f32 * scale) as u32) & !1).max(2);
    let q_str = settings.quality.clamp(30, 90).to_string();
    let frame_size = spec.width as usize * spec.height as usize * 4;

    let mut cmd = std::process::Command::new("gst-launch-1.0");
    use_host_environment(&mut cmd);
    let mut child = cmd
        .args([
            "-q",
            "fdsrc",
            "fd=0",
            &format!("blocksize={frame_size}"),
            "!",
            "rawvideoparse",
            &format!("width={}", spec.width),
            &format!("height={}", spec.height),
            &format!("format={}", spec.format.gst_name().to_ascii_lowercase()),
            "framerate=0/1",
            "!",
            // Queues put each stage on its own thread. They hold one frame and
            // block when full, so the writer skips frames instead of queueing them.
            "queue",
            "max-size-buffers=1",
            "max-size-time=0",
            "max-size-bytes=0",
            "!",
            // Scale before converting (fewer pixels to convert), both multithreaded
            "videoscale",
            "n-threads=0",
            "!",
            &format!("video/x-raw,width={out_w},height={out_h}"),
            "!",
            "videoconvert",
            "n-threads=0",
            "!",
            // 4:2:0 chroma: left alone jpegenc picks 4:4:4, ~2.5x bigger and slower frames
            "video/x-raw,format=I420",
            "!",
            "queue",
            "max-size-buffers=1",
            "max-size-time=0",
            "max-size-bytes=0",
            "!",
            "jpegenc",
            &format!("quality={q_str}"),
            "idct-method=ifast",
            "!",
            "fdsink",
            "fd=1",
            "sync=false",
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        // NOVADESK_GST_DEBUG=1 shows GStreamer errors on the console
        .stderr(if std::env::var_os("NOVADESK_GST_DEBUG").is_some() { Stdio::inherit() } else { Stdio::null() })
        .spawn()
        .map_err(|e| format!("Impossibile avviare gst-launch-1.0 (installa GStreamer): {}", e))?;

    let stdin = child.stdin.take().ok_or("stdin di gst-launch non disponibile")?;
    let stdout = child.stdout.take().ok_or("stdout di gst-launch non disponibile")?;
    // A 2160x1440 frame is 12 MB: a bigger pipe means far fewer write calls
    {
        use std::os::fd::AsRawFd;
        unsafe {
            libc::fcntl(stdin.as_raw_fd(), libc::F_SETPIPE_SZ, 1 << 20);
        }
    }
    let stdout = {
        let _guard = rt.enter();
        tokio::process::ChildStdout::from_std(stdout).map_err(|e| e.to_string())?
    };
    rt.spawn(read_jpeg_frames(stdout, frame_tx.clone()));

    Ok(Encoder { child, stdin, spec, version: settings.version })
}

/// Continuously drains the encoder output, keeping only the latest complete JPEG.
async fn read_jpeg_frames(mut stdout: impl AsyncRead + Unpin, frame_tx: Arc<watch::Sender<Option<Vec<u8>>>>) {
    let mut buf = Vec::with_capacity(1024 * 1024);
    let mut chunk = vec![0u8; 256 * 1024];
    // Position from which to resume searching for the end-of-image marker
    let mut scan_from = 2usize;

    loop {
        let n = match stdout.read(&mut chunk).await {
            Ok(0) | Err(_) => break,
            Ok(n) => n,
        };
        buf.extend_from_slice(&chunk[..n]);

        loop {
            if buf.len() < 4 {
                break;
            }
            if buf[0] != 0xFF || buf[1] != 0xD8 {
                match buf.windows(2).position(|w| w == [0xFF, 0xD8]) {
                    Some(pos) => {
                        buf.drain(0..pos);
                        scan_from = 2;
                    }
                    None => {
                        buf.clear();
                        scan_from = 2;
                        break;
                    }
                }
                continue;
            }
            // jpegenc output contains no embedded thumbnails, so the first EOI ends the frame
            let start = scan_from.saturating_sub(1).max(2);
            match buf[start..].windows(2).position(|w| w == [0xFF, 0xD9]) {
                Some(pos) => {
                    let eoi = start + pos + 2;
                    let frame: Vec<u8> = buf.drain(0..eoi).collect();
                    scan_from = 2;
                    if frame_tx.send(Some(frame)).is_err() {
                        return;
                    }
                }
                None => {
                    scan_from = buf.len();
                    break;
                }
            }
        }
    }
}

/// Strips AppImage runtime paths from a child's environment. The AppImage
/// launcher points LD_LIBRARY_PATH, PATH, GST_PLUGIN_SYSTEM_PATH_1_0, GIO/GTK
/// module dirs... into its mount: host tools like gst-launch-1.0 would load
/// bundled libraries or miss their own plugins (e.g. "no element pipewiresrc").
pub fn use_host_environment(cmd: &mut std::process::Command) {
    let Some(appdir) = std::env::var_os("APPDIR").and_then(|d| d.into_string().ok()) else {
        return;
    };
    let appdir = appdir.trim_end_matches('/').to_string();
    if appdir.is_empty() {
        return;
    }
    for (key, value) in std::env::vars() {
        if !value.contains(&appdir) {
            continue;
        }
        let kept: Vec<&str> = value
            .split(':')
            .filter(|entry| !entry.is_empty() && !entry.starts_with(&appdir))
            .collect();
        if kept.is_empty() {
            cmd.env_remove(&key);
        } else {
            cmd.env(&key, kept.join(":"));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn splits_mjpeg_stream() {
        let Ok(path) = std::env::var("NOVADESK_MJPEG_SAMPLE") else { return };
        let data = std::fs::read(path).unwrap();
        let (tx, mut rx) = watch::channel::<Option<Vec<u8>>>(None);
        let reader = tokio::spawn(read_jpeg_frames(std::io::Cursor::new(data), Arc::new(tx)));
        let mut frames = 0;
        while rx.changed().await.is_ok() {
            let f = rx.borrow_and_update().clone().unwrap();
            assert_eq!(&f[..2], &[0xFF, 0xD8]);
            assert_eq!(&f[f.len() - 2..], &[0xFF, 0xD9]);
            frames += 1;
        }
        reader.await.unwrap();
        println!("frames: {frames}");
        assert!(frames > 0);
    }
}

#[cfg(test)]
mod capture_rate {
    /// Measures how many frames Mutter delivers to the native consumer.
    /// Run with something animating on screen:
    /// `cargo test --lib native_capture_rate -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn native_capture_rate() {
        let (_conn, _rd, _stream, node_id, w, h) = super::MutterScreenCastStream::create_linked_session(None).unwrap();
        println!("node {node_id} {w}x{h}");
        let cap = crate::pwcapture::PipeWireCapture::start(node_id, true).unwrap();
        let start = std::time::Instant::now();
        let mut frames = 0;
        while start.elapsed() < std::time::Duration::from_secs(6) {
            if let Some(Some(f)) = cap.slot.take(std::time::Duration::from_millis(100)) {
                if start.elapsed().as_secs_f32() > 1.0 {
                    frames += 1;
                }
                cap.slot.recycle(f.data);
            }
        }
        println!("dmabuf={} fps={:.1}", cap.slot.is_dmabuf(), frames as f32 / 5.0);
    }
}

#[cfg(test)]
mod monitor_tests {
    /// Reads the monitors of the running GNOME session: run by hand with `--ignored`.
    #[test]
    #[ignore]
    fn lists_wayland_monitors() {
        let list = super::wayland_monitors().expect("serve una sessione GNOME");
        assert!(!list.is_empty());
        for m in list {
            println!("MONITOR {} '{}' {}x{} in {},{} principale={}", m.connector, m.name, m.width, m.height, m.x, m.y, m.primary);
        }
    }
}
