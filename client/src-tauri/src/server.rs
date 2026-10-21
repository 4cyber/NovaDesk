use std::collections::HashMap;
use std::net::{IpAddr, SocketAddr};
use std::sync::{Arc, Mutex, RwLock};
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU32, AtomicUsize, Ordering};
use std::net::UdpSocket;
use std::time::{Duration, Instant};
use serde::{Deserialize, Serialize};
use rand::Rng;
use axum::{
    Router,
    routing::{get, post},
    extract::{
        ConnectInfo,
        State,
        ws::{WebSocketUpgrade, WebSocket, Message},
    },
    http::{header, HeaderMap, StatusCode},
    response::{Html, IntoResponse, Json, Response},
};
use futures_util::{StreamExt, SinkExt};
use tokio::sync::{mpsc, watch, Notify};
use xcap::Monitor;

use crate::input::InputController;
use crate::secure::{self, CipherState, CredentialKind, HostExchange, UnattendedSecret};
use crate::settings::Settings;
use base64::engine::general_purpose::STANDARD as B64;
use base64::Engine;

#[derive(Clone, Serialize, Deserialize)]
pub struct HostConfig {
    pub device_id: String,
    pub password: String,
    pub host_ip: String,
    pub port: u16,
    pub allow_mouse_keyboard: bool,
    pub allow_clipboard: bool,
    pub allow_file_transfer: bool,
}

#[derive(Deserialize)]
pub struct UpdatePermissionsPayload {
    pub allow_mouse_keyboard: Option<bool>,
    pub allow_clipboard: Option<bool>,
    pub allow_file_transfer: Option<bool>,
}

pub struct AppState {
    pub config: RwLock<HostConfig>,
    /// LAN discovery, started with the server (it needs the port).
    pub discovery: std::sync::OnceLock<crate::discovery::Discovery>,
    pub settings: RwLock<Settings>,
    pub input: InputController,
    /// Failed logins per address, to slow down password guessing.
    auth_failures: Mutex<HashMap<IpAddr, (u32, Instant)>>,
}

/// Messages to the viewer, in the order they are sent.
pub enum Outgoing {
    /// Handshake message, always in clear.
    Plain(String),
    /// From now on every message is encrypted with this state.
    Encrypt(CipherState),
    /// JSON message (dropped if the channel is not encrypted yet).
    Json(String),
    /// JPEG frame (dropped if the channel is not encrypted yet).
    Frame(Vec<u8>),
}

/// Failed attempts after which an address is locked out for `AUTH_LOCKOUT`.
const AUTH_MAX_FAILURES: u32 = 5;
const AUTH_LOCKOUT: Duration = Duration::from_secs(60);

impl AppState {
    /// Counts a login attempt before checking it, so parallel connections cannot
    /// get more guesses than allowed. Returns false while the address is locked out.
    fn begin_auth_attempt(&self, ip: IpAddr) -> bool {
        let mut failures = self.auth_failures.lock().unwrap();
        if failures.len() > 1024 {
            failures.retain(|_, (_, last)| last.elapsed() < AUTH_LOCKOUT);
        }
        let entry = failures.entry(ip).or_insert((0, Instant::now()));
        if entry.1.elapsed() >= AUTH_LOCKOUT {
            *entry = (0, Instant::now());
        }
        if entry.0 >= AUTH_MAX_FAILURES {
            return false;
        }
        entry.0 += 1;
        entry.1 = Instant::now();
        true
    }

    fn auth_succeeded(&self, ip: IpAddr) {
        self.auth_failures.lock().unwrap().remove(&ip);
    }
}

/// Unauthenticated connections are closed after this long.
const AUTH_TIMEOUT: Duration = Duration::from_secs(10);
/// Viewer messages are small JSON commands; anything bigger is rejected.
const MAX_CLIENT_MESSAGE: usize = 64 * 1024;

/// A request from a program on this machine, not from a web page of another
/// site: loopback peer, loopback Host (blocks DNS rebinding, where an attacker's
/// domain resolves to 127.0.0.1) and no foreign Origin (blocks cross-site requests).
fn is_local_request(addr: &SocketAddr, headers: &HeaderMap) -> bool {
    fn loopback_host(host: &str) -> bool {
        let host = host.trim();
        let name = if let Some(rest) = host.strip_prefix('[') {
            rest.split(']').next().unwrap_or("")
        } else {
            host.rsplit_once(':').map_or(host, |(h, port)| if port.chars().all(|c| c.is_ascii_digit()) { h } else { host })
        };
        name.eq_ignore_ascii_case("localhost") || name.parse::<IpAddr>().is_ok_and(|ip| ip.is_loopback())
    }
    if !addr.ip().is_loopback() {
        return false;
    }
    let header = |name: header::HeaderName| headers.get(name).and_then(|v| v.to_str().ok());
    if !header(header::HOST).is_some_and(loopback_host) {
        return false;
    }
    match header(header::ORIGIN) {
        None => true,
        // The desktop app's own webview
        Some("tauri://localhost") | Some("http://tauri.localhost") | Some("https://tauri.localhost") => true,
        Some(origin) => origin
            .split_once("://")
            .is_some_and(|(scheme, rest)| (scheme == "http" || scheme == "https") && loopback_host(rest.trim_end_matches('/'))),
    }
}

