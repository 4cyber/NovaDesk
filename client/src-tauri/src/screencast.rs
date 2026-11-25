use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;
use zbus::blocking::{Connection, Proxy};
use zbus::zvariant::{OwnedObjectPath, OwnedValue, Value};

use crate::input::MutterSession;
use crate::pwcapture::{FrameSlot, PipeWireCapture};

const RD_BUS: &str = "org.gnome.Mutter.RemoteDesktop";
const SC_BUS: &str = "org.gnome.Mutter.ScreenCast";

/// Native GNOME/Mutter screen cast linked to a RemoteDesktop session.
/// The cursor is embedded in the video stream and the linked session allows
/// absolute pointer motion and keysym injection on the exact same monitor.
/// Frames come raw from a native PipeWire consumer (see `pwcapture`) and go
/// through the same streaming loop as the other captures (server.rs).
pub struct MutterScreenCastStream {
    /// Monitor being streamed (`None`: the primary one).
    connector: Option<String>,
    conn: Connection,
    rd_session_path: OwnedObjectPath,
    stream_path: String,
    pub width: u32,
    pub height: u32,
    capture: Option<PipeWireCapture>,
}

impl MutterScreenCastStream {
    /// Streams the monitor plugged into `connector` (`None`: the primary one).
    pub async fn start(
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

        Ok(Self {
            connector,
            conn,
            rd_session_path,
            stream_path,
            width,
            height,
            capture: Some(capture),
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

    /// The captured frames, packed 4 bytes per pixel with the pointer drawn in.
    /// `None` once the capture has stopped.
    pub fn raw_frames(&self) -> Option<Arc<FrameSlot>> {
        self.capture.as_ref().map(|c| c.slot.clone())
    }

    fn shutdown(&mut self) {
        // Dropping the capture closes the frame slot: whoever waits on it gets `None`
        self.capture.take();
    }

    pub async fn stop(&mut self) {
        self.shutdown();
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

/// Strips AppImage runtime paths from a child's environment. The AppImage
/// launcher points LD_LIBRARY_PATH, PATH, GST_PLUGIN_SYSTEM_PATH_1_0, GIO/GTK
/// module dirs... into its mount: host tools (e.g. gsettings) would load
/// bundled libraries or miss their own modules.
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
