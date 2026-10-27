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
use futures_util::stream::FuturesOrdered;
use tokio::sync::{mpsc, watch, Notify};
use xcap::Monitor;

use crate::clipboard::{ClipboardSync, Content, SystemClipboard, POLL_INTERVAL as CLIPBOARD_POLL_INTERVAL};
use crate::input::InputController;
use crate::inputblock::InputBlock;
use crate::transfer::Transfers;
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
    pub clipboard: SystemClipboard,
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
    /// File content: transfer id + bytes (see transfer.rs).
    File(Vec<u8>),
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
/// Largest viewer message: commands, clipboard text (up to 1 MiB) and file chunks.
const MAX_CLIENT_MESSAGE: usize = 2 * 1024 * 1024;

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
    if let Ok(socket) = UdpSocket::bind("0.0.0.0:0")
        && socket.connect("8.8.8.8:80").is_ok()
        && let Ok(addr) = socket.local_addr()
    {
        let ip = addr.ip().to_string();
        if ip != "0.0.0.0" {
            return ip;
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
    // The ID identifies this computer to the others (recents, LAN list): keep it
    let mut settings = Settings::load();
    if settings.device_id.is_none() {
        settings.device_id = Some(generate_device_id());
        if let Err(e) = settings.save() {
            eprintln!("⚠️ [NovaDesk] Impossibile salvare l'ID del dispositivo ({}): cambierà al prossimo avvio", e);
        }
    }
    state_with_settings(settings)
}

fn state_with_settings(settings: Settings) -> Arc<AppState> {
    let ip = get_local_ip();
    let password = generate_password();
    let device_id = settings.device_id.clone().unwrap_or_else(generate_device_id);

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
        settings: RwLock::new(settings),
        discovery: std::sync::OnceLock::new(),
        input: InputController::new(),
        clipboard: SystemClipboard::default(),
        auth_failures: Mutex::new(HashMap::new()),
    })
}

// HTTP Handlers
async fn handle_index() -> impl IntoResponse {
    const HTML: &str = include_str!("../../../static/index.html");
    Html(HTML)
}

/// The session password is only shown to this machine: anyone else must type it.
/// Browser client (built from client/src/WebApp.tsx with `npm run build:web`).
async fn handle_web_js() -> impl IntoResponse {
    const JS: &str = include_str!("../../../static/novadesk-web.js");
    ([(header::CONTENT_TYPE, "text/javascript; charset=utf-8")], JS)
}

async fn handle_web_css() -> impl IntoResponse {
    const CSS: &str = include_str!("../../../static/novadesk-web.css");
    ([(header::CONTENT_TYPE, "text/css; charset=utf-8")], CSS)
}