pub fn get_local_ip() -> String {
    if let Ok(socket) = UdpSocket::bind("0.0.0.0:0") {
        if socket.connect("8.8.8.8:80").is_ok() {
            if let Ok(addr) = socket.local_addr() {
                let ip = addr.ip().to_string();
                if ip != "0.0.0.0" {
                    return ip;
                }
            }
        }
    }
    "127.0.0.1".to_string()
}

pub fn generate_device_id() -> String {
    let mut rng = rand::rng();
    let n1: u32 = rng.random_range(100..999);
    let n2: u32 = rng.random_range(100..999);
    let n3: u32 = rng.random_range(100..999);
    format!("{}-{}-{}", n1, n2, n3)
}

pub fn generate_password() -> String {
    let mut rng = rand::rng();
    const CHARSET: &[u8] = b"abcdefghjkmnpqrstuvwxyz23456789";
    (0..6)
        .map(|_| {
            let idx = rng.random_range(0..CHARSET.len());
            CHARSET[idx] as char
        })
        .collect()
}

pub fn create_initial_state() -> Arc<AppState> {
    let ip = get_local_ip();
    let device_id = generate_device_id();
    let password = generate_password();

    Arc::new(AppState {
        config: RwLock::new(HostConfig {
            device_id,
            password,
            host_ip: ip,
            port: 7860,
            allow_mouse_keyboard: true,
            allow_clipboard: true,
            allow_file_transfer: true,
        }),
        settings: RwLock::new(Settings::load()),
        discovery: std::sync::OnceLock::new(),
        input: InputController::new(),
        auth_failures: Mutex::new(HashMap::new()),
    })
}

// HTTP Handlers
async fn handle_index() -> impl IntoResponse {
    const HTML: &str = include_str!("../../../static/index.html");
    Html(HTML)
}

/// The session password is only shown to this machine: anyone else must type it.
/// Encrypted-channel code for the browser client (built from client/src/secure).
async fn handle_secure_js() -> impl IntoResponse {
    const JS: &str = include_str!("../../../static/novadesk-secure.js");
    ([(header::CONTENT_TYPE, "text/javascript; charset=utf-8")], JS)
}

async fn handle_get_config(
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    State(state): State<Arc<AppState>>,
) -> impl IntoResponse {
    let mut cfg = state.config.read().unwrap().clone();
    cfg.host_ip = get_local_ip();
    if !is_local_request(&addr, &headers) {
        cfg.password.clear();
    }
    Json(cfg)
}

async fn handle_regen_password(
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    State(state): State<Arc<AppState>>,
) -> Response {
    if !is_local_request(&addr, &headers) {
        return StatusCode::FORBIDDEN.into_response();
    }
    let new_pass = generate_password();
    state.config.write().unwrap().password = new_pass.clone();
    Json(serde_json::json!({ "password": new_pass })).into_response()
}

async fn handle_update_permissions(
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    State(state): State<Arc<AppState>>,
    Json(payload): Json<UpdatePermissionsPayload>,
) -> Response {
    if !is_local_request(&addr, &headers) {
        return StatusCode::FORBIDDEN.into_response();
    }
    let mut cfg = state.config.write().unwrap();
    if let Some(mk) = payload.allow_mouse_keyboard {
        cfg.allow_mouse_keyboard = mk;
    }
    if let Some(c) = payload.allow_clipboard {
        cfg.allow_clipboard = c;
    }
    if let Some(ft) = payload.allow_file_transfer {
        cfg.allow_file_transfer = ft;
    }
    Json(serde_json::json!({ "success": true })).into_response()
}

// WebSocket handler
async fn handle_ws(
    ws: WebSocketUpgrade,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    State(state): State<Arc<AppState>>,
) -> impl IntoResponse {
    ws.max_message_size(MAX_CLIENT_MESSAGE)
        .max_frame_size(MAX_CLIENT_MESSAGE)
        .on_upgrade(move |socket| handle_ws_session(socket, state, addr.ip()))
}


/// Frames sent but not yet acknowledged by the viewer. Two keeps the link busy
/// (one frame decoding, one in transit) without building up latency.
const MAX_IN_FLIGHT: usize = 2;
/// Viewers that stop acknowledging (or never do) get frames again after this long.
const ACK_TIMEOUT: Duration = Duration::from_millis(500);
/// Minimum interval between two screen grabs in the fallback capture loop (~60 FPS cap).
const MIN_CAPTURE_INTERVAL: Duration = Duration::from_millis(16);

