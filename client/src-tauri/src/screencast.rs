use std::collections::HashMap;
use std::process::Stdio;
use tokio::io::{AsyncRead, AsyncReadExt};
use tokio::process::{Child, ChildStdout, Command};
use tokio::sync::watch;
use zbus::blocking::{Connection, Proxy};
use zbus::zvariant::{OwnedObjectPath, OwnedValue, Value};

use crate::input::MutterSession;

const RD_BUS: &str = "org.gnome.Mutter.RemoteDesktop";
const SC_BUS: &str = "org.gnome.Mutter.ScreenCast";

/// Native GNOME/Mutter screen cast linked to a RemoteDesktop session.
/// The cursor is embedded in the video stream and the linked session allows
/// absolute pointer motion and keysym injection on the exact same monitor.
pub struct MutterScreenCastStream {
    conn: Connection,
    rd_session_path: OwnedObjectPath,
    stream_path: String,
    pub width: u32,
    pub height: u32,
    node_id: u32,
    quality: u8,
    scale: f32,
    /// Consecutive encoder restarts without a frame in between.
    restarts: u32,
    child: Child,
    frame_rx: watch::Receiver<Option<Vec<u8>>>,
    reader_handle: tokio::task::JoinHandle<()>,
}

impl MutterScreenCastStream {
    pub async fn start(quality: u8, scale: f32) -> Result<Self, Box<dyn std::error::Error + Send + Sync>> {
        let (conn, rd_session_path, stream_path, node_id, width, height) =
            tokio::task::spawn_blocking(Self::create_linked_session)
                .await
                .map_err(|e| e.to_string())??;

        println!(
            "🚀 [NovaDesk Wayland] PipeWire stream attivo (Node: {}, {}x{}, cursore incorporato)",
            node_id, width, height
        );

        let (child, stdout) = spawn_encoder(node_id, width, height, quality, scale)?;
        let (frame_tx, frame_rx) = watch::channel::<Option<Vec<u8>>>(None);
        let reader_handle = tokio::spawn(read_jpeg_frames(stdout, frame_tx));

        Ok(Self {
            conn,
            rd_session_path,
            stream_path,
            width,
            height,
            node_id,
            quality,
            scale,
            restarts: 0,
            child,
            frame_rx,
            reader_handle,
        })
    }

    #[allow(clippy::type_complexity)]
    fn create_linked_session() -> Result<(Connection, OwnedObjectPath, String, u32, u32, u32), String> {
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
            .call("RecordMonitor", &("", record_props))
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

    /// Input session bound to this stream. Mutter expects absolute pointer
    /// coordinates in logical pixels, which differ from the stream's physical
    /// size under fractional scaling: pass the monitor's logical size if known.
    pub fn input_session(&self, logical_size: Option<(u32, u32)>) -> MutterSession {
        let (w, h) = logical_size.unwrap_or((self.width, self.height));
        MutterSession::linked(
            self.conn.clone(),
            self.rd_session_path.clone(),
            self.stream_path.clone(),
            w,
            h,
        )
    }

    /// Restarts the encoder on the same PipeWire node with new quality/scale.
    pub async fn reconfigure(&mut self, quality: u8, scale: f32) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
        self.quality = quality;
        self.scale = scale;
        self.reader_handle.abort();
        let _ = self.child.kill().await;
        let (child, stdout) = spawn_encoder(self.node_id, self.width, self.height, quality, scale)?;
        let (frame_tx, frame_rx) = watch::channel::<Option<Vec<u8>>>(None);
        self.reader_handle = tokio::spawn(read_jpeg_frames(stdout, frame_tx));
        self.child = child;
        self.frame_rx = frame_rx;
        Ok(())
    }

    /// Waits for a frame that has not been returned yet (never resends duplicates).
    /// Restarts the encoder if it exits: right after `Start` the PipeWire node may
    /// not be connectable yet ("target not found").
    pub async fn next_frame(&mut self) -> Result<Vec<u8>, Box<dyn std::error::Error + Send + Sync>> {
        loop {
            // `changed()` marks the value as seen, so the frame is read right after it
            if self.frame_rx.changed().await.is_ok() {
                if let Some(frame) = self.frame_rx.borrow_and_update().as_ref() {
                    self.restarts = 0;
                    return Ok(frame.clone());
                }
            } else {
                if self.restarts >= 10 {
                    return Err("Encoder GStreamer terminato ripetutamente".into());
                }
                self.restarts += 1;
                tokio::time::sleep(std::time::Duration::from_millis(300)).await;
                self.reconfigure(self.quality, self.scale).await?;
            }
        }
    }

    pub async fn stop(&mut self) {
        self.reader_handle.abort();
        let _ = self.child.kill().await;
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
        self.reader_handle.abort();
        let _ = self.child.start_kill();
    }
}

fn spawn_encoder(
    node_id: u32,
    width: u32,
    height: u32,
    quality: u8,
    scale: f32,
) -> Result<(Child, ChildStdout), Box<dyn std::error::Error + Send + Sync>> {
    let scale = if scale > 0.05 && scale < 0.98 { scale } else { 1.0 };
    // Even dimensions keep videoconvert/jpegenc on their fast paths
    let out_w = (((width as f32 * scale) as u32) & !1).max(2);
    let out_h = (((height as f32 * scale) as u32) & !1).max(2);
    let q_str = quality.clamp(30, 90).to_string();

    let mut cmd = Command::new("gst-launch-1.0");
    use_host_environment(cmd.as_std_mut());
    let mut child = cmd
        .args([
            "-q",
            "pipewiresrc",
            &format!("path={node_id}"),
            "always-copy=true",
            "keepalive-time=1000",
            "!",
            "queue",
            "max-size-buffers=1",
            "max-size-time=0",
            "max-size-bytes=0",
            "leaky=downstream",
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
            // Drop stale frames instead of queueing them: always encode the newest one.
            // The queue also moves jpegenc to its own thread, pipelined with scale/convert.
            "queue",
            "max-size-buffers=1",
            "max-size-time=0",
            "max-size-bytes=0",
            "leaky=downstream",
            "!",
            "jpegenc",
            &format!("quality={q_str}"),
            "idct-method=ifast",
            "!",
            "fdsink",
            "fd=1",
            "sync=false",
        ])
        .stdout(Stdio::piped())
        // NOVADESK_GST_DEBUG=1 shows GStreamer errors on the console
        .stderr(if std::env::var_os("NOVADESK_GST_DEBUG").is_some() { Stdio::inherit() } else { Stdio::null() })
        .kill_on_drop(true)
        .spawn()
        .map_err(|e| format!("Impossibile avviare gst-launch-1.0 (installa gstreamer1.0-pipewire): {}", e))?;

    let stdout = child.stdout.take().ok_or("Impossibile catturare output stdout da gst-launch")?;
    Ok((child, stdout))
}

/// Continuously drains the encoder output, keeping only the latest complete JPEG.
async fn read_jpeg_frames(mut stdout: impl AsyncRead + Unpin, frame_tx: watch::Sender<Option<Vec<u8>>>) {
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
        let reader = tokio::spawn(read_jpeg_frames(std::io::Cursor::new(data), tx));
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