async fn handle_logo() -> impl IntoResponse {
    const PNG: &[u8] = include_bytes!("../../public/logo.png");
    ([(header::CONTENT_TYPE, "image/png")], PNG)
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
/// With nothing sent for this long the fallback loop resends the screen and,
/// on Windows, restarts Desktop Duplication in case it stopped delivering.
const IDLE_REFRESH: Duration = Duration::from_secs(3);
/// Interval of the `host_status` messages: they tell the viewer the host is
/// alive even when the screen does not change.
const HEARTBEAT_INTERVAL: Duration = Duration::from_secs(2);
/// A viewer that sends pings and then goes silent this long is gone.
const VIEWER_TIMEOUT: Duration = Duration::from_secs(60);
/// Shorter while the host's mouse and keyboard are blocked: whoever sits
/// there must not stay locked out by a viewer that vanished.
const BLOCKED_VIEWER_TIMEOUT: Duration = Duration::from_secs(15);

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

    /// Waits until a frame can be sent, counting `reserved` frames that are
    /// still being encoded as already in flight.
    async fn wait_slot(&self, reserved: usize) {
        let reserved = reserved.min(MAX_IN_FLIGHT - 1);
        while self.in_flight.load(Ordering::Acquire) + reserved >= MAX_IN_FLIGHT {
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
                Outgoing::File(payload) => match cipher.as_mut() {
                    Some(c) => Message::Binary(c.seal(secure::KIND_FILE, &payload).into()),
                    None => continue,
                },
            };
            if ws_sender.send(msg).await.is_err() {
                break;
            }
        }
    });

    let mut streamer_handle: Option<tokio::task::JoinHandle<()>> = None;
    let mut clipboard: Option<Arc<ClipboardSync>> = None;
    let mut transfers: Option<Transfers> = None;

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
    // Viewers that send pings can be timed out; older ones may stay quiet for long
    let mut viewer_pings = false;
    // Physical mouse and keyboard of the host blocked by this viewer
    let mut input_block: Option<InputBlock> = None;
    let input_blocked = Arc::new(AtomicBool::new(false));

    // Main receive loop for incoming WebSocket messages
    let auth_deadline = tokio::time::Instant::now() + AUTH_TIMEOUT;
    loop {
        let next = if rx_cipher.is_some() {
            if viewer_pings {
                let limit = if input_blocked.load(Ordering::Acquire) { BLOCKED_VIEWER_TIMEOUT } else { VIEWER_TIMEOUT };
                match tokio::time::timeout(limit, ws_receiver.next()).await {
                    Ok(next) => next,
                    Err(_) => {
                        println!("🔌 [NovaDesk] Il viewer non risponde da {} s, chiudo la sessione", limit.as_secs());
                        break;
                    }
                }
            } else {
                ws_receiver.next().await
            }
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
            if kind == secure::KIND_FILE
                && let Some(t) = transfers.as_mut()
            {
                t.chunk(&payload).await;
            } else if kind == secure::KIND_JSON
                && let Ok(val) = serde_json::from_slice::<serde_json::Value>(&payload)
            {
                let msg_type = val["type"].as_str().unwrap_or("");
                if msg_type == "ping" {
                    viewer_pings = true;
                } else if msg_type == "block_input" {
                    let enabled = val["enabled"].as_bool().unwrap_or(false);
                    let error = if !enabled {
                        input_block = None;
                        None
                    } else if !state.config.read().unwrap().allow_mouse_keyboard {
                        Some("Il PC remoto non permette il controllo di mouse e tastiera".to_string())
                    } else if input_blocked.load(Ordering::Acquire) {
                        None
                    } else {
                        // Drops a block that Ctrl+Alt+Del already ended
                        input_block = None;
                        let flag = input_blocked.clone();
                        match tokio::task::spawn_blocking(move || InputBlock::start(flag)).await {
                            Ok(Ok(block)) => {
                                input_block = Some(block);
                                None
                            }
                            Ok(Err(e)) => Some(e),
                            Err(e) => Some(e.to_string()),
                        }
                    };
                    let reply = serde_json::json!({
                        "type": "input_block",
                        "enabled": input_blocked.load(Ordering::Acquire),
                        "error": error,
                    });
                    let _ = out_tx.send(Outgoing::Json(reply.to_string())).await;
                } else if Transfers::handles(msg_type)
                    && let Some(t) = transfers.as_mut()
                {
                    let allowed = state.config.read().unwrap().allow_file_transfer;
                    t.command(&val, allowed).await;
                } else {
                    handle_viewer_command(&state, &val, &flow, &settings, geometry, clipboard.as_deref());
                }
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

                let clip = {
                    let state = state.clone();
                    tokio::task::spawn_blocking(move || Arc::new(ClipboardSync::new(&state.clipboard))).await.ok()
                };
                if let Some(clip) = &clip {
                    tokio::spawn(sync_host_clipboard(state.clone(), clip.clone(), out_tx.clone(), stop_rx.clone()));
                }
                clipboard = clip;
                transfers = Some(Transfers::new(out_tx.clone(), state.clone(), clipboard.clone()));
                tokio::spawn(send_heartbeats(out_tx.clone(), stop_rx.clone(), input_blocked.clone()));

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

    // Mouse and keyboard back to whoever sits at the host
    let _ = input_block.take();
    // Let the streamer release the screen cast session cleanly before giving up on it
    authenticated.store(false, Ordering::Relaxed);
    let _ = stop_tx.send(true);
    if let Some(mut h) = streamer_handle
        && tokio::time::timeout(Duration::from_secs(3), &mut h).await.is_err()
    {
        h.abort();
    }
    // Stops downloads, which also hold a sender
    drop(transfers);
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
    clipboard: Option<&ClipboardSync>,
) {
    let msg_type = val.get("type").and_then(|v| v.as_str()).unwrap_or("");
    match msg_type {
        "ack" | "frame_ack" => flow.ack(),
        "clipboard" => {
            if let (Some(clip), Some(text)) = (clipboard, val.get("text").and_then(|v| v.as_str()))
                && state.config.read().unwrap().allow_clipboard
            {
                clip.remote_change(&state.clipboard, text);
            }
        }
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

/// Sends the text copied on the host to the viewer, until the session stops.
async fn sync_host_clipboard(
    state: Arc<AppState>,
    clip: Arc<ClipboardSync>,
    out_tx: mpsc::Sender<Outgoing>,
    mut stop_rx: watch::Receiver<bool>,
) {
    loop {
        tokio::select! {
            _ = tokio::time::sleep(CLIPBOARD_POLL_INTERVAL) => {}
            _ = stopped(&mut stop_rx) => break,
        }
        if !state.config.read().unwrap().allow_clipboard {
            continue;
        }
        let (state, clip) = (state.clone(), clip.clone());
        let change = tokio::task::spawn_blocking(move || {
            Some(match clip.local_change(&state.clipboard)? {
                Content::Text(text) => serde_json::json!({ "type": "clipboard", "text": text }),
                // Announced only: the viewer fetches them if they are to be pasted there
                Content::Files(paths) => crate::transfer::describe_files(&paths),
            })
        });
        let Ok(Some(msg)) = change.await else { continue };
        if out_tx.send(Outgoing::Json(msg.to_string())).await.is_err() {
            break;
        }
    }
}

/// Raises the Windows timer resolution to 1 ms while streaming. By default
/// timers tick every 15.6 ms, so the short pacing sleeps between frames last
/// 15.6 or 31 ms and cap the stream at ~30-40 fps.
#[cfg(windows)]
struct FineTimerResolution;

#[cfg(windows)]
impl FineTimerResolution {
    fn new() -> Self {
        unsafe { windows_sys::Win32::Media::timeBeginPeriod(1) };
        Self
    }
}

#[cfg(windows)]
impl Drop for FineTimerResolution {
    fn drop(&mut self) {
        unsafe { windows_sys::Win32::Media::timeEndPeriod(1) };
    }
}

/// Resolves when the session asks the streamer to stop.
async fn stopped(stop_rx: &mut watch::Receiver<bool>) {
    let _ = stop_rx.wait_for(|stop| *stop).await;
}

/// True while Windows shows a desktop NovaDesk can neither see nor control
/// (UAC prompt, lock screen): the viewer explains why the image is frozen.
fn protected_desktop_active() -> bool {
    #[cfg(windows)]
    {
        crate::securedesk::protected_desktop_active()
    }
    #[cfg(not(windows))]
    {
        false
    }
}

/// Sends `host_status` every `HEARTBEAT_INTERVAL` until the session stops.
async fn send_heartbeats(out_tx: mpsc::Sender<Outgoing>, mut stop_rx: watch::Receiver<bool>, input_blocked: Arc<AtomicBool>) {
    let mut tick = tokio::time::interval(HEARTBEAT_INTERVAL);
    loop {
        tokio::select! {
            _ = stopped(&mut stop_rx) => break,
            _ = tick.tick() => {
                let status = serde_json::json!({
                    "type": "host_status",
                    "protected_desktop": protected_desktop_active(),
                    "input_blocked": input_blocked.load(Ordering::Acquire),
                });
                if out_tx.send(Outgoing::Json(status.to_string())).await.is_err() {
                    break;
                }
            }
        }
    }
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

    #[cfg(windows)]
    let _timer = FineTimerResolution::new();

    let mut source = Some(FrameSource::default());
    let mut seen_version = settings.version();
    let mut last_capture = Instant::now() - MIN_CAPTURE_INTERVAL;
    let mut last_sent = Instant::now();
    // Frames being encoded, in capture order. JPEG encoding is the slowest step
    // (20-35 ms per 1080p frame on one core), so several frames encode in parallel.
    let mut encoding = FuturesOrdered::new();
    let max_encoders = std::thread::available_parallelism().map_or(1, |n| (n.get() / 2).clamp(1, 3));

    loop {
        let pending = encoding.len();
        tokio::select! {
            biased;
            _ = stopped(&mut stop_rx) => break,
            Some(encoded) = encoding.next() => match encoded {
                Ok(Ok(bytes)) => {
                    // Counted before sending: the ack may come back before send() returns
                    flow.sent();
                    if out_tx.send(Outgoing::Frame(bytes)).await.is_err() {
                        break;
                    }
                    last_sent = Instant::now();
                }
                Ok(Err(e)) => eprintln!("⚠️ [NovaDesk Stream] Errore codifica frame: {}", e),
                Err(e) => {
                    eprintln!("⚠️ [NovaDesk Stream] Task error: {}", e);
                    break;
                }
            },
            // Frames still encoding count against the viewer's in-flight budget
            _ = flow.wait_slot(pending.saturating_sub(1)), if pending < max_encoders => {
                let wait = MIN_CAPTURE_INTERVAL.saturating_sub(last_capture.elapsed());
                if !wait.is_zero() {
                    tokio::time::sleep(wait).await;
                }
                last_capture = Instant::now();

                let mut src = source.take().unwrap_or_default();
                let version = settings.version();
                if version != seen_version {
                    // New quality: force a frame even if the screen did not change
                    seen_version = version;
                    src.last_hash = 0;
                }
                if last_sent.elapsed() >= IDLE_REFRESH {
                    src.refresh();
                    // Once per period, also while capture keeps failing
                    last_sent = Instant::now();
                }
                let (q, s) = settings.get();
                let input_state = state.clone();

                // The capture state (DXGI duplication on Windows) travels with the task
                let captured = tokio::task::spawn_blocking(move || {
                    let cursor = input_state.input.cursor_position();
                    let result = src.capture(geometry, cursor);
                    (src, result)
                }).await.map(|(src, result)| {
                    source = Some(src);
                    result
                });

                match captured {
                    Ok(Ok(Some(frame))) => {
                        encoding.push_back(tokio::task::spawn_blocking(move || frame.encode(q, s)));
                    }
                    // Screen unchanged since the last frame: nothing to send
                    Ok(Ok(None)) => {}
                    Ok(Err(e)) => {
                        eprintln!("⚠️ [NovaDesk Stream] Errore cattura frame: {}", e);
                        tokio::time::sleep(Duration::from_millis(200)).await;
                    }
                    Err(e) => {
                        eprintln!("⚠️ [NovaDesk Stream] Task error: {}", e);
                        break;
                    }
                }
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
            _ = flow.wait_slot(0) => {}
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
                // Counted before sending: the ack may come back before send() returns
                flow.sent();
                if out_tx.send(Outgoing::Frame(frame)).await.is_err() {
                    break;
                }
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

/// Draws the pointer on a 4-byte-per-pixel frame (screen grabs never include it).
/// The sprite is black and white, so RGBA and BGRA buffers look the same.
fn draw_cursor(buf: &mut [u8], width: u32, height: u32, x: i32, y: i32, factor: u32) {
    let (w, h) = (width as i32, height as i32);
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
                        let i = (py as usize * width as usize + px as usize) * 4;
                        buf[i..i + 4].copy_from_slice(&color);
                    }
                }
            }
        }
    }
}

/// Fast non-cryptographic hash used to skip unchanged frames.
fn frame_hash(data: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    let (chunks, remainder) = data.as_chunks::<8>();
    for c in chunks {
        let v = u64::from_le_bytes(*c);
        h = (h ^ v).wrapping_mul(0x0000_0100_0000_01b3).rotate_left(29);
    }
    for &b in remainder {
        h = (h ^ b as u64).wrapping_mul(0x0000_0100_0000_01b3);
    }
    h | 1
}

#[derive(Clone, Copy)]
enum PixelOrder {
    Rgba,
    #[cfg_attr(not(windows), allow(dead_code))]
    Bgra,
}

fn encode_jpeg(data: &[u8], width: u32, height: u32, quality: u8, order: PixelOrder) -> Result<Vec<u8>, Box<dyn std::error::Error + Send + Sync>> {
    let w = u16::try_from(width).map_err(|_| "Frame troppo largo per JPEG")?;
    let h = u16::try_from(height).map_err(|_| "Frame troppo alto per JPEG")?;
    let color = match order {
        PixelOrder::Rgba => jpeg_encoder::ColorType::Rgba,
        PixelOrder::Bgra => jpeg_encoder::ColorType::Bgra,
    };
    let mut buf = Vec::with_capacity((width * height / 4) as usize);
    let encoder = jpeg_encoder::Encoder::new(&mut buf, quality.clamp(10, 100));
    encoder.encode(data, w, h, color)?;
    Ok(buf)
}

/// Pointer position in captured pixels and the sprite magnification
/// (handles DPI-scaled captures, where pixels outnumber desktop units).
fn cursor_in_frame(cursor: Option<(i32, i32)>, geometry: ScreenGeometry, width: u32, height: u32) -> Option<(i32, i32, f32)> {
    let (cx, cy) = cursor?;
    let sx = width as f32 / geometry.width.max(1) as f32;
    let sy = height as f32 / geometry.height.max(1) as f32;
    let px = ((cx - geometry.x) as f32 * sx) as i32;
    let py = ((cy - geometry.y) as f32 * sy) as i32;
    Some((px, py, sx.max(1.0)))
}

/// Downscales a captured frame, draws the cursor and encodes a JPEG.
fn compose_and_encode(
    data: &[u8],
    width: u32,
    height: u32,
    order: PixelOrder,
    cursor: Option<(i32, i32, f32)>,
    quality: u8,
    scale: f32,
) -> Result<Vec<u8>, Box<dyn std::error::Error + Send + Sync>> {
    use fast_image_resize::{images::{Image, ImageRef}, FilterType, PixelType, ResizeAlg, ResizeOptions, Resizer};

    let scale = if scale > 0.05 && scale < 0.98 { scale } else { 1.0 };
    let (out_w, out_h, mut out) = if scale < 1.0 {
        // SIMD and multithreaded: image::imageops::resize took tens of ms per frame
        let target_w = ((width as f32 * scale).round() as u32).max(1);
        let target_h = ((height as f32 * scale).round() as u32).max(1);
        let src = ImageRef::new(width, height, data, PixelType::U8x4)?;
        let mut dst = Image::new(target_w, target_h, PixelType::U8x4);
        let options = ResizeOptions::new()
            .resize_alg(ResizeAlg::Convolution(FilterType::Bilinear))
            .use_alpha(false);
        Resizer::new().resize(&src, &mut dst, &options)?;
        (target_w, target_h, dst.into_vec())
    } else {
        (width, height, data.to_vec())
    };

    // Drawn after scaling so the pointer stays sharp and keeps its on-screen size
    if let Some((px, py, dpi)) = cursor {
        let x = (px as f32 * scale) as i32;
        let y = (py as f32 * scale) as i32;
        draw_cursor(&mut out, out_w, out_h, x, y, (dpi.round() as u32).max(1));
    }

    encode_jpeg(&out, out_w, out_h, quality, order)
}

/// A captured screen image waiting to be encoded.
struct RawFrame {
    data: Arc<Vec<u8>>,
    width: u32,
    height: u32,
    order: PixelOrder,
    cursor: Option<(i32, i32, f32)>,
}

impl RawFrame {
    fn encode(&self, quality: u8, scale: f32) -> Result<Vec<u8>, Box<dyn std::error::Error + Send + Sync>> {
        compose_and_encode(&self.data, self.width, self.height, self.order, self.cursor, quality, scale)
    }
}

/// Captures the monitor with xcap (GDI on Windows).
/// Returns `None` if neither the image nor the pointer changed since `last_hash`.
fn capture_xcap(
    geometry: ScreenGeometry,
    cursor: Option<(i32, i32)>,
    last_hash: u64,
) -> Result<Option<(RawFrame, u64)>, Box<dyn std::error::Error + Send + Sync>> {
    let monitor = pick_monitor().ok_or("No monitor available")?;
    let img = monitor.capture_image()?;
    let cursor = cursor_in_frame(cursor, geometry, img.width(), img.height());

    let pointer = cursor.map_or(u64::MAX, |(x, y, _)| ((x as u32 as u64) << 32) | y as u32 as u64);
    let hash = (frame_hash(img.as_raw()) ^ pointer).wrapping_mul(0x0000_0100_0000_01b3) | 1;
    if hash == last_hash {
        return Ok(None);
    }

    let (width, height) = img.dimensions();
    let frame = RawFrame { data: Arc::new(img.into_raw()), width, height, order: PixelOrder::Rgba, cursor };
    Ok(Some((frame, hash)))
}

/// Capture state carried across the frames of the fallback streaming loop.
#[derive(Default)]
struct FrameSource {
    /// Identifies the last frame captured; 0 forces the next one out.
    last_hash: u64,
    #[cfg(windows)]
    dxgi: Option<crate::dxgi::DxgiCapture>,
    #[cfg(windows)]
    dxgi_retry_at: Option<Instant>,
    #[cfg(windows)]
    dxgi_error_logged: bool,
    #[cfg(windows)]
    dxgi_started: bool,
    #[cfg(windows)]
    last_pointer: Option<(i32, i32)>,
}

impl FrameSource {
    /// Makes the next capture send the screen even if it did not change.
    fn refresh(&mut self) {
        self.last_hash = 0;
        // A new duplication starts with a full image: also recovers one that stopped delivering
        #[cfg(windows)]
        {
            self.dxgi = None;
        }
    }

    /// Next frame to encode, or `None` if the screen did not change.
    fn capture(
        &mut self,
        geometry: ScreenGeometry,
        cursor: Option<(i32, i32)>,
    ) -> Result<Option<RawFrame>, Box<dyn std::error::Error + Send + Sync>> {
        #[cfg(windows)]
        if protected_desktop_active() {
            // UAC prompt or lock screen: neither DXGI nor GDI can grab it
            self.refresh();
            return Ok(None);
        }
        #[cfg(windows)]
        if let Some(frame) = self.capture_dxgi(geometry, cursor) {
            return Ok(frame);
        }

        Ok(capture_xcap(geometry, cursor, self.last_hash)?.map(|(frame, hash)| {
            self.last_hash = hash;
            frame
        }))
    }

    /// Frame from Desktop Duplication; `None` means "use GDI this time"
    /// (duplication unavailable, being recreated, or no image yet).
    #[cfg(windows)]
    fn capture_dxgi(&mut self, geometry: ScreenGeometry, cursor: Option<(i32, i32)>) -> Option<Option<RawFrame>> {
        if self.dxgi.is_none() {
            if self.dxgi_retry_at.is_some_and(|at| Instant::now() < at) {
                return None;
            }
            match crate::dxgi::DxgiCapture::new(geometry.x, geometry.y) {
                Ok(capture) => {
                    if !self.dxgi_started || self.dxgi_error_logged {
                        println!("✨ [NovaDesk Stream] Cattura DXGI Desktop Duplication attiva");
                    }
                    self.dxgi_started = true;
                    self.dxgi = Some(capture);
                    self.dxgi_error_logged = false;
                }
                Err(e) => {
                    self.dxgi_failed(e);
                    return None;
                }
            }
        }

        let capture = self.dxgi.as_mut()?;
        let changed = match capture.poll(0) {
            Ok(changed) => changed,
            Err(e) => {
                // Mode change, UAC prompt, fullscreen app...: recreate it shortly
                self.dxgi = None;
                self.dxgi_failed(e);
                return None;
            }
        };
        let (data, width, height) = capture.frame();
        if data.is_empty() {
            return None;
        }

        let cursor = cursor_in_frame(cursor, geometry, width, height);
        let pointer = cursor.map(|(x, y, _)| (x, y));
        if !changed && self.last_hash != 0 && pointer == self.last_pointer {
            return Some(None);
        }
        // Any non-zero value: the GDI path never matches it, so switching back sends a frame
        self.last_hash = 1;
        self.last_pointer = pointer;
        Some(Some(RawFrame { data, width, height, order: PixelOrder::Bgra, cursor }))
    }

    #[cfg(windows)]
    fn dxgi_failed(&mut self, e: Box<dyn std::error::Error + Send + Sync>) {
        if !self.dxgi_error_logged {
            eprintln!("ℹ️ [NovaDesk Stream] DXGI Desktop Duplication non disponibile ({}), uso GDI", e);
            self.dxgi_error_logged = true;
        }
        self.dxgi_retry_at = Some(Instant::now() + Duration::from_secs(1));
    }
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
        .route("/novadesk-web.js", get(handle_web_js))
        .route("/novadesk-web.css", get(handle_web_css))
        .route("/logo.png", get(handle_logo))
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

    /// Captures the real screen (needs a desktop session): run by hand with `--ignored`.
    #[test]
    #[ignore]
    fn test_screen_capture() {
        let monitors = Monitor::all().expect("Monitor::all() failed");
        if !monitors.is_empty() {
            let frame = FrameSource::default().capture(monitor_geometry(), Some((100, 100)));
            let frame = frame.expect("Capture failed").expect("First frame is never skipped");
            assert!(frame.encode(70, 0.75).is_ok(), "Encoding failed");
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
        let state = state_with_settings(Settings::default());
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