/// Ack-based flow control between the streaming task and the viewer.
struct FlowControl {
    in_flight: AtomicUsize,
    notify: Notify,
}

impl FlowControl {
    fn new() -> Self {
        Self { in_flight: AtomicUsize::new(0), notify: Notify::new() }
    }

    fn sent(&self) {
        self.in_flight.fetch_add(1, Ordering::AcqRel);
    }

    fn ack(&self) {
        let mut current = self.in_flight.load(Ordering::Acquire);
        while current > 0 {
            match self.in_flight.compare_exchange_weak(current, current - 1, Ordering::AcqRel, Ordering::Acquire) {
                Ok(_) => break,
                Err(actual) => current = actual,
            }
        }
        self.notify.notify_one();
    }

    async fn wait_slot(&self) {
        while self.in_flight.load(Ordering::Acquire) >= MAX_IN_FLIGHT {
            if tokio::time::timeout(ACK_TIMEOUT, self.notify.notified()).await.is_err() {
                self.in_flight.store(0, Ordering::Release);
            }
        }
    }
}

/// Quality settings shared between the receive loop and the streaming task.
struct StreamSettings {
    quality: AtomicU8,
    scale_permille: AtomicU32,
    version: AtomicU32,
}

impl StreamSettings {
    fn new(quality: u8, scale: f32) -> Self {
        Self {
            quality: AtomicU8::new(quality),
            scale_permille: AtomicU32::new((scale * 1000.0) as u32),
            version: AtomicU32::new(0),
        }
    }

    fn get(&self) -> (u8, f32) {
        (
            self.quality.load(Ordering::Relaxed),
            self.scale_permille.load(Ordering::Relaxed) as f32 / 1000.0,
        )
    }

    fn update(&self, quality: Option<u8>, scale: Option<f32>) {
        if let Some(q) = quality {
            self.quality.store(q.clamp(10, 100), Ordering::Relaxed);
        }
        if let Some(s) = scale {
            self.scale_permille.store((s.clamp(0.1, 1.0) * 1000.0) as u32, Ordering::Relaxed);
        }
        self.version.fetch_add(1, Ordering::Release);
    }

    fn version(&self) -> u32 {
        self.version.load(Ordering::Acquire)
    }
}

/// Desktop rectangle of the monitor being streamed.
#[derive(Clone, Copy)]
struct ScreenGeometry {
    x: i32,
    y: i32,
    width: u32,
    height: u32,
}

fn pick_monitor() -> Option<Monitor> {
    let monitors = Monitor::all().unwrap_or_default();
    let primary = monitors.iter().position(|m| m.is_primary().unwrap_or(false)).unwrap_or(0);
    monitors.into_iter().nth(primary)
}

fn monitor_geometry() -> ScreenGeometry {
    match pick_monitor() {
        Some(m) => ScreenGeometry {
            x: m.x().unwrap_or(0),
            y: m.y().unwrap_or(0),
            width: m.width().unwrap_or(1920),
            height: m.height().unwrap_or(1080),
        },
        None => ScreenGeometry { x: 0, y: 0, width: 1920, height: 1080 },
    }
}

async fn handle_ws_session(socket: WebSocket, state: Arc<AppState>, peer: IpAddr) {
    let (mut ws_sender, mut ws_receiver) = socket.split();

    let expected_password = {
        state.config.read().unwrap().password.clone()
    };

    let geometry = tokio::task::spawn_blocking(monitor_geometry)
        .await
        .unwrap_or(ScreenGeometry { x: 0, y: 0, width: 1920, height: 1080 });

    // Matches the viewer's default "balanced" profile
    let settings = Arc::new(StreamSettings::new(65, 0.75));
    let flow = Arc::new(FlowControl::new());
    let authenticated = Arc::new(AtomicBool::new(false));
    let (stop_tx, stop_rx) = watch::channel(false);

    // Outbound WebSocket messages (small buffer: frames must never queue up)
    let (out_tx, mut out_rx) = mpsc::channel::<Outgoing>(2);

    // Sends to the viewer, encrypting everything once the channel is established
    let mut forwarder_handle = tokio::spawn(async move {
        let mut cipher: Option<CipherState> = None;
        while let Some(out) = out_rx.recv().await {
            let msg = match out {
                Outgoing::Plain(text) => Message::Text(text.into()),
                Outgoing::Encrypt(c) => {
                    cipher = Some(c);
                    continue;
                }
                Outgoing::Json(text) => match cipher.as_mut() {
                    Some(c) => Message::Binary(c.seal(secure::KIND_JSON, text.as_bytes()).into()),
                    None => continue,
                },
                Outgoing::Frame(frame) => match cipher.as_mut() {
                    Some(c) => Message::Binary(c.seal(secure::KIND_FRAME, &frame).into()),
                    None => continue,
                },
            };
            if ws_sender.send(msg).await.is_err() {
                break;
            }
        }
    });

    let mut streamer_handle: Option<tokio::task::JoinHandle<()>> = None;

    // Password-authenticated key exchange (see secure.rs): the password never travels
    let sid = secure::new_session_id();
    let unattended = state
        .settings
        .read()
        .unwrap()
        .unattended_password_hash
        .as_deref()
        .and_then(UnattendedSecret::from_phc);
    let hello = serde_json::json!({
        "type": "hello",
        "protocol": secure::PROTOCOL_VERSION,
        "sid": B64.encode(sid),
        "unattended": unattended.as_ref().map(|u| serde_json::json!({
            "salt": u.salt_b64,
            "m": u.m_cost,
            "t": u.t_cost,
            "p": u.p_cost,
            "len": u.prs.len(),
        })),
    });
    let _ = out_tx.send(Outgoing::Plain(hello.to_string())).await;

    let fail = |message: &str| {
        Outgoing::Plain(serde_json::json!({ "type": "auth_result", "success": false, "message": message }).to_string())
    };
    // Exchanges answered with `pake_reply`, waiting for the viewer's confirmation
    let mut exchanges: Option<Vec<(CredentialKind, HostExchange)>> = None;
    let mut rx_cipher: Option<CipherState> = None;

    // Main receive loop for incoming WebSocket messages
    let auth_deadline = tokio::time::Instant::now() + AUTH_TIMEOUT;
    loop {
        let next = if rx_cipher.is_some() {
            ws_receiver.next().await
        } else {
            match tokio::time::timeout_at(auth_deadline, ws_receiver.next()).await {
                Ok(next) => next,
                // Not authenticated within AUTH_TIMEOUT: drop the connection
                Err(_) => break,
            }
        };
        let Some(Ok(msg)) = next else { break };
        if matches!(msg, Message::Close(_)) {
            break;
        }

        // Authenticated: only encrypted messages are accepted
        if let Some(rx) = rx_cipher.as_mut() {
            let Message::Binary(sealed) = msg else { continue };
            let Some((kind, payload)) = rx.open(&sealed) else {
                // Forged, altered or replayed message: end the session
                break;
            };
            if kind == secure::KIND_JSON
                && let Ok(val) = serde_json::from_slice::<serde_json::Value>(&payload)
            {
                handle_viewer_command(&state, &val, &flow, &settings, geometry);
            }
            continue;
        }

        let Message::Text(text) = msg else { continue };
        let Ok(val) = serde_json::from_str::<serde_json::Value>(&text) else {
            continue;
        };
        let str_field = |name: &str| val.get(name).and_then(|v| v.as_str());

        match (val.get("type").and_then(|v| v.as_str()).unwrap_or(""), exchanges.is_some()) {
            // Viewers before the encrypted protocol sent the password in clear
            ("auth", _) => {
                let _ = out_tx.send(fail("Versione di NovaDesk non compatibile: aggiorna l'app con cui ti colleghi")).await;
                break;
            }
            ("pake_init", false) => {
                if !state.begin_auth_attempt(peer) {
                    let _ = out_tx.send(fail("Troppi tentativi errati: riprova tra un minuto")).await;
                    break;
                }
                let mut list = Vec::new();
                let mut reply = serde_json::json!({ "type": "pake_reply", "session": null, "unattended": null });
                let mut invalid = false;
                if let Some(share) = str_field("session") {
                    if expected_password.is_empty() {
                        // No temporary password: answer anyway, no tag can match it
                        reply["session"] = secure::decoy_share_b64().into();
                    } else {
                        let prs = secure::session_prs(&expected_password);
                        match HostExchange::respond(&prs, &sid, CredentialKind::Session, share) {
                            Some(ex) => {
                                reply["session"] = ex.server_share_b64.clone().into();
                                list.push((CredentialKind::Session, ex));
                            }
                            None => invalid = true,
                        }
                    }
                }
                if let (Some(share), Some(secret)) = (str_field("unattended"), unattended.as_ref()) {
                    match HostExchange::respond(&secret.prs, &sid, CredentialKind::Unattended, share) {
                        Some(ex) => {
                            reply["unattended"] = ex.server_share_b64.clone().into();
                            list.push((CredentialKind::Unattended, ex));
                        }
                        None => invalid = true,
                    }
                }
                if invalid {
                    let _ = out_tx.send(fail("Richiesta di accesso non valida")).await;
                    break;
                }
                exchanges = Some(list);
                let _ = out_tx.send(Outgoing::Plain(reply.to_string())).await;
            }
            ("pake_confirm", true) => {
                // Every tag is checked, so timing does not reveal which password matched
                let mut matched = None;
                for (kind, ex) in exchanges.take().unwrap_or_default() {
                    let field = match kind {
                        CredentialKind::Session => "session",
                        CredentialKind::Unattended => "unattended",
                    };
                    let ok = str_field(field)
                        .and_then(|t| B64.decode(t).ok())
                        .is_some_and(|tag| ex.keys().verify_client_tag(&tag));
                    if ok && matched.is_none() {
                        matched = Some(ex);
                    }
                }
                let Some(ex) = matched else {
                    // Slows down guessing on a single connection
                    tokio::time::sleep(Duration::from_secs(1)).await;
                    let _ = out_tx.send(fail("Password non valida")).await;
                    break;
                };
                state.auth_succeeded(peer);
                let keys = ex.into_keys();
                let ok = serde_json::json!({ "type": "pake_ok", "tag": B64.encode(keys.server_tag()) });
                let _ = out_tx.send(Outgoing::Plain(ok.to_string())).await;
                let _ = out_tx.send(Outgoing::Encrypt(CipherState::new(&keys.server_to_client))).await;
                rx_cipher = Some(CipherState::new(&keys.client_to_server));
                authenticated.store(true, Ordering::Relaxed);

                let res = serde_json::json!({
                    "type": "auth_result",
                    "success": true,
                    "width": geometry.width,
                    "height": geometry.height
                });
                let _ = out_tx.send(Outgoing::Json(res.to_string())).await;

                streamer_handle = Some(tokio::spawn(run_streamer(
                    state.clone(),
                    out_tx.clone(),
                    settings.clone(),
                    flow.clone(),
                    stop_rx.clone(),
                    geometry,
                )));
            }
            _ => {}
        }
    }

    // Let the streamer release the screen cast session cleanly before giving up on it
    authenticated.store(false, Ordering::Relaxed);
    let _ = stop_tx.send(true);
    if let Some(mut h) = streamer_handle {
        if tokio::time::timeout(Duration::from_secs(3), &mut h).await.is_err() {
            h.abort();
        }
    }
    // Flush pending messages (e.g. a failed auth_result) before closing
    drop(out_tx);
    if tokio::time::timeout(Duration::from_secs(1), &mut forwarder_handle).await.is_err() {
        forwarder_handle.abort();
    }
}

/// Runs one command from an authenticated viewer.
fn handle_viewer_command(
    state: &AppState,
    val: &serde_json::Value,
    flow: &FlowControl,
    settings: &StreamSettings,
    geometry: ScreenGeometry,
) {
    let msg_type = val.get("type").and_then(|v| v.as_str()).unwrap_or("");
    match msg_type {
        "ack" | "frame_ack" => flow.ack(),
        "set_quality" => {
            let quality = val.get("quality").and_then(|v| v.as_u64()).map(|q| q.min(100) as u8);
            let scale = val.get("scale").and_then(|v| v.as_f64()).map(|s| s as f32);
            settings.update(quality, scale);
        }
        _ => {
            if !state.config.read().unwrap().allow_mouse_keyboard {
                return;
            }
            let input = &state.input;
            let str_field = |name: &str| val.get(name).and_then(|v| v.as_str()).unwrap_or("");
            let button = || val.get("button").and_then(|v| v.as_i64()).unwrap_or(0);
            match msg_type {
                "mouse_move" => {
                    let norm_x = val.get("x").and_then(|v| v.as_f64()).unwrap_or(0.0);
                    let norm_y = val.get("y").and_then(|v| v.as_f64()).unwrap_or(0.0);
                    input.move_mouse_normalized(
                        norm_x,
                        norm_y,
                        (geometry.x, geometry.y),
                        (geometry.width, geometry.height),
                    );
                }
                "mouse_move_relative" => {
                    let dx = val.get("dx").and_then(|v| v.as_f64()).unwrap_or(0.0);
                    let dy = val.get("dy").and_then(|v| v.as_f64()).unwrap_or(0.0);
                    input.move_mouse_relative(dx.round() as i32, dy.round() as i32);
                }
                "mouse_down" => input.mouse_down(button()),
                "mouse_up" => input.mouse_up(button()),
                "mouse_click" => input.mouse_click(button()),
                "mouse_wheel" => {
                    let delta_y = val.get("delta_y").and_then(|v| v.as_i64()).unwrap_or(0);
                    input.mouse_wheel(delta_y);
                }
                "key_down" => input.key_down(str_field("code"), str_field("key")),
                "key_up" => input.key_up(str_field("code"), str_field("key")),
                "text_input" => input.text_input(str_field("text")),
                "special_key" => input.special_key(str_field("key")),
                _ => {}
            }
        }
    }
}

/// Resolves when the session asks the streamer to stop.
async fn stopped(stop_rx: &mut watch::Receiver<bool>) {
    let _ = stop_rx.wait_for(|stop| *stop).await;
}

async fn run_streamer(
    state: Arc<AppState>,
    out_tx: mpsc::Sender<Outgoing>,
    settings: Arc<StreamSettings>,
    flow: Arc<FlowControl>,
    mut stop_rx: watch::Receiver<bool>,
    geometry: ScreenGeometry,
) {
    println!("🎬 [NovaDesk Stream] Client autenticato! Avvio live video stream...");

    #[cfg(target_os = "linux")]
    {
        let is_wayland = std::env::var("XDG_SESSION_TYPE").map(|v| v == "wayland").unwrap_or(false);
        if is_wayland {
            let (q, s) = settings.get();
            match crate::screencast::MutterScreenCastStream::start(q, s).await {
                Ok(stream) => {
                    run_wayland_stream(stream, &state, &out_tx, &settings, &flow, &mut stop_rx).await;
                    return;
                }
                Err(e) => {
                    eprintln!("ℹ️ [NovaDesk Stream] Mutter ScreenCast non disponibile ({}), fallback a standard capture", e);
                }
            }
        }
    }

    // Fallback streaming loop (Windows / Linux X11)
    #[cfg(target_os = "linux")]
    {
        let mut cmd = std::process::Command::new("gsettings");
        crate::screencast::use_host_environment(&mut cmd);
        let _ = cmd.args(["set", "org.gnome.desktop.sound", "event-sounds", "false"]).output();
    }

    let mut last_hash: u64 = 0;
    let mut seen_version = settings.version();
    let mut last_capture = Instant::now() - MIN_CAPTURE_INTERVAL;

    loop {
        tokio::select! {
            _ = flow.wait_slot() => {}
            _ = stopped(&mut stop_rx) => break,
        }

        let wait = MIN_CAPTURE_INTERVAL.saturating_sub(last_capture.elapsed());
        if !wait.is_zero() {
            tokio::time::sleep(wait).await;
        }
        last_capture = Instant::now();

        let version = settings.version();
        if version != seen_version {
            // New quality: force a frame even if the screen did not change
            seen_version = version;
            last_hash = 0;
        }
        let (q, s) = settings.get();
        let input_state = state.clone();

        let frame_result = tokio::task::spawn_blocking(move || {
            let cursor = input_state.input.cursor_position();
            capture_and_encode(geometry, cursor, q, s, last_hash)
        }).await;

        match frame_result {
            Ok(Ok(Some((bytes, hash)))) => {
                last_hash = hash;
                if out_tx.send(Outgoing::Frame(bytes)).await.is_err() {
                    break;
                }
                flow.sent();
            }
            // Screen unchanged since the last frame: nothing to send
            Ok(Ok(None)) => {}
            Ok(Err(e)) => {
                eprintln!("⚠️ [NovaDesk Stream] Errore cattura/codifica frame: {}", e);
                tokio::time::sleep(Duration::from_millis(200)).await;
            }
            Err(e) => {
                eprintln!("⚠️ [NovaDesk Stream] Task error: {}", e);
                break;
            }
        }
    }

    #[cfg(target_os = "linux")]
    {
        let mut cmd = std::process::Command::new("gsettings");
        crate::screencast::use_host_environment(&mut cmd);
        let _ = cmd.args(["set", "org.gnome.desktop.sound", "event-sounds", "true"]).output();
    }

    println!("🛑 [NovaDesk Stream] Sessione video terminata.");
}

#[cfg(target_os = "linux")]
async fn run_wayland_stream(
    mut stream: crate::screencast::MutterScreenCastStream,
    state: &AppState,
    out_tx: &mpsc::Sender<Outgoing>,
    settings: &StreamSettings,
    flow: &FlowControl,
    stop_rx: &mut watch::Receiver<bool>,
) {
    println!("✨ [NovaDesk Stream] Flusso video PipeWire Wayland nativo ATTIVO (cursore incorporato, frame solo su cambiamento)!");

    let input_session = stream.input_session();
    let stream_path = input_session.stream_path().unwrap_or_default().to_string();
    state.input.set_linked_session(input_session);

    let screen_info = serde_json::json!({
        "type": "screen_info",
        "width": stream.width,
        "height": stream.height
    });
    let _ = out_tx.send(Outgoing::Json(screen_info.to_string())).await;

    let mut seen_version = settings.version();
    loop {
        tokio::select! {
            _ = flow.wait_slot() => {}
            _ = stopped(stop_rx) => break,
        }

        let version = settings.version();
        if version != seen_version {
            seen_version = version;
            let (q, s) = settings.get();
            stream.reconfigure(q, s);
        }

        let frame = tokio::select! {
            f = stream.next_frame() => f,
            _ = stopped(stop_rx) => break,
            // Re-check settings periodically even while the screen is static
            _ = tokio::time::sleep(Duration::from_millis(250)) => continue,
        };

        match frame {
            Ok(frame) => {
                if out_tx.send(Outgoing::Frame(frame)).await.is_err() {
                    break;
                }
                flow.sent();
            }
            Err(e) => {
                eprintln!("⚠️ [NovaDesk Wayland Stream] Frame error: {}", e);
                break;
            }
        }
    }

    state.input.clear_linked_session(&stream_path);
    stream.stop().await;
    println!("🛑 [NovaDesk Stream] Sessione video Wayland terminata.");
}

/// Classic arrow pointer: 'B' = black outline, 'W' = white fill.
const CURSOR_SPRITE: [&str; 19] = [
    "B           ",
    "BB          ",
    "BWB         ",
    "BWWB        ",
    "BWWWB       ",
    "BWWWWB      ",
    "BWWWWWB     ",
    "BWWWWWWB    ",
    "BWWWWWWWB   ",
    "BWWWWWWWWB  ",
    "BWWWWWWWWWB ",
    "BWWWWWWWWWWB",
    "BWWWWWWBBBBB",
    "BWWWBWWB    ",
    "BWWBBWWB    ",
    "BWB  BWWB   ",
    "BB   BWWB   ",
    "      BWWB  ",
    "      BBB   ",
];

/// Draws the pointer on a captured frame (screen grabs never include it).
fn draw_cursor(img: &mut image::RgbaImage, x: i32, y: i32, factor: u32) {
    let (w, h) = (img.width() as i32, img.height() as i32);
    let f = factor.max(1) as i32;
    for (row, line) in CURSOR_SPRITE.iter().enumerate() {
        for (col, ch) in line.bytes().enumerate() {
            let color = match ch {
                b'B' => [0, 0, 0, 255],
                b'W' => [255, 255, 255, 255],
                _ => continue,
            };
            for dy in 0..f {
                for dx in 0..f {
                    let px = x + col as i32 * f + dx;
                    let py = y + row as i32 * f + dy;
                    if px >= 0 && py >= 0 && px < w && py < h {
                        img.put_pixel(px as u32, py as u32, image::Rgba(color));
                    }
                }
            }
        }
    }
}

/// Fast non-cryptographic hash used to skip unchanged frames.
fn frame_hash(data: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    let mut chunks = data.chunks_exact(8);
    for c in &mut chunks {
        let v = u64::from_le_bytes(c.try_into().unwrap());
        h = (h ^ v).wrapping_mul(0x0000_0100_0000_01b3).rotate_left(29);
    }
    for &b in chunks.remainder() {
        h = (h ^ b as u64).wrapping_mul(0x0000_0100_0000_01b3);
    }
    h | 1
}

fn encode_jpeg(rgba: &[u8], width: u32, height: u32, quality: u8) -> Result<Vec<u8>, Box<dyn std::error::Error + Send + Sync>> {
    let w = u16::try_from(width).map_err(|_| "Frame troppo largo per JPEG")?;
    let h = u16::try_from(height).map_err(|_| "Frame troppo alto per JPEG")?;
    let mut buf = Vec::with_capacity((width * height / 4) as usize);
    let encoder = jpeg_encoder::Encoder::new(&mut buf, quality.clamp(10, 100));
    encoder.encode(rgba, w, h, jpeg_encoder::ColorType::Rgba)?;
    Ok(buf)
}

/// Captures the monitor, draws the cursor, and encodes a JPEG.
/// Returns `None` if the frame is identical to the one with `last_hash`.
fn capture_and_encode(
    geometry: ScreenGeometry,
    cursor: Option<(i32, i32)>,
    quality: u8,
    scale: f32,
    last_hash: u64,
) -> Result<Option<(Vec<u8>, u64)>, Box<dyn std::error::Error + Send + Sync>> {
    let monitor = pick_monitor().ok_or("No monitor available")?;
    let mut img = monitor.capture_image()?;

    let scale = if scale > 0.05 && scale < 0.98 { scale } else { 1.0 };
    if let Some((cx, cy)) = cursor {
        // Map desktop coordinates to captured pixels (handles DPI-scaled captures)
        let sx = img.width() as f32 / geometry.width.max(1) as f32;
        let sy = img.height() as f32 / geometry.height.max(1) as f32;
        let px = ((cx - geometry.x) as f32 * sx) as i32;
        let py = ((cy - geometry.y) as f32 * sy) as i32;
        // Enlarge the sprite so it keeps its size after downscaling
        let factor = ((sx.max(1.0) / scale).round() as u32).max(1);
        draw_cursor(&mut img, px, py, factor);
    }

    let hash = frame_hash(img.as_raw());
    if hash == last_hash {
        return Ok(None);
    }

    let img = if scale < 1.0 {
        let target_w = ((img.width() as f32 * scale).round() as u32).max(1);
        let target_h = ((img.height() as f32 * scale).round() as u32).max(1);
        image::imageops::resize(&img, target_w, target_h, image::imageops::FilterType::Triangle)
    } else {
        img
    };

    let bytes = encode_jpeg(img.as_raw(), img.width(), img.height(), quality)?;
    Ok(Some((bytes, hash)))
}

pub async fn start_server(state: Arc<AppState>) {
    let port = state.config.read().unwrap().port;
    let (device_id, visible) = (
        state.config.read().unwrap().device_id.clone(),
        state.settings.read().unwrap().lan_visible,
    );
    match crate::discovery::Discovery::start(&device_id, port, visible) {
        Ok(d) => {
            let _ = state.discovery.set(d);
        }
        Err(e) => eprintln!("⚠️ [NovaDesk] Rilevamento in rete non disponibile: {}", e),
    }
    let app = Router::new()
        .route("/", get(handle_index))
        .route("/novadesk-secure.js", get(handle_secure_js))
        .route("/api/config", get(handle_get_config))
        .route("/api/regenerate_password", post(handle_regen_password))
        .route("/api/update_permissions", post(handle_update_permissions))
        .route("/ws", get(handle_ws))
        .route("/ws/", get(handle_ws))
        .route("/ws/session", get(handle_ws))
        .with_state(state);

    let listener = match tokio::net::TcpListener::bind(("0.0.0.0", port)).await {
        Ok(l) => {
            println!("🚀 [NovaDesk Host] In ascolto su http://0.0.0.0:{}", port);
            l
        }
        Err(e) => {
            eprintln!("❌ [NovaDesk Host] Errore bind sulla porta {}: {}", port, e);
            return;
        }
    };

    if let Err(e) = axum::serve(listener, app.into_make_service_with_connect_info::<SocketAddr>()).await {
        eprintln!("❌ [NovaDesk Host] Errore server Axum: {}", e);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_screen_capture() {
        let monitors = Monitor::all().expect("Monitor::all() failed");
        if !monitors.is_empty() {
            let encoded = capture_and_encode(monitor_geometry(), Some((100, 100)), 70, 0.75, 0);
            assert!(encoded.is_ok(), "Encoding failed");
        }
    }

    #[test]
    fn local_requests_need_loopback_host_and_origin() {
        let local: SocketAddr = "127.0.0.1:50000".parse().unwrap();
        let lan: SocketAddr = "192.168.1.20:50000".parse().unwrap();
        let req = |host: &str, origin: Option<&str>| {
            let mut h = HeaderMap::new();
            h.insert(header::HOST, host.parse().unwrap());
            if let Some(o) = origin {
                h.insert(header::ORIGIN, o.parse().unwrap());
            }
            h
        };
        assert!(is_local_request(&local, &req("127.0.0.1:7860", None)));
        assert!(is_local_request(&local, &req("localhost:7860", Some("http://localhost:1420"))));
        assert!(is_local_request(&local, &req("[::1]:7860", Some("tauri://localhost"))));
        assert!(is_local_request(&local, &req("127.0.0.1:7860", Some("http://127.0.0.1:7860"))));
        // DNS rebinding: loopback peer, but the attacker's host name
        assert!(!is_local_request(&local, &req("evil.example:7860", None)));
        // Cross-site request from a page of another site
        assert!(!is_local_request(&local, &req("127.0.0.1:7860", Some("https://evil.example"))));
        assert!(!is_local_request(&local, &req("127.0.0.1:7860", Some("http://127.0.0.1.evil.example"))));
        assert!(!is_local_request(&lan, &req("127.0.0.1:7860", None)));
    }

    #[test]
    fn login_attempts_are_limited_per_address() {
        let state = create_initial_state();
        let a: IpAddr = "192.168.1.20".parse().unwrap();
        let b: IpAddr = "192.168.1.21".parse().unwrap();
        // Attempts are counted when they start, so parallel ones are limited too
        for _ in 0..AUTH_MAX_FAILURES {
            assert!(state.begin_auth_attempt(a));
        }
        assert!(!state.begin_auth_attempt(a));
        assert!(state.begin_auth_attempt(b));
        state.auth_succeeded(b);
        assert!(state.begin_auth_attempt(b));
    }

    /// Moves the real pointer: run by hand with `--ignored`.
    #[test]
    #[ignore]
    fn test_input_enigo() {
        use crate::input::InputController;
        let controller = InputController::new();
        controller.move_mouse_normalized(0.5, 0.5, (0, 0), (1920, 1080));
        controller.move_mouse_relative(10, 10);
    }
}
