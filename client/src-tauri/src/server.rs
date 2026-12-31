use std::collections::HashMap;
use std::net::{IpAddr, SocketAddr};
use std::sync::{Arc, Mutex, RwLock};
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU32, AtomicUsize, Ordering};
use std::net::UdpSocket;
use std::pin::Pin;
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

use crate::accesslog::{AccessLog, Credential, Outcome};
use crate::approval::{APPROVAL_TIMEOUT, Approvals, Decision};
use crate::clipboard::{ClipboardSync, Content, SystemClipboard, POLL_INTERVAL as CLIPBOARD_POLL_INTERVAL};
use crate::input::InputController;
use crate::inputblock::InputBlock;
use crate::privacy::PrivacyScreen;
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
    /// Failed logins from every address in the current window, apart for the LAN and
    /// for the Internet (`[LAN, INTERNET]`): anyone who knows the Internet ID can use up
    /// the Internet ones, but that must not lock out the computers here.
    auth_failures_total: Mutex<[(u32, Instant); 2]>,
    /// Connections that have not authenticated yet, apart in the same way.
    pending_auth: [AtomicUsize; 2],
    /// The same per address, so that a single one cannot take every slot.
    pending_by_address: Mutex<HashMap<IpAddr, usize>>,
    pub access_log: AccessLog,
    /// Requests waiting for someone at the host (temporary password).
    pub approvals: Approvals,
    /// Internet access (iroh), while it is on.
    pub internet: tokio::sync::Mutex<Option<crate::internet::InternetHost>>,
    /// Persistent key of this host: its public half is the Internet ID, and it signs
    /// each session (`identity_proof`) so viewers can tell this PC from one that
    /// claims its NovaDesk ID.
    pub identity: iroh::SecretKey,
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
    /// Changed areas of the screen (see `pack_patches`; dropped like a frame).
    Patch(Vec<u8>),
    /// Changed areas to stretch over the picture (see `pack_stretched`; dropped like a frame).
    Stretched(Vec<u8>),
    /// H.264 access unit (see `video::VideoFrame::pack`; dropped like a frame).
    Video(Vec<u8>),
    /// File content: transfer id + bytes (see transfer.rs).
    File(Vec<u8>),
}

/// Failed attempts after which an address is locked out for `AUTH_LOCKOUT`.
const AUTH_MAX_FAILURES: u32 = 5;
/// Failed attempts from all addresses together in one `AUTH_LOCKOUT` window:
/// an attacker who changes address (easy with IPv6) still gets few guesses.
const AUTH_MAX_FAILURES_TOTAL: u32 = 30;
const AUTH_LOCKOUT: Duration = Duration::from_secs(60);
/// Connections allowed to be in the handshake at the same time.
const MAX_PENDING_AUTH: usize = 32;
/// How often a session checks whether the monitors changed.
const MONITOR_POLL_INTERVAL: Duration = Duration::from_secs(1);
/// Of those, how many from one address.
const MAX_PENDING_PER_ADDRESS: usize = 8;
/// Index of the LAN and of the Internet in the limits shared by every address.
const LAN: usize = 0;
const INTERNET: usize = 1;
const fn path_index(internet: bool) -> usize {
    if internet { INTERNET } else { LAN }
}

/// The address the limits apply to: a whole IPv6 /64 counts as one address,
/// since a single machine can pick any address inside its prefix.
fn auth_key(ip: IpAddr) -> IpAddr {
    match ip {
        IpAddr::V6(v6) => match v6.to_ipv4_mapped() {
            Some(v4) => IpAddr::V4(v4),
            None => {
                let s = v6.segments();
                IpAddr::V6(std::net::Ipv6Addr::new(s[0], s[1], s[2], s[3], 0, 0, 0, 0))
            }
        },
        v4 => v4,
    }
}

/// A connection counted in `AppState::pending_auth` until it authenticates or closes.
struct PendingAuth<'a>(Option<(&'a AppState, usize, IpAddr)>);

impl PendingAuth<'_> {
    fn done(&mut self) {
        if let Some((state, path, address)) = self.0.take() {
            state.pending_auth[path].fetch_sub(1, Ordering::AcqRel);
            let mut by_address = state.pending_by_address.lock().unwrap();
            if let Some(count) = by_address.get_mut(&address) {
                *count -= 1;
                if *count == 0 {
                    by_address.remove(&address);
                }
            }
        }
    }
}

impl Drop for PendingAuth<'_> {
    fn drop(&mut self) {
        self.done();
    }
}

impl AppState {
    /// Counts a login attempt before checking it, so parallel connections cannot
    /// get more guesses than allowed. Returns false while the address, or the
    /// host as a whole on that path (`internet`: through iroh), is locked out.
    fn begin_auth_attempt(&self, ip: IpAddr, internet: bool) -> bool {
        let ip = auth_key(ip);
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
        let mut totals = self.auth_failures_total.lock().unwrap();
        let total = &mut totals[path_index(internet)];
        if total.1.elapsed() >= AUTH_LOCKOUT {
            *total = (0, Instant::now());
        }
        if total.0 >= AUTH_MAX_FAILURES_TOTAL {
            return false;
        }
        total.0 += 1;
        entry.0 += 1;
        entry.1 = Instant::now();
        true
    }

    fn auth_succeeded(&self, ip: IpAddr, internet: bool) {
        self.auth_failures.lock().unwrap().remove(&auth_key(ip));
        let mut totals = self.auth_failures_total.lock().unwrap();
        let total = &mut totals[path_index(internet)];
        total.0 = total.0.saturating_sub(1);
    }

    /// Reserves a handshake slot; `None` if too many connections are already waiting.
    fn begin_pending_auth(&self, ip: IpAddr, internet: bool) -> Option<PendingAuth<'_>> {
        let (path, address) = (path_index(internet), auth_key(ip));
        let previous = self.pending_auth[path].fetch_add(1, Ordering::AcqRel);
        let from_address = {
            let mut by_address = self.pending_by_address.lock().unwrap();
            let count = by_address.entry(address).or_insert(0);
            *count += 1;
            *count
        };
        let guard = PendingAuth(Some((self, path, address)));
        (previous < MAX_PENDING_AUTH && from_address <= MAX_PENDING_PER_ADDRESS).then_some(guard)
    }
}

/// Features of this host announced in `auth_result` (hosts before 28/10 announce none).
const HOST_FEATURES: &[&str] = &[
    "host_status",
    "monitors",
    "files_sha256",
    "access_request",
    "files_only",
    // Lighter picture while a lot moves on a slow link, sharp again as soon as it stops
    "adaptive",
    #[cfg(windows)]
    "block_input",
    #[cfg(windows)]
    "privacy",
];

/// Unauthenticated connections are closed after this long.
const AUTH_TIMEOUT: Duration = Duration::from_secs(10);
/// Largest viewer message: commands, clipboard text (up to 1 MiB) and file chunks.
const MAX_CLIENT_MESSAGE: usize = 2 * 1024 * 1024;
/// Largest handshake message (the real ones are a few hundred bytes).
const MAX_HANDSHAKE_MESSAGE: usize = 4096;

/// `host[:port]` names this machine's loopback interface.
fn loopback_host(host: &str) -> bool {
    let host = host.trim();
    let name = if let Some(rest) = host.strip_prefix('[') {
        rest.split(']').next().unwrap_or("")
    } else {
        host.rsplit_once(':').map_or(host, |(h, port)| if port.chars().all(|c| c.is_ascii_digit()) { h } else { host })
    };
    name.eq_ignore_ascii_case("localhost") || name.parse::<IpAddr>().is_ok_and(|ip| ip.is_loopback())
}

/// Origins of the NovaDesk app's own webview (desktop and Android).
fn is_app_origin(origin: &str) -> bool {
    matches!(origin, "tauri://localhost" | "http://tauri.localhost" | "https://tauri.localhost")
}

/// `host[:port]` of an `http(s)://` origin.
fn origin_authority(origin: &str) -> Option<&str> {
    let (scheme, rest) = origin.split_once("://")?;
    (scheme == "http" || scheme == "https").then(|| rest.trim_end_matches('/'))
}

/// A request from a program on this machine, not from a web page of another
/// site: loopback peer, loopback Host (blocks DNS rebinding, where an attacker's
/// domain resolves to 127.0.0.1) and no foreign Origin (blocks cross-site requests).
fn is_local_request(addr: &SocketAddr, headers: &HeaderMap) -> bool {
    if !addr.ip().is_loopback() {
        return false;
    }
    let header = |name: header::HeaderName| headers.get(name).and_then(|v| v.to_str().ok());
    if !header(header::HOST).is_some_and(loopback_host) {
        return false;
    }
    match header(header::ORIGIN) {
        None => true,
        Some(origin) => is_app_origin(origin) || origin_authority(origin).is_some_and(loopback_host),
    }
}

/// Host part of `host[:port]`, without brackets for IPv6.
fn host_name(host: &str) -> Option<&str> {
    let host = host.trim();
    if let Some(rest) = host.strip_prefix('[') {
        let (h, tail) = rest.split_once(']')?;
        let port_ok = tail.is_empty()
            || tail.strip_prefix(':').is_some_and(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()));
        return port_ok.then_some(h);
    }
    if host.bytes().filter(|&b| b == b':').count() > 1 {
        return Some(host);
    }
    match host.rsplit_once(':') {
        Some((h, port)) if !port.is_empty() && port.bytes().all(|b| b.is_ascii_digit()) => Some(h),
        Some(_) => None,
        None => Some(host),
    }
}

/// Literal IP address or mDNS `.local` name: not a public domain that could be
/// rebound to a local address (DNS rebinding).
fn is_lan_host(host: &str) -> bool {
    let Some(name) = host_name(host) else { return false };
    name.parse::<IpAddr>().is_ok()
        || (name.len() > 6 && name.as_bytes()[name.len() - 6..].eq_ignore_ascii_case(b".local"))
}

/// Who may open a viewer WebSocket: the NovaDesk apps, programs that send no
/// Origin, the browser client served by this host on a literal IP or `.local`
/// name (same origin, excluding public domains that could use DNS rebinding)
/// and pages served on this machine. Any other web page is refused: otherwise a
/// site opened in a browser on the LAN, or on this PC, could send access
/// requests that look like they come from a known computer.
/// `web_client`: the browser client is on, so its pages (served by this host, from
/// another PC of the LAN) may connect too.
fn is_allowed_ws_origin(headers: &HeaderMap, web_client: bool) -> bool {
    let header = |name: header::HeaderName| headers.get(name).and_then(|v| v.to_str().ok());
    let Some(origin) = header(header::ORIGIN) else { return true };
    if is_app_origin(origin) {
        return true;
    }
    let Some(authority) = origin_authority(origin) else { return false };
    loopback_host(authority)
        || (web_client
            && is_lan_host(authority)
            && header(header::HOST).is_some_and(|host| host.trim().eq_ignore_ascii_case(authority)))
}

/// This computer: loopback, or its own address on the network.
#[cfg_attr(not(windows), allow(dead_code))]
fn is_own_address(ip: IpAddr) -> bool {
    let ip = match ip {
        IpAddr::V6(v6) => v6.to_ipv4_mapped().map(IpAddr::V4).unwrap_or(IpAddr::V6(v6)),
        v4 => v4,
    };
    // Binding works only to an address of this machine: every network card, VPN or
    // virtual adapter (WSL, Hyper-V), not just the one of the default route
    ip.is_loopback() || ip.is_unspecified() || UdpSocket::bind((ip, 0)).is_ok()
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
    let mut changed = false;
    if settings.device_id.is_none() {
        settings.device_id = Some(generate_device_id());
        changed = true;
    }
    // The identity key exists even with Internet access off: viewers recognize the PC by it
    if settings.internet_secret.as_deref().and_then(crate::internet::secret_from_hex).is_none() {
        settings.internet_secret = Some(crate::internet::new_secret_hex());
        changed = true;
    }
    if changed && let Err(e) = settings.save() {
        eprintln!("⚠️ [NovaDesk] Impossibile salvare l'ID del dispositivo ({}): cambierà al prossimo avvio", e);
    }
    state_with_settings(settings)
}

pub(crate) fn state_with_settings(settings: Settings) -> Arc<AppState> {
    let ip = get_local_ip();
    let password = generate_password();
    let device_id = settings.device_id.clone().unwrap_or_else(generate_device_id);
    let identity = settings
        .internet_secret
        .as_deref()
        .and_then(crate::internet::secret_from_hex)
        .unwrap_or_else(iroh::SecretKey::generate);

    Arc::new(AppState {
        identity,
        config: RwLock::new(HostConfig {
            device_id,
            password,
            host_ip: ip,
            port: crate::channel::DEFAULT_PORT,
            allow_mouse_keyboard: true,
            allow_clipboard: true,
            allow_file_transfer: true,
        }),
        settings: RwLock::new(settings),
        discovery: std::sync::OnceLock::new(),
        input: InputController::new(),
        clipboard: SystemClipboard::default(),
        auth_failures: Mutex::new(HashMap::new()),
        auth_failures_total: Mutex::new([(0, Instant::now()); 2]),
        pending_auth: [AtomicUsize::new(0), AtomicUsize::new(0)],
        pending_by_address: Mutex::new(HashMap::new()),
        // Tests must not touch the real log
        access_log: AccessLog::open(if cfg!(test) { None } else { AccessLog::default_path() }),
        internet: tokio::sync::Mutex::new(None),
        approvals: Approvals::default(),
    })
}

/// Password and permissions over HTTP, to this machine only, are for the
/// dashboard opened in a browser during development (`npm run dev`). Released
/// apps use Tauri commands: "this machine" includes the other users logged on
/// to it, and any program of theirs could otherwise take the password and connect.
const LOCAL_HTTP_API: bool = cfg!(debug_assertions);

/// Rules for the pages this host serves (the browser client): only its own
/// scripts and styles, connections back to this host, and no other site may
/// show it inside a frame to trick someone into typing the password there.
const WEB_CSP: &str = "default-src 'self'; script-src 'self'; style-src 'self' 'unsafe-inline'; \
    img-src 'self' data: blob:; connect-src 'self' ws: wss:; worker-src 'self' blob:; child-src 'self' blob:; \
    object-src 'none'; base-uri 'self'; form-action 'none'; frame-ancestors 'none'";

async fn security_headers(mut response: Response) -> Response {
    let headers = response.headers_mut();
    headers.insert(header::CONTENT_SECURITY_POLICY, header::HeaderValue::from_static(WEB_CSP));
    headers.insert(header::X_FRAME_OPTIONS, header::HeaderValue::from_static("DENY"));
    headers.insert(header::X_CONTENT_TYPE_OPTIONS, header::HeaderValue::from_static("nosniff"));
    headers.insert(header::REFERRER_POLICY, header::HeaderValue::from_static("no-referrer"));
    response
}

/// Browser client turned off (`Settings::web_client`): says where to turn it on.
fn web_client_off() -> Response {
    const OFF: &str = "<!doctype html><meta charset=\"utf-8\"><meta name=\"viewport\" content=\"width=device-width\">\
        <title>NovaDesk</title><body style=\"font-family:sans-serif;max-width:32em;margin:3em auto;padding:0 1em\">\
        <h1>Client web spento</h1><p>Per collegarti da un browser, su questo PC apri NovaDesk → Impostazioni → \
        <b>Client web nel browser</b>. Altrimenti usa l'app NovaDesk, che è più sicura.</p>";
    (StatusCode::NOT_FOUND, Html(OFF)).into_response()
}

fn web_client_on(state: &AppState) -> bool {
    state.settings.read().unwrap().web_client
}

// HTTP Handlers
async fn handle_index(State(state): State<Arc<AppState>>) -> Response {
    const HTML: &str = include_str!("../../../static/index.html");
    if !web_client_on(&state) {
        return web_client_off();
    }
    Html(HTML).into_response()
}

/// The session password is only shown to this machine: anyone else must type it.
/// Browser client (built from client/src/WebApp.tsx with `npm run build:web`).
async fn handle_web_js(State(state): State<Arc<AppState>>) -> Response {
    const JS: &str = include_str!("../../../static/novadesk-web.js");
    if !web_client_on(&state) {
        return StatusCode::NOT_FOUND.into_response();
    }
    ([(header::CONTENT_TYPE, "text/javascript; charset=utf-8")], JS).into_response()
}

async fn handle_web_css(State(state): State<Arc<AppState>>) -> Response {
    const CSS: &str = include_str!("../../../static/novadesk-web.css");
    if !web_client_on(&state) {
        return StatusCode::NOT_FOUND.into_response();
    }
    ([(header::CONTENT_TYPE, "text/css; charset=utf-8")], CSS).into_response()
}

async fn handle_logo() -> impl IntoResponse {
    const PNG: &[u8] = include_bytes!("../../public/logo.png");
    ([(header::CONTENT_TYPE, "image/png")], PNG)
}

async fn handle_get_config(
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    State(state): State<Arc<AppState>>,
) -> Response {
    // Only the dashboard outside the app reads it (Dashboard.tsx), from this machine:
    // to anyone else it would give away the NovaDesk ID even with "Visibile nella rete" off
    if !is_local_request(&addr, &headers) {
        return StatusCode::NOT_FOUND.into_response();
    }
    let mut cfg = state.config.read().unwrap().clone();
    cfg.host_ip = get_local_ip();
    if !LOCAL_HTTP_API {
        cfg.password.clear();
    }
    Json(cfg).into_response()
}

async fn handle_regen_password(
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    State(state): State<Arc<AppState>>,
) -> Response {
    if !(LOCAL_HTTP_API && is_local_request(&addr, &headers)) {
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
    if !(LOCAL_HTTP_API && is_local_request(&addr, &headers)) {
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
    headers: HeaderMap,
    State(state): State<Arc<AppState>>,
) -> Response {
    let web_client = state.settings.read().unwrap().web_client;
    if !is_allowed_ws_origin(&headers, web_client) {
        return StatusCode::FORBIDDEN.into_response();
    }
    // Windows with the system service: its agent clicks the UAC prompt too. A program
    // on this very PC that read the fixed password's hash in settings.json could log in
    // here and use it to raise itself to administrator: nobody needs to control this PC
    // from itself, so such connections are refused while the service runs (SECURITY.md)
    #[cfg(windows)]
    if is_own_address(addr.ip()) {
        let check = state.clone();
        if tokio::task::spawn_blocking(move || check.input.system_agent_available()).await.unwrap_or(true) {
            return StatusCode::FORBIDDEN.into_response();
        }
    }
    ws.max_message_size(MAX_CLIENT_MESSAGE)
        .max_frame_size(MAX_CLIENT_MESSAGE)
        .on_upgrade(move |socket| handle_ws_session(socket, state, addr.ip()))
        .into_response()
}


/// Frames sent (or being encoded) but not yet acknowledged by the viewer. The
/// viewer acknowledges after decoding, so each slot spans encode + network +
/// decrypt + decode: with ~50 ms of that between two real PCs, two slots
/// capped the stream at ~40 fps; three reach the capture rate. Measured on
/// Linux with the ack delayed 30 ms: 29 fps with two, 45 with three.
const MAX_IN_FLIGHT: usize = 3;
/// The same for the video stream: its frames are small, so on a link with a long
/// round trip (a relay) more of them can travel at once without piling up. The
/// window caps the stream at window / acknowledge time: with 6, a relay with
/// ~170 ms of acknowledge time held it at ~35 fps on ~4 KB frames (21/11, Windows
/// host over a phone hotspot). Frames that do pile up still shrink the window
/// (`LinkState::window`).
const VIDEO_IN_FLIGHT: usize = 12;
/// The lowest acknowledge time of the last one or two such periods is the link's own
/// delay (round trip, decoding): only what goes beyond it is frames waiting in a queue.
/// Long, so that a link that stays saturated for a while does not pass its queue off
/// as its own delay (which reopened the window and made the picture heavier again).
const BASE_DELAY_PERIOD: Duration = Duration::from_secs(30);
/// Viewers that stop acknowledging (or never do) get frames again after this long.
/// Long enough for a frame to cross a slow relay: sending more before it arrives
/// only piles frames up in the connection (it was 500 ms, and over the Internet the
/// picture ran many seconds late until the viewer gave the host up for dead).
const ACK_TIMEOUT: Duration = Duration::from_secs(4);
/// Minimum interval between two screen grabs in the fallback capture loop (~60 FPS cap).
const MIN_CAPTURE_INTERVAL: Duration = Duration::from_millis(16);
/// Longest wait for the next frame of a Wayland screen cast (a quality change waits at most this).
#[cfg(target_os = "linux")]
const PIPEWIRE_WAIT: Duration = Duration::from_millis(100);
/// How long the first picture of a session waits for the viewer's profile (`set_quality`).
const FIRST_PROFILE_WAIT: Duration = Duration::from_millis(300);
/// Longest wait of a DXGI capture for the next frame (a quality change waits at most this).
#[cfg(windows)]
const DXGI_WAIT_MS: u32 = 100;
/// With nothing sent for this long the fallback loop resends the screen and,
/// on Windows, restarts Desktop Duplication in case it stopped delivering.
const IDLE_REFRESH: Duration = Duration::from_secs(3);
/// Longest wait for a new frame from the system service's agent.
#[cfg(windows)]
const AGENT_CAPTURE_WAIT_MS: u32 = 50;
/// Interval of the `host_status` messages: they tell the viewer the host is
/// alive even when the screen does not change.
const HEARTBEAT_INTERVAL: Duration = Duration::from_secs(2);
/// A viewer that sends pings and then goes silent this long is gone.
const VIEWER_TIMEOUT: Duration = Duration::from_secs(60);
/// Shorter while the host's mouse and keyboard are blocked: whoever sits
/// there must not stay locked out by a viewer that vanished.
const BLOCKED_VIEWER_TIMEOUT: Duration = Duration::from_secs(15);

/// A frame that takes longer than this to be acknowledged means the link cannot
/// carry the stream as it is (a relay, a slow uplink): the picture gets lighter.
const SLOW_FRAME: Duration = Duration::from_millis(500);
/// Smoothed queueing time (acknowledge time beyond the link's own delay) under which
/// the link is doing well.
const FAST_FRAME_MS: f32 = 120.0;
/// Above this smoothed queueing time only two frames travel at once, above twice this
/// only one: frames queued on a slow link are just delay, and everything else waits
/// behind them. The link's own delay does not count: with ~240 ms of round trip
/// through a relay, counting it held the stream at one frame per round trip (~3 fps)
/// while the link carried a tenth of what it could.
const BUSY_FRAME_MS: f32 = 120.0;
/// Shortest time between two steps towards a lighter picture.
const LIGHTER_EVERY: Duration = Duration::from_secs(1);
/// The link must do well this long before the picture gets heavier again (doubled,
/// up to `MAX_HEAVIER_AFTER`, each time that turned out to be too much).
const HEAVIER_AFTER: Duration = Duration::from_secs(8);
const MAX_HEAVIER_AFTER: Duration = Duration::from_secs(120);
/// Quality and scale factors of each step, from the viewer's profile down.
const LINK_STEPS: [(f32, f32); 5] = [(1.0, 1.0), (0.85, 0.85), (0.7, 0.7), (0.55, 0.55), (0.45, 0.42)];
/// Deepest step for a profile the viewer picked by hand: it stays close to what was
/// asked for. Only "Auto" (`adaptive`) goes all the way down.
const MANUAL_STEPS: usize = 2;
/// The picture gets sharp again once nothing large has moved on the screen for this long.
const REFINE_AFTER: Duration = Duration::from_millis(400);
/// Changes over more than this share of the screen are what a slow link cannot carry:
/// they go lighter. Smaller ones (typing, a menu) cost little and stay sharp.
const LIGHT_SHARE: f32 = 0.1;

/// Quality (JPEG, 1-100) and scale of a picture.
type Picture = (u8, f32);

/// A frame being encoded: what goes to the viewer and whether its acknowledge
/// measures the link.
type EncodeTask = std::pin::Pin<Box<dyn std::future::Future<Output = Result<(Result<(Encoded, Option<Rect>), EncodeError>, bool), String>> + Send>>;

/// JPEG encoding on the blocking pool (several frames at once).
fn blocking_task(job: impl FnOnce() -> (Result<(Encoded, Option<Rect>), EncodeError>, bool) + Send + 'static) -> EncodeTask {
    let handle = tokio::task::spawn_blocking(job);
    Box::pin(async move { handle.await.map_err(|e| e.to_string()) })
}

type VideoJob = Box<dyn FnOnce(&mut crate::video::VideoEncoder) + Send>;

/// The video encoder of a session, on its own thread: frames are encoded one at a
/// time in the order they were handed over (each depends on the one before).
struct VideoWorker {
    jobs: std::sync::mpsc::Sender<VideoJob>,
}

impl VideoWorker {
    fn start(bitrate_kbps: u32) -> Self {
        let (jobs, queue) = std::sync::mpsc::channel::<VideoJob>();
        // Ends when the session drops the sender
        let _ = std::thread::Builder::new().name("novadesk-video".into()).spawn(move || {
            let mut encoder = crate::video::VideoEncoder::new(bitrate_kbps);
            for job in queue {
                job(&mut encoder);
            }
        });
        Self { jobs }
    }

    fn encode(&self, job: impl FnOnce(&mut crate::video::VideoEncoder) -> (Result<(Encoded, Option<Rect>), EncodeError>, bool) + Send + 'static) -> EncodeTask {
        let (done, result) = tokio::sync::oneshot::channel();
        let sent = self.jobs.send(Box::new(move |encoder| {
            let _ = done.send(job(encoder));
        }));
        Box::pin(async move {
            sent.map_err(|_| "encoder video terminato".to_string())?;
            result.await.map_err(|_| "encoder video terminato".to_string())
        })
    }
}

/// A `KIND_VIDEO` payload that starts a new picture from scratch.
fn is_key_frame(payload: &[u8]) -> bool {
    payload.first().is_some_and(|flags| flags & 1 != 0)
}

/// Encoding errors in a row after which a session gives up video for JPEG pictures.
const MAX_VIDEO_FAILURES: u32 = 3;

/// Counts a video encoding error; at `MAX_VIDEO_FAILURES` in a row the session goes
/// back to JPEG pictures, which every viewer can draw.
fn video_failed(failures: &mut u32, settings: &StreamSettings, error: &str) {
    *failures += 1;
    eprintln!("⚠️ [NovaDesk Stream] Errore codifica video: {}", error);
    if *failures >= MAX_VIDEO_FAILURES {
        eprintln!("⚠️ [NovaDesk Stream] Video non disponibile per questa sessione: immagini JPEG");
        settings.video.store(false, Ordering::Release);
        settings.version.fetch_add(1, Ordering::Release);
    }
}

/// Share of the video bitrate left at each step of `LINK_STEPS`.
/// The lowest is ~0.8 Mbit/s for "Alta": measured on 7/12 a phone hotspot through n0's
/// relay carried ~110 KB/s, below the 1.3 Mbit/s (~160 KB/s) the lowest step used to be.
const VIDEO_STEPS: [f32; LINK_STEPS.len()] = [1.0, 0.55, 0.3, 0.17, 0.09];
/// A queue that stays above `BUSY_FRAME_MS` this long also makes the picture lighter,
/// not only single frames slower than `SLOW_FRAME`: between the two the window stayed
/// small with the bitrate unchanged, and the stream crawled (~17 fps over a relay).
const QUEUED_LIGHTER_AFTER: Duration = Duration::from_secs(1);
/// Step of `LINK_STEPS` an Internet session starts from: at the full target (8.5 Mbit/s
/// for "Alta") a relay carrying ~110 KB/s spent its first 4-5 s at 2-16 fps stepping
/// down one step a second; a direct link climbs back up in ~16 s (`HEAVIER_AFTER`).
const INTERNET_START_STEP: usize = 2;

/// Target of the H.264 stream (kbit/s) for a profile at a step of the link. "Alta"
/// (quality 85, full size) gets 8.5 Mbit/s, the lowest step of "Auto" ~1.3 (~160 KB/s,
/// still sharp text on measured desktop scenes); smaller pictures need fewer bits.
fn video_bitrate((quality, scale): Picture, step: usize) -> u32 {
    let full = quality as f32 * 100.0 * scale * scale;
    (full * VIDEO_STEPS[step.min(VIDEO_STEPS.len() - 1)]) as u32
}

/// `picture` lowered by a step of `LINK_STEPS`, never above what was asked for.
fn lowered(step: usize, (quality, scale): Picture) -> Picture {
    let (q, s) = LINK_STEPS[step.min(LINK_STEPS.len() - 1)];
    if q == 1.0 {
        return (quality, scale);
    }
    (((quality as f32 * q) as u8).max(20).min(quality), (scale * s).max(0.2).min(scale))
}

/// What the acknowledge times say about the link to the viewer.
struct LinkState {
    /// When each unacknowledged frame was handed to the connection (`None`: a frame
    /// that says nothing about the link, see `FlowControl::sent`).
    sent: std::collections::VecDeque<Option<Instant>>,
    /// Smoothed time from handing a frame over to its acknowledge.
    delay_ms: f32,
    /// Lowest acknowledge time of the current and of the previous `BASE_DELAY_PERIOD`:
    /// the link's own delay. `f32::INFINITY`: no sample.
    base_ms: (f32, f32),
    base_since: Instant,
    /// Index in `LINK_STEPS`.
    step: usize,
    changed: Instant,
    /// The last change was towards a heavier picture.
    got_heavier: bool,
    good_since: Option<Instant>,
    /// Since when the queue has stayed above `BUSY_FRAME_MS`.
    busy_since: Option<Instant>,
    heavier_after: Duration,
}

impl LinkState {
    fn new(now: Instant) -> Self {
        Self {
            sent: Default::default(),
            delay_ms: 0.0,
            base_ms: (f32::INFINITY, f32::INFINITY),
            base_since: now,
            step: 0,
            changed: now,
            got_heavier: false,
            good_since: None,
            busy_since: None,
            heavier_after: HEAVIER_AFTER,
        }
    }

    /// One frame was acknowledged `sample` after it was sent.
    fn record(&mut self, sample: Duration, now: Instant) {
        let ms = sample.as_secs_f32() * 1000.0;
        self.delay_ms = if self.delay_ms == 0.0 { ms } else { self.delay_ms * 0.7 + ms * 0.3 };
        if now.duration_since(self.base_since) >= BASE_DELAY_PERIOD {
            self.base_ms = (f32::INFINITY, self.base_ms.0);
            self.base_since = now;
        }
        self.base_ms.0 = self.base_ms.0.min(ms);
        let base = self.base_ms.0.min(self.base_ms.1);
        if self.queue_ms() > BUSY_FRAME_MS {
            let since = *self.busy_since.get_or_insert(now);
            if now.duration_since(since) >= QUEUED_LIGHTER_AFTER {
                self.busy_since = Some(now);
                self.lighter(now);
                return;
            }
        } else {
            self.busy_since = None;
        }
        if ms - base > SLOW_FRAME.as_secs_f32() * 1000.0 {
            self.lighter(now);
        } else if self.queue_ms() < FAST_FRAME_MS {
            let since = *self.good_since.get_or_insert(now);
            if self.step > 0 && now.duration_since(since) >= self.heavier_after {
                self.step -= 1;
                self.got_heavier = true;
                self.changed = now;
                self.good_since = None;
            }
        } else {
            self.good_since = None;
        }
    }

    fn lighter(&mut self, now: Instant) {
        self.good_since = None;
        let since = now.duration_since(self.changed);
        if since < LIGHTER_EVERY && self.step > 0 {
            return;
        }
        // Right after getting heavier: that step is too much for this link, wait longer next time
        if self.got_heavier && since < Duration::from_secs(4) {
            self.heavier_after = (self.heavier_after * 2).min(MAX_HEAVIER_AFTER);
        }
        self.got_heavier = false;
        self.step = (self.step + 1).min(LINK_STEPS.len() - 1);
        self.changed = now;
    }

    /// Smoothed time frames spend waiting in a queue somewhere on the link.
    fn queue_ms(&self) -> f32 {
        let base = self.base_ms.0.min(self.base_ms.1);
        if base.is_finite() { (self.delay_ms - base).max(0.0) } else { self.delay_ms }
    }

    /// Frames that may travel at once, at most `max`.
    /// Video (small frames, `max` above `MAX_IN_FLIGHT`) narrows in two steps, to half
    /// and then to two: dropping straight from 12 to 2 frames at once held a relay at
    /// ~6-10 fps whenever its queue briefly passed `BUSY_FRAME_MS`.
    fn window(&self, max: usize) -> usize {
        let queue = self.queue_ms();
        let video = max > MAX_IN_FLIGHT;
        if queue > BUSY_FRAME_MS * 2.0 {
            if video { 2 } else { 1 }
        } else if queue > BUSY_FRAME_MS {
            if video { (max / 2).max(2) } else { 2.min(max) }
        } else {
            max
        }
    }
}

/// Ack-based flow control between the streaming task and the viewer. It also
/// measures the link: on a slow one fewer frames travel at once and they get lighter.
struct FlowControl {
    in_flight: AtomicUsize,
    /// Most frames that may travel at once (`MAX_IN_FLIGHT`, or `VIDEO_IN_FLIGHT`).
    max_in_flight: AtomicUsize,
    notify: Notify,
    link: Mutex<LinkState>,
}

impl FlowControl {
    fn new() -> Self {
        Self {
            in_flight: AtomicUsize::new(0),
            max_in_flight: AtomicUsize::new(MAX_IN_FLIGHT),
            notify: Notify::new(),
            link: Mutex::new(LinkState::new(Instant::now())),
        }
    }

    /// Starts `step` steps down instead of at the viewer's profile (sessions over the
    /// Internet): it goes back up by itself once the link has carried it for a while.
    fn start_lighter(&self, step: usize) {
        self.link.lock().unwrap().step = step.min(LINK_STEPS.len() - 1);
    }

    /// The stream is video (small frames) or JPEG pictures.
    fn set_video(&self, video: bool) {
        self.max_in_flight.store(if video { VIDEO_IN_FLIGHT } else { MAX_IN_FLIGHT }, Ordering::Release);
    }

    /// A frame was handed to the connection. `measured`: its acknowledge time tells
    /// how the link is doing (not for the whole sharp pictures sent on purpose, which
    /// are heavy by design and would make a slow link look worse than it is).
    fn sent(&self, measured: bool) {
        self.in_flight.fetch_add(1, Ordering::AcqRel);
        let mut link = self.link.lock().unwrap();
        if link.sent.len() < 16 {
            link.sent.push_back(measured.then(Instant::now));
        }
    }

    fn ack(&self) {
        let mut current = self.in_flight.load(Ordering::Acquire);
        while current > 0 {
            match self.in_flight.compare_exchange_weak(current, current - 1, Ordering::AcqRel, Ordering::Acquire) {
                Ok(_) => break,
                Err(actual) => current = actual,
            }
        }
        {
            let mut link = self.link.lock().unwrap();
            if let Some(Some(at)) = link.sent.pop_front() {
                let now = Instant::now();
                link.record(now.duration_since(at), now);
            }
        }
        self.notify.notify_one();
    }

    /// Step of the link (changes when the picture must get lighter or may get heavier).
    fn step(&self) -> usize {
        self.link.lock().unwrap().step
    }

    /// The viewer's quality and scale, lowered as much as the link needs: for viewers
    /// that cannot stretch lighter areas over their picture, everything is sent like this.
    fn tuned(&self, picture: Picture) -> Picture {
        lowered(self.step(), picture)
    }

    /// For viewers that stretch (`KIND_STRETCH`): how large changes are sent while the
    /// link is slow. `None`: the link carries the viewer's profile as it is.
    fn light(&self, picture: Picture, adaptive: bool) -> Option<Picture> {
        let step = if adaptive { self.step() } else { self.step().min(MANUAL_STEPS) };
        (step > 0).then(|| lowered(step, picture)).filter(|&light| light != picture)
    }

    /// Waits until a frame can be sent, counting `reserved` frames that are
    /// still being encoded as already in flight.
    async fn wait_slot(&self, reserved: usize) {
        loop {
            let window = self.link.lock().unwrap().window(self.max_in_flight.load(Ordering::Acquire));
            if self.in_flight.load(Ordering::Acquire) + reserved.min(window - 1) < window {
                return;
            }
            if tokio::time::timeout(ACK_TIMEOUT, self.notify.notified()).await.is_err() {
                // Nothing came back: the acknowledges are lost or the link is stuck
                self.in_flight.store(0, Ordering::Release);
                let mut link = self.link.lock().unwrap();
                link.sent.clear();
                link.delay_ms = link.delay_ms.max(ACK_TIMEOUT.as_secs_f32() * 1000.0);
                link.lighter(Instant::now());
            }
        }
    }
}

/// Quality settings shared between the receive loop and the streaming task.
struct StreamSettings {
    quality: AtomicU8,
    scale_permille: AtomicU32,
    /// Draw the host's pointer in the frames. Viewers that show their own
    /// pointer turn it off: a drawn one trails behind it by a frame or more.
    /// It still appears while someone at the host moves it.
    cursor: AtomicBool,
    /// The viewer can draw changed areas over the picture it has (`KIND_PATCH`):
    /// then only what changed on the screen is sent. Older viewers get whole frames.
    patches: AtomicBool,
    /// The viewer can also stretch areas sent smaller than its picture (`KIND_STRETCH`):
    /// on a slow link what moves a lot goes lighter and the rest stays sharp.
    stretch: AtomicBool,
    /// "Auto" profile: the link may lower the picture as much as it needs.
    adaptive: AtomicBool,
    /// The viewer decodes H.264 (`KIND_VIDEO`): the screen goes as a video stream.
    video: AtomicBool,
    /// The viewer lost track of the video stream and waits for a key frame.
    keyframe: AtomicBool,
    version: AtomicU32,
}

/// Fields of a `set_quality` message (`None`: unchanged).
#[derive(Default)]
struct QualityUpdate {
    quality: Option<u8>,
    scale: Option<f32>,
    cursor: Option<bool>,
    patches: Option<bool>,
    stretch: Option<bool>,
    adaptive: Option<bool>,
    video: Option<bool>,
}

impl StreamSettings {
    fn new(quality: u8, scale: f32) -> Self {
        Self {
            quality: AtomicU8::new(quality),
            scale_permille: AtomicU32::new((scale * 1000.0) as u32),
            cursor: AtomicBool::new(true),
            patches: AtomicBool::new(false),
            stretch: AtomicBool::new(false),
            adaptive: AtomicBool::new(false),
            video: AtomicBool::new(false),
            keyframe: AtomicBool::new(false),
            version: AtomicU32::new(0),
        }
    }

    fn get(&self) -> (u8, f32) {
        (
            self.quality.load(Ordering::Relaxed),
            self.scale_permille.load(Ordering::Relaxed) as f32 / 1000.0,
        )
    }

    fn cursor(&self) -> bool {
        self.cursor.load(Ordering::Relaxed)
    }

    fn patches(&self) -> bool {
        self.patches.load(Ordering::Relaxed)
    }

    /// Stretched areas are differences too: only with `patches`.
    fn stretch(&self) -> bool {
        self.patches() && self.stretch.load(Ordering::Relaxed)
    }

    fn adaptive(&self) -> bool {
        self.adaptive.load(Ordering::Relaxed)
    }

    fn video(&self) -> bool {
        self.video.load(Ordering::Relaxed)
    }

    /// Whether the viewer asked for a key frame since the last call.
    fn take_keyframe(&self) -> bool {
        self.keyframe.swap(false, Ordering::AcqRel)
    }

    fn update(&self, QualityUpdate { quality, scale, cursor, patches, stretch, adaptive, video }: QualityUpdate) {
        if let Some(v) = video {
            self.video.store(v, Ordering::Relaxed);
        }
        if let Some(p) = patches {
            self.patches.store(p, Ordering::Relaxed);
        }
        if let Some(s) = stretch {
            self.stretch.store(s, Ordering::Relaxed);
        }
        if let Some(a) = adaptive {
            self.adaptive.store(a, Ordering::Relaxed);
        }
        if let Some(q) = quality {
            self.quality.store(q.clamp(10, 100), Ordering::Relaxed);
        }
        if let Some(s) = scale {
            self.scale_permille.store((s.clamp(0.1, 1.0) * 1000.0) as u32, Ordering::Relaxed);
        }
        if let Some(c) = cursor {
            self.cursor.store(c, Ordering::Relaxed);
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

/// A monitor the viewer can pick (sent in `auth_result`).
#[derive(Clone, PartialEq, Debug, Serialize)]
struct MonitorInfo {
    name: String,
    x: i32,
    y: i32,
    width: u32,
    height: u32,
    primary: bool,
    /// Connector recorded by the GNOME Wayland screen cast.
    #[serde(skip)]
    connector: Option<String>,
}

impl MonitorInfo {
    fn geometry(&self) -> ScreenGeometry {
        ScreenGeometry { x: self.x, y: self.y, width: self.width, height: self.height }
    }
}

#[cfg(target_os = "linux")]
fn is_wayland() -> bool {
    std::env::var("XDG_SESSION_TYPE").is_ok_and(|v| v == "wayland")
}

/// Monitors of this computer, never empty.
fn list_monitors() -> Vec<MonitorInfo> {
    let list = detect_monitors();
    if list.is_empty() {
        let name = "Schermo".to_string();
        return vec![MonitorInfo { name, x: 0, y: 0, width: 1920, height: 1080, primary: true, connector: None }];
    }
    list
}

/// Monitors of this computer; empty if none answers (all off, or changing right now).
fn detect_monitors() -> Vec<MonitorInfo> {
    #[cfg(target_os = "linux")]
    if is_wayland()
        && let Some(list) = crate::screencast::wayland_monitors()
        && !list.is_empty()
    {
        return list
            .into_iter()
            .map(|m| MonitorInfo {
                name: m.name,
                x: m.x,
                y: m.y,
                width: m.width,
                height: m.height,
                primary: m.primary,
                connector: Some(m.connector),
            })
            .collect();
    }
    Monitor::all()
        .unwrap_or_default()
        .iter()
        .map(|m| MonitorInfo {
            name: m.friendly_name().or_else(|_| m.name()).unwrap_or_default(),
            x: m.x().unwrap_or(0),
            y: m.y().unwrap_or(0),
            width: m.width().unwrap_or(1920),
            height: m.height().unwrap_or(1080),
            primary: m.is_primary().unwrap_or(false),
            connector: None,
        })
        .collect()
}

/// Tells when resolution, position or number of the monitors change, until the session
/// stops. Only once the new layout is seen twice in a row: during a change it goes
/// through states that do not last.
async fn watch_monitors(changed: watch::Sender<Vec<MonitorInfo>>, mut stop_rx: watch::Receiver<bool>) {
    let mut candidate: Option<Vec<MonitorInfo>> = None;
    loop {
        tokio::select! {
            _ = tokio::time::sleep(MONITOR_POLL_INTERVAL) => {}
            _ = stopped(&mut stop_rx) => break,
        }
        let now = tokio::task::spawn_blocking(detect_monitors).await.unwrap_or_default();
        if now.is_empty() || now == *changed.borrow() {
            candidate = None;
        } else if candidate.as_ref() == Some(&now) {
            candidate = None;
            if changed.send(now).is_err() {
                break;
            }
        } else {
            candidate = Some(now);
        }
    }
}

/// Where the monitor `current` is in the new `list`; the primary one if it is gone.
fn same_monitor(list: &[MonitorInfo], current: &MonitorInfo, index: usize) -> usize {
    let same = |m: &MonitorInfo| m.connector == current.connector && m.name == current.name;
    // Two identical models have the same name: the one in the same place comes first
    if list.get(index).is_some_and(same) {
        return index;
    }
    list.iter().position(same).unwrap_or_else(|| primary_index(list))
}

fn primary_index(monitors: &[MonitorInfo]) -> usize {
    monitors.iter().position(|m| m.primary).unwrap_or(0)
}

/// The xcap monitor whose desktop origin is (`x`, `y`), or the primary one.
fn monitor_at(x: i32, y: i32) -> Option<Monitor> {
    let monitors = Monitor::all().unwrap_or_default();
    let index = monitors
        .iter()
        .position(|m| m.x().ok() == Some(x) && m.y().ok() == Some(y))
        .or_else(|| monitors.iter().position(|m| m.is_primary().unwrap_or(false)))
        .unwrap_or(0);
    monitors.into_iter().nth(index)
}

#[cfg(test)]
fn monitor_geometry() -> ScreenGeometry {
    let monitors = list_monitors();
    monitors[primary_index(&monitors)].geometry()
}

/// Starts streaming `monitor`; the sender stops it.
fn spawn_streamer(
    state: &Arc<AppState>,
    out_tx: &mpsc::Sender<Outgoing>,
    settings: &Arc<StreamSettings>,
    flow: &Arc<FlowControl>,
    monitor: &MonitorInfo,
) -> (tokio::task::JoinHandle<()>, watch::Sender<bool>) {
    let (stop_tx, stop_rx) = watch::channel(false);
    let handle = tokio::spawn(run_streamer(
        state.clone(),
        out_tx.clone(),
        settings.clone(),
        flow.clone(),
        stop_rx,
        monitor.geometry(),
        monitor.connector.clone(),
    ));
    (handle, stop_tx)
}

/// Stops a streamer, giving it time to release the screen cast session cleanly.
async fn stop_streamer(streamer: Option<(tokio::task::JoinHandle<()>, watch::Sender<bool>)>) {
    if let Some((mut handle, stop)) = streamer {
        let _ = stop.send(true);
        if tokio::time::timeout(Duration::from_secs(3), &mut handle).await.is_err() {
            handle.abort();
        }
    }
}

async fn handle_ws_session(socket: WebSocket, state: Arc<AppState>, peer: IpAddr) {
    let (sender, receiver) = socket.split();
    handle_session(Box::pin(sender), Box::pin(receiver), state, peer, None).await;
}

/// One viewer, from the LAN (WebSocket) or the Internet (internet.rs).
/// `peer` is what the login limits count; `label` replaces it in the access log.
pub async fn handle_session(
    mut ws_sender: Pin<Box<dyn futures_util::Sink<Message, Error = axum::Error> + Send>>,
    mut ws_receiver: Pin<Box<dyn futures_util::Stream<Item = Result<Message, axum::Error>> + Send>>,
    state: Arc<AppState>,
    peer: IpAddr,
    label: Option<String>,
) {
    // Viewers through iroh come with a label (internet.rs)
    let internet = label.is_some();
    // Too many connections still in the handshake: refuse before doing any work
    let Some(mut pending) = state.begin_pending_auth(peer, internet) else { return };

    let expected_password = {
        state.config.read().unwrap().password.clone()
    };

    // Known after authentication: nobody without the password makes the host enumerate screens
    let mut geometry = ScreenGeometry { x: 0, y: 0, width: 1920, height: 1080 };

    // Matches the viewer's default "balanced" profile
    let settings = Arc::new(StreamSettings::new(65, 0.75));
    let flow = Arc::new(FlowControl::new());
    if internet {
        flow.start_lighter(INTERNET_START_STEP);
    }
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
                Outgoing::Patch(patches) => match cipher.as_mut() {
                    Some(c) => Message::Binary(c.seal(secure::KIND_PATCH, &patches).into()),
                    None => continue,
                },
                Outgoing::Stretched(patches) => match cipher.as_mut() {
                    Some(c) => Message::Binary(c.seal(secure::KIND_STRETCH, &patches).into()),
                    None => continue,
                },
                Outgoing::Video(payload) => match cipher.as_mut() {
                    Some(c) => Message::Binary(c.seal(secure::KIND_VIDEO, &payload).into()),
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

    let mut streamer: Option<(tokio::task::JoinHandle<()>, watch::Sender<bool>)> = None;
    // Monitors of the host and the one being streamed (known after authentication)
    let mut monitors: Vec<MonitorInfo> = Vec::new();
    let mut monitor_index = 0usize;
    // New layouts while the session runs (`watch_monitors`); quiet until it starts
    let (monitors_tx, mut monitors_rx) = watch::channel(Vec::new());
    let mut monitors_tx = Some(monitors_tx);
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
    // Viewers without a password may ask to come in: only if someone can answer
    let accepts_requests = state.settings.read().unwrap().allow_access_requests && state.approvals.has_notifier();
    let hello = serde_json::json!({
        "type": "hello",
        "protocol": secure::PROTOCOL_VERSION,
        "sid": B64.encode(sid),
        "request": accepts_requests,
        // Viewers asking for files only leave older hosts before authenticating
        "files_only": true,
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
    // Access request: the viewer's commitment and the host's nonce (secure.rs).
    let mut request_commit: Option<[u8; 32]> = None;
    let mut request_nonce = [0u8; secure::REQUEST_NONCE_LEN];
    let mut rx_cipher: Option<CipherState> = None;
    // Viewers that send pings can be timed out; older ones may stay quiet for long
    let mut viewer_pings = false;
    // Physical mouse and keyboard of the host blocked by this viewer
    let mut input_block: Option<InputBlock> = None;
    // Host's screen blacked out for whoever sits there
    let mut privacy: Option<PrivacyScreen> = None;
    let input_blocked = Arc::new(AtomicBool::new(false));
    // Mouse and keyboard of the viewer, applied on their own thread (see playout.rs)
    let input = {
        let state = state.clone();
        crate::playout::Player::start(move |(val, geometry): (serde_json::Value, ScreenGeometry)| {
            apply_input(&state, &val, geometry)
        })
    };
    // Authenticated with the temporary password (not the fixed one)
    let mut used_temporary_password = false;
    // Viewer asked for file transfer only: no screen capture, no input
    let mut files_only = false;
    // Entry of this session in the access log, and the host's request to close it
    let mut log_id: Option<u64> = None;
    let mut kicked: Option<watch::Receiver<bool>> = None;
    let peer_text = label.unwrap_or_else(|| peer.to_canonical().to_string());

    // Main receive loop for incoming WebSocket messages
    let auth_deadline = tokio::time::Instant::now() + AUTH_TIMEOUT;
    loop {
        let next = if rx_cipher.is_some() {
            let limit = viewer_pings.then(|| {
                if input_blocked.load(Ordering::Acquire) { BLOCKED_VIEWER_TIMEOUT } else { VIEWER_TIMEOUT }
            });
            tokio::select! {
                biased;
                _ = closed_by_host(&mut kicked) => {
                    println!("🔌 [NovaDesk] Sessione chiusa da chi è al PC");
                    break;
                }
                // The pattern never matches again once the watcher has ended
                Ok(()) = monitors_rx.changed() => {
                    let list = monitors_rx.borrow_and_update().clone();
                    let index = same_monitor(&list, &monitors[monitor_index], monitor_index);
                    let restart = list[index] != monitors[monitor_index];
                    monitors = list;
                    monitor_index = index;
                    if restart {
                        println!("🖥️ [NovaDesk] Schermi cambiati: riparto da {}", monitors[index].name);
                        stop_streamer(streamer.take()).await;
                        geometry = monitors[index].geometry();
                        streamer = Some(spawn_streamer(&state, &out_tx, &settings, &flow, &monitors[index]));
                    }
                    let msg = serde_json::json!({
                        "type": "monitor",
                        "index": monitor_index,
                        "width": geometry.width,
                        "height": geometry.height,
                        // Viewers before 1.0.16 only read the index
                        "monitors": monitors,
                    });
                    let _ = out_tx.send(Outgoing::Json(msg.to_string())).await;
                    continue;
                }
                next = async {
                    match limit {
                        Some(limit) => tokio::time::timeout(limit, ws_receiver.next()).await.ok(),
                        None => Some(ws_receiver.next().await),
                    }
                } => match next {
                    Some(next) => next,
                    None => {
                        println!("🔌 [NovaDesk] Il viewer non risponde da {} s, chiudo la sessione", limit.unwrap_or_default().as_secs());
                        break;
                    }
                },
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
                } else if files_only && !Transfers::handles(msg_type) {
                    // Screen, mouse and keyboard are not part of this session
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
                } else if msg_type == "privacy" {
                    let enabled = val["enabled"].as_bool().unwrap_or(false);
                    let error = if !enabled {
                        privacy = None;
                        None
                    } else if privacy.is_some() {
                        None
                    } else {
                        match tokio::task::spawn_blocking(PrivacyScreen::start).await {
                            Ok(Ok(screen)) => {
                                privacy = Some(screen);
                                None
                            }
                            Ok(Err(e)) => Some(e),
                            Err(e) => Some(e.to_string()),
                        }
                    };
                    let reply = serde_json::json!({ "type": "privacy", "enabled": privacy.is_some(), "error": error });
                    let _ = out_tx.send(Outgoing::Json(reply.to_string())).await;
                } else if msg_type == "select_monitor" {
                    let wanted = val["index"].as_u64().map(|i| i as usize).filter(|&i| i < monitors.len());
                    if let Some(index) = wanted
                        && index != monitor_index
                    {
                        stop_streamer(streamer.take()).await;
                        monitor_index = index;
                        geometry = monitors[index].geometry();
                        streamer = Some(spawn_streamer(&state, &out_tx, &settings, &flow, &monitors[index]));
                    }
                    let reply = serde_json::json!({
                        "type": "monitor",
                        "index": monitor_index,
                        "width": geometry.width,
                        "height": geometry.height,
                    });
                    let _ = out_tx.send(Outgoing::Json(reply.to_string())).await;
                } else if Transfers::handles(msg_type)
                    && let Some(t) = transfers.as_mut()
                {
                    let allowed = state.config.read().unwrap().allow_file_transfer;
                    t.command(&val, allowed).await;
                } else {
                    handle_viewer_command(&state, val, &flow, &settings, geometry, clipboard.as_deref(), &input);
                }
            }
            continue;
        }

        let Message::Text(text) = msg else { continue };
        if text.len() > MAX_HANDSHAKE_MESSAGE {
            break;
        }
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
                if !state.begin_auth_attempt(peer, internet) {
                    state.access_log.failure(&peer_text, Outcome::LockedOut);
                    let _ = out_tx.send(fail("Troppi tentativi errati: riprova tra un minuto")).await;
                    break;
                }
                files_only = str_field("mode") == Some("files");
                let mut list = Vec::new();
                let mut reply = serde_json::json!({ "type": "pake_reply", "session": null, "unattended": null, "request": null });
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
                if let (Some(share), true) = (str_field("request"), accepts_requests) {
                    // Viewers before the 6-digit code send no commitment: their code could be matched
                    let Some(commit) = str_field("request_commit").and_then(|c| B64.decode(c).ok()).and_then(|c| <[u8; 32]>::try_from(c).ok()) else {
                        let _ = out_tx.send(fail("Per collegarti senza password aggiorna NovaDesk sul dispositivo da cui ti colleghi")).await;
                        break;
                    };
                    request_commit = Some(commit);
                    request_nonce = secure::new_request_nonce();
                    reply["request_nonce"] = B64.encode(request_nonce).into();
                    match HostExchange::respond(&secure::request_prs(), &sid, CredentialKind::Request, share) {
                        Some(ex) => {
                            reply["request"] = ex.server_share_b64.clone().into();
                            list.push((CredentialKind::Request, ex));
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
                    let ok = str_field(kind.field())
                        .and_then(|t| B64.decode(t).ok())
                        .is_some_and(|tag| ex.keys().verify_client_tag(&tag));
                    if ok && matched.is_none() {
                        matched = Some((kind, ex));
                    }
                }
                let Some((kind, ex)) = matched else {
                    state.access_log.failure(&peer_text, Outcome::WrongPassword);
                    // Slows down guessing on a single connection
                    tokio::time::sleep(Duration::from_secs(1)).await;
                    let _ = out_tx.send(fail("Password non valida")).await;
                    break;
                };
                let is_request = kind == CredentialKind::Request;
                // The viewer's nonce must be the one it committed to before seeing the host's
                let request_code = if is_request {
                    let reveal = str_field("request_reveal").and_then(|r| B64.decode(r).ok());
                    match (reveal, request_commit) {
                        (Some(reveal), Some(commit)) if reveal.len() == secure::REQUEST_NONCE_LEN && secure::request_commitment(&reveal) == commit => {
                            Some(ex.keys().request_code(&reveal, &request_nonce))
                        }
                        _ => {
                            state.access_log.failure(&peer_text, Outcome::WrongPassword);
                            let _ = out_tx.send(fail("Richiesta di accesso non valida")).await;
                            break;
                        }
                    }
                } else {
                    None
                };
                if files_only && !state.config.read().unwrap().allow_file_transfer {
                    if !is_request {
                        state.auth_succeeded(peer, internet);
                    }
                    let _ = out_tx.send(fail("Il PC remoto non permette il trasferimento file")).await;
                    break;
                }
                // A request is not a right password: the failure count stays until it is accepted
                if !is_request {
                    state.auth_succeeded(peer, internet);
                }
                // Someone at the host accepts first (approval.rs): always for a request,
                // for passwords only with "Chiedi conferma per ogni connessione"
                let ask = is_request
                    || (state.settings.read().unwrap().confirm_every_connection && state.approvals.has_notifier());
                if ask {
                    let code = request_code.clone();
                    let wait = serde_json::json!({
                        "type": "auth_wait",
                        "timeout": APPROVAL_TIMEOUT.as_secs(),
                        "kind": kind.field(),
                    });
                    let _ = out_tx.send(Outgoing::Plain(wait.to_string())).await;
                    let who = if files_only { format!("{} · solo file", peer_text) } else { peer_text.clone() };
                    let decision = tokio::select! {
                        decision = state.approvals.ask(&who, code, APPROVAL_TIMEOUT) => decision,
                        // The viewer gave up: the request disappears from the host's screen
                        _ = ws_receiver.next() => Decision::Rejected,
                    };
                    let refusal = match decision {
                        Decision::Accepted => None,
                        Decision::Rejected => Some((Outcome::Rejected, "Accesso rifiutato dal PC remoto")),
                        Decision::TimedOut => Some((Outcome::Unanswered, "Nessuno ha accettato la richiesta sul PC remoto")),
                        Decision::Busy => Some((Outcome::Rejected, "Sul PC remoto c'è già una richiesta di accesso in attesa: riprova tra poco")),
                    };
                    if let Some((outcome, message)) = refusal {
                        state.access_log.failure(&peer_text, outcome);
                        let _ = out_tx.send(fail(message)).await;
                        break;
                    }
                    if is_request {
                        state.auth_succeeded(peer, internet);
                    }
                }
                pending.done();
                used_temporary_password = kind == CredentialKind::Session;
                let credential = match kind {
                    CredentialKind::Session => Credential::Temporary,
                    CredentialKind::Unattended => Credential::Fixed,
                    CredentialKind::Request => Credential::Request,
                };
                let (id, kick) = state.access_log.session_started(&peer_text, credential, files_only);
                log_id = Some(id);
                kicked = Some(kick);
                monitors = tokio::task::spawn_blocking(list_monitors).await.unwrap_or_default();
                if monitors.is_empty() {
                    let name = "Schermo".to_string();
                    monitors.push(MonitorInfo { name, x: 0, y: 0, width: 1920, height: 1080, primary: true, connector: None });
                }
                monitor_index = primary_index(&monitors);
                geometry = monitors[monitor_index].geometry();
                let keys = ex.into_keys();
                let server_tag = keys.server_tag();
                let ok = serde_json::json!({ "type": "pake_ok", "tag": B64.encode(server_tag) });
                let _ = out_tx.send(Outgoing::Plain(ok.to_string())).await;
                let _ = out_tx.send(Outgoing::Encrypt(CipherState::new(&keys.server_to_client))).await;
                rx_cipher = Some(CipherState::new(&keys.client_to_server));
                authenticated.store(true, Ordering::Relaxed);

                // From the settings, not `state.internet`: that lock is held while Internet
                // access starts or stops, and logins must not wait for it
                let internet_id = state
                    .settings
                    .read()
                    .unwrap()
                    .internet_enabled
                    .then(|| state.identity.public().to_string());
                let device_id = state.config.read().unwrap().device_id.clone();
                let res = serde_json::json!({
                    "type": "auth_result",
                    "success": true,
                    "width": geometry.width,
                    "height": geometry.height,
                    "version": env!("NOVADESK_VERSION"),
                    "monitors": monitors,
                    "monitor": monitor_index,
                    // Known only after authentication: the viewer remembers it to come back from outside
                    "internet_id": internet_id,
                    // The viewer keeps a saved PC by it: it stays the same when the IP changes
                    "identity": identity_proof(&state.identity, &server_tag, &device_id),
                    "device_id": device_id,
                    // Viewers explain a missing feature instead of a button doing nothing
                    "features": HOST_FEATURES,
                    "mode": if files_only { "files" } else { "full" },
                });
                let _ = out_tx.send(Outgoing::Json(res.to_string())).await;

                let clip = if files_only {
                    None
                } else {
                    let state = state.clone();
                    tokio::task::spawn_blocking(move || Arc::new(ClipboardSync::new(&state.clipboard))).await.ok()
                };
                if let Some(clip) = &clip {
                    tokio::spawn(sync_host_clipboard(state.clone(), clip.clone(), out_tx.clone(), stop_rx.clone()));
                }
                clipboard = clip;
                let read_only = files_only && state.settings.read().unwrap().files_only_read_only;
                transfers = Some(Transfers::new(out_tx.clone(), state.clone(), clipboard.clone(), read_only));
                tokio::spawn(send_heartbeats(state.clone(), out_tx.clone(), stop_rx.clone(), input_blocked.clone()));

                if !files_only {
                    if let Some(tx) = monitors_tx.take() {
                        tx.send_replace(monitors.clone());
                        monitors_rx.mark_unchanged();
                        tokio::spawn(watch_monitors(tx, stop_rx.clone()));
                    }
                    streamer = Some(spawn_streamer(&state, &out_tx, &settings, &flow, &monitors[monitor_index]));
                }
            }
            _ => {}
        }
    }

    if let Some(id) = log_id {
        state.access_log.session_ended(id);
    }
    // What the viewer sent is applied before its keys are released
    let _ = tokio::task::spawn_blocking(move || input.finish(Duration::from_secs(1))).await;
    // A key or button held when the viewer left would stay pressed. A session for files
    // only pressed nothing: what is held belongs to another viewer
    if authenticated.load(Ordering::Relaxed) && !files_only {
        state.input.release_all();
    }
    // Mouse, keyboard and screen back to whoever sits at the host
    let _ = input_block.take();
    let _ = privacy.take();
    // Let the streamer release the screen cast session cleanly before giving up on it
    authenticated.store(false, Ordering::Relaxed);
    let _ = stop_tx.send(true);
    stop_streamer(streamer.take()).await;
    // Stops downloads, which also hold a sender
    drop(transfers);
    // Flush pending messages (e.g. a failed auth_result) before closing
    drop(out_tx);
    if tokio::time::timeout(Duration::from_secs(1), &mut forwarder_handle).await.is_err() {
        forwarder_handle.abort();
    }

    // With the system service a session reaches even the UAC prompt and the
    // lock screen: the temporary password is then good for one session only
    #[cfg(windows)]
    if used_temporary_password {
        let state = state.clone();
        let _ = tokio::task::spawn_blocking(move || {
            if state.input.system_agent_available() {
                state.config.write().unwrap().password = generate_password();
            }
        })
        .await;
    }
    #[cfg(not(windows))]
    let _ = used_temporary_password;
}

/// Resolves when whoever sits at the host closes the session from the app.
async fn closed_by_host(kicked: &mut Option<watch::Receiver<bool>>) {
    if let Some(rx) = kicked
        && rx.wait_for(|close| *close).await.is_ok()
    {
        return;
    }
    std::future::pending().await
}

/// Runs one command from an authenticated viewer.
fn handle_viewer_command(
    state: &AppState,
    val: serde_json::Value,
    flow: &FlowControl,
    settings: &StreamSettings,
    geometry: ScreenGeometry,
    clipboard: Option<&ClipboardSync>,
    input: &crate::playout::Player<(serde_json::Value, ScreenGeometry)>,
) {
    let msg_type = val.get("type").and_then(|v| v.as_str()).unwrap_or("");
    match msg_type {
        "ack" | "frame_ack" => flow.ack(),
        "keyframe" => settings.keyframe.store(true, Ordering::Release),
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
            let flag = |name: &str| val.get(name).and_then(|v| v.as_bool());
            settings.update(QualityUpdate {
                quality,
                scale,
                cursor: flag("cursor"),
                patches: flag("patches"),
                stretch: flag("stretch"),
                adaptive: flag("adaptive"),
                // Codecs the viewer decodes, besides JPEG
                video: val.get("video").and_then(|v| v.as_array()).map(|codecs| {
                    codecs.iter().any(|c| c.as_str() == Some(crate::video::CODEC_H264))
                }),
            });
        }
        // Mouse and keyboard go to the session's input thread, moves with the timing
        // they were made with (see playout.rs)
        "mouse_move" => {
            let t = val.get("t").and_then(|v| v.as_f64()).filter(|t| t.is_finite());
            input.send(crate::playout::Job::Move { job: (val, geometry), t });
        }
        _ => input.send(crate::playout::Job::Other((val, geometry))),
    }
}

/// Applies a mouse or keyboard message of the viewer (on the session's input thread).
fn apply_input(state: &AppState, val: &serde_json::Value, geometry: ScreenGeometry) {
    if !state.config.read().unwrap().allow_mouse_keyboard {
        return;
    }
    let msg_type = val.get("type").and_then(|v| v.as_str()).unwrap_or("");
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
            let px_x = val.get("px_x").and_then(|v| v.as_f64());
            let px_y = val.get("px_y").and_then(|v| v.as_f64());
            if px_x.is_some() || px_y.is_some() {
                input.mouse_wheel_pixels(px_x.unwrap_or(0.0), px_y.unwrap_or(0.0));
            } else {
                let delta_y = val.get("delta_y").and_then(|v| v.as_i64()).unwrap_or(0);
                input.mouse_wheel(delta_y);
            }
        }
        "key_down" => input.key_down(str_field("code"), str_field("key")),
        "key_up" => input.key_up(str_field("code"), str_field("key")),
        "text_input" => input.text_input(str_field("text")),
        "special_key" => input.special_key(str_field("key")),
        // The viewer lost the focus: releases it could not see would never come
        "release_keys" => input.release_all(),
        _ => {}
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
                Content::Files(paths) => crate::transfer::describe_files(&paths)?,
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

/// GNOME's event sounds off while at least one session needs it, then back to what the
/// user had, also when the streamer is aborted.
#[cfg(target_os = "linux")]
struct QuietSounds;

/// Sessions keeping the sounds off, and whether they were on before.
#[cfg(target_os = "linux")]
static QUIET_SOUNDS: Mutex<(usize, bool)> = Mutex::new((0, false));

#[cfg(target_os = "linux")]
impl QuietSounds {
    fn gsettings(args: &[&str]) -> Option<String> {
        let mut cmd = std::process::Command::new("gsettings");
        crate::screencast::use_host_environment(&mut cmd);
        let out = cmd.arg(args[0]).args(["org.gnome.desktop.sound", "event-sounds"]).args(&args[1..]).output().ok()?;
        Some(String::from_utf8_lossy(&out.stdout).trim().to_string())
    }

    fn new() -> Self {
        let mut quiet = QUIET_SOUNDS.lock().unwrap();
        if quiet.0 == 0 {
            quiet.1 = Self::gsettings(&["get"]).as_deref() == Some("true");
            if quiet.1 {
                Self::gsettings(&["set", "false"]);
            }
        }
        quiet.0 += 1;
        Self
    }
}

#[cfg(target_os = "linux")]
impl Drop for QuietSounds {
    fn drop(&mut self) {
        let mut quiet = QUIET_SOUNDS.lock().unwrap();
        quiet.0 -= 1;
        if quiet.0 == 0 && quiet.1 {
            Self::gsettings(&["set", "true"]);
        }
    }
}

/// Resolves when the session asks the streamer to stop.
async fn stopped(stop_rx: &mut watch::Receiver<bool>) {
    let _ = stop_rx.wait_for(|stop| *stop).await;
}

/// True while Windows shows a desktop this process can neither see nor
/// control (UAC prompt, lock screen).
#[cfg(windows)]
fn protected_desktop_active() -> bool {
    crate::securedesk::protected_desktop_active()
}

/// True while the viewer cannot see the screen: a protected desktop is shown
/// and the system service's agent is not there to capture it.
fn protected_desktop_hidden(state: &AppState) -> bool {
    #[cfg(windows)]
    {
        protected_desktop_active() && !state.input.system_agent_available()
    }
    #[cfg(not(windows))]
    {
        let _ = state;
        false
    }
}

/// Sends `host_status` every `HEARTBEAT_INTERVAL` until the session stops.
async fn send_heartbeats(
    state: Arc<AppState>,
    out_tx: mpsc::Sender<Outgoing>,
    mut stop_rx: watch::Receiver<bool>,
    input_blocked: Arc<AtomicBool>,
) {
    let mut tick = tokio::time::interval(HEARTBEAT_INTERVAL);
    loop {
        tokio::select! {
            _ = stopped(&mut stop_rx) => break,
            _ = tick.tick() => {
                let check = state.clone();
                let hidden = tokio::task::spawn_blocking(move || protected_desktop_hidden(&check)).await.unwrap_or(false);
                let status = serde_json::json!({
                    "type": "host_status",
                    "protected_desktop": hidden,
                    "input_blocked": input_blocked.load(Ordering::Acquire),
                });
                if out_tx.send(Outgoing::Json(status.to_string())).await.is_err() {
                    break;
                }
            }
        }
    }
}

/// A capture of the fallback streaming loop under way, with what its frame is encoded as.
struct Capturing {
    task: tokio::task::JoinHandle<(FrameSource, Result<Option<RawFrame>, EncodeError>)>,
    sharp: Picture,
    light: Option<Picture>,
    stretch: bool,
    video: bool,
    want_key: bool,
}

async fn run_streamer(
    state: Arc<AppState>,
    out_tx: mpsc::Sender<Outgoing>,
    settings: Arc<StreamSettings>,
    flow: Arc<FlowControl>,
    mut stop_rx: watch::Receiver<bool>,
    geometry: ScreenGeometry,
    connector: Option<String>,
) {
    println!("🎬 [NovaDesk Stream] Avvio dello streaming ({}x{} in {},{})", geometry.width, geometry.height, geometry.x, geometry.y);

    let mut source = Some(FrameSource::default());

    #[cfg(not(target_os = "linux"))]
    let _ = connector;
    // GNOME on Wayland: frames come raw from PipeWire, with the pointer drawn in and
    // only when the screen changed, and go through the same loop as everywhere else
    // (changed areas, parallel JPEG, video). Until 1.0.13 they went whole through a
    // gst-launch JPEG encoder: ~170 KB and ~40 ms of CPU for any change at 2160x1440.
    #[cfg(target_os = "linux")]
    let mut screencast: Option<(crate::screencast::MutterScreenCastStream, String)> = None;
    #[cfg(target_os = "linux")]
    if is_wayland() {
        match crate::screencast::MutterScreenCastStream::start(connector).await {
            Ok(stream) => {
                println!("✨ [NovaDesk Stream] Flusso PipeWire Wayland nativo ATTIVO (cursore incorporato, frame solo su cambiamento)");
                let input_session = stream.input_session();
                let stream_path = input_session.stream_path().unwrap_or_default().to_string();
                state.input.set_linked_session(input_session);
                let screen_info = serde_json::json!({ "type": "screen_info", "width": stream.width, "height": stream.height });
                let _ = out_tx.send(Outgoing::Json(screen_info.to_string())).await;
                if let Some(src) = source.as_mut() {
                    src.pipewire = stream.raw_frames();
                }
                screencast = Some((stream, stream_path));
            }
            Err(e) => {
                eprintln!("ℹ️ [NovaDesk Stream] Mutter ScreenCast non disponibile ({}), fallback a standard capture", e);
            }
        }
    }

    // Without a screen cast, GNOME on Wayland is captured by its screenshot service, which
    // plays a sound every time. Not on X11 (x11capture.rs): the setting is the user's, and
    // it would stay off if the app were killed during a session
    #[cfg(target_os = "linux")]
    let _quiet = match screencast {
        None if is_wayland() => tokio::task::spawn_blocking(QuietSounds::new).await.ok(),
        _ => None,
    };

    // The viewer sends its profile right after the login: the first picture waits for
    // it a little instead of going out at the default profile and again at its own
    let configure_by = Instant::now() + FIRST_PROFILE_WAIT;
    while settings.version() == 0 && Instant::now() < configure_by {
        tokio::select! {
            _ = stopped(&mut stop_rx) => break,
            _ = tokio::time::sleep(Duration::from_millis(5)) => {}
        }
    }

    #[cfg(windows)]
    let _timer = FineTimerResolution::new();

    let mut seen_version = settings.version();
    let mut seen_sharp = flow.tuned(settings.get());
    let mut lost_frame = false;
    let mut last_capture = Instant::now() - MIN_CAPTURE_INTERVAL;
    let mut last_sent = Instant::now();
    // Area of the viewer's picture sent lighter than its profile (slow link), and when
    // the screen last moved a lot: once it is calm that area is sent again, sharp
    let mut left_light: Option<Rect> = None;
    let mut last_busy = Instant::now();
    // Frames being encoded, in capture order. JPEG encoding is the slowest step
    // (20-35 ms per 1080p frame on one core), so several frames encode in parallel.
    // Each with whether its acknowledge time measures the link.
    let mut encoding: FuturesOrdered<EncodeTask> = FuturesOrdered::new();
    let max_encoders = std::thread::available_parallelism().map_or(1, |n| (n.get() / 2).clamp(1, 3));
    // Viewers that decode H.264 get a video stream: one encoder, one frame at a time
    // in capture order (each frame depends on the one before), on its own thread
    // while the next frame is captured
    let video_worker = VideoWorker::start(video_bitrate(settings.get(), 0));
    let mut video_failures = 0;
    // The capture under way. It runs beside the loop: frames that finish encoding
    // meanwhile go out at once instead of waiting for it (and for the pause between
    // two captures), up to 16 ms + a capture later than they could.
    let mut capturing: Option<Capturing> = None;

    loop {
        let pending = encoding.len();
        // Until Cisco's library is there, viewers that asked for video get JPEG pictures
        let video = settings.video() && crate::video::available();
        flow.set_video(video);
        let encoders = if video { 2 } else { max_encoders };
        tokio::select! {
            biased;
            _ = stopped(&mut stop_rx) => break,
            Some(encoded) = encoding.next() => match encoded {
                // Nothing visible changed (the capture reported a change that is not in the pixels)
                Ok((Ok((Encoded::Unchanged, _)), _)) => {}
                Ok((Ok((encoded, light_area)), measured)) => {
                    if let Some(area) = light_area {
                        left_light = Some(left_light.map_or(area, |l: Rect| l.union(area)));
                    }
                    let out = match encoded {
                        Encoded::Patches(bytes) => Outgoing::Patch(bytes),
                        Encoded::Stretched(bytes) => Outgoing::Stretched(bytes),
                        Encoded::Video(bytes) => {
                            video_failures = 0;
                            Outgoing::Video(bytes)
                        }
                        Encoded::Full(bytes) => {
                            // The whole picture, sharp
                            left_light = None;
                            Outgoing::Frame(bytes)
                        }
                        Encoded::Unchanged => unreachable!(),
                    };
                    // Counted before sending: the ack may come back before send() returns
                    flow.sent(measured);
                    if out_tx.send(out).await.is_err() {
                        break;
                    }
                    last_sent = Instant::now();
                }
                Ok((Err(e), _)) => {
                    let e: EncodeError = e;
                    if video {
                        video_failed(&mut video_failures, &settings, &e.to_string());
                    } else {
                        eprintln!("⚠️ [NovaDesk Stream] Errore codifica frame: {}", e);
                    }
                    // The viewer misses this frame: the next one cannot be a difference from it
                    lost_frame = true;
                }
                Err(e) => {
                    eprintln!("⚠️ [NovaDesk Stream] Task error: {}", e);
                    break;
                }
            },
            captured = async { (&mut capturing.as_mut().unwrap().task).await }, if capturing.is_some() => {
                let Capturing { sharp, light, stretch, video, want_key, .. } = capturing.take().unwrap();
                let captured = captured.map(|(src, result)| {
                    source = Some(src);
                    result
                });
                match captured {
                    Ok(Ok(frame)) => {
                        // Asked of the screen as it is now: waiting for a slow link to take
                        // the last frame says nothing about what happened meanwhile
                        let busy = frame.as_ref().is_some_and(|f| f.moves_a_lot());
                        if busy {
                            last_busy = Instant::now();
                        }
                        // Screen unchanged since the last frame: nothing to send
                        if let Some(frame) = frame {
                            if video {
                                let step = if settings.adaptive() { flow.step() } else { flow.step().min(MANUAL_STEPS) };
                                let bitrate = video_bitrate(sharp, step);
                                encoding.push_back(video_worker.encode(move |encoder| {
                                    encoder.set_bitrate(bitrate);
                                    if want_key {
                                        encoder.request_keyframe();
                                    }
                                    let encoded = frame.encode_video(sharp.1, encoder);
                                    // Key frames are heavy by design, like whole JPEG pictures:
                                    // measured, one would step down the link for nothing
                                    let key = matches!(&encoded, Ok((Encoded::Video(bytes), _)) if is_key_frame(bytes));
                                    (encoded, !key)
                                }));
                            } else {
                                // Whole pictures sent on purpose are heavy by design: they do not measure the link
                                let measured = !stretch || frame.changed.is_some();
                                encoding.push_back(blocking_task(move || (frame.encode(sharp, light), measured)));
                            }
                        } else if want_key {
                            // Nothing captured this time: still owed
                            settings.keyframe.store(true, Ordering::Release);
                        }
                        if let Some(area) = left_light.filter(|_| !busy && encoding.is_empty() && last_busy.elapsed() >= REFINE_AFTER)
                            && let Some(frame) = source.as_ref().and_then(|src| src.previous.clone())
                        {
                            // Calm again: what went lighter, sharp, from the frame the viewer has
                            left_light = None;
                            encoding.push_back(blocking_task(move || (frame.encode_area(sharp, area), false)));
                        }
                    }
                    Ok(Err(e)) => {
                        eprintln!("⚠️ [NovaDesk Stream] Errore cattura frame: {}", e);
                        // The next capture in 200 ms
                        last_capture = Instant::now() + Duration::from_millis(200) - MIN_CAPTURE_INTERVAL;
                    }
                    Err(e) => {
                        eprintln!("⚠️ [NovaDesk Stream] Task error: {}", e);
                        break;
                    }
                }
            }
            // Frames still encoding count against the viewer's in-flight budget
            _ = async {
                flow.wait_slot(pending.saturating_sub(1)).await;
                tokio::time::sleep_until((last_capture + MIN_CAPTURE_INTERVAL).into()).await;
            }, if pending < encoders && capturing.is_none() => {
                last_capture = Instant::now();

                let mut src = source.take().unwrap_or_default();
                let version = settings.version();
                // Viewers that stretch keep their profile's picture and get only large
                // changes lighter; for the others the link lowers the whole picture
                let stretch = settings.stretch();
                // Video keeps the profile's picture: the link lowers its bitrate instead
                let (sharp, light) = if video {
                    (settings.get(), None)
                } else if stretch {
                    (settings.get(), flow.light(settings.get(), settings.adaptive()))
                } else {
                    (flow.tuned(settings.get()), None)
                };
                let lost = std::mem::take(&mut lost_frame);
                // The viewer cannot decode what comes next without a key frame
                let want_key = video && (settings.take_keyframe() || lost);
                if want_key {
                    src.whole_frame();
                }
                if version != seen_version || sharp != seen_sharp || lost {
                    // New quality or size: a whole frame, even if the screen did not change
                    seen_version = version;
                    seen_sharp = sharp;
                    src.whole_frame();
                    left_light = None;
                }
                // A video frame is encoded whole: no need to find what changed
                src.patches = settings.patches() && !video;
                if last_sent.elapsed() >= IDLE_REFRESH {
                    src.refresh();
                    // Once per period, also while capture keeps failing
                    last_sent = Instant::now();
                }
                let show_cursor = settings.cursor();
                let input_state = state.clone();

                // The capture state (DXGI duplication on Windows) travels with the task
                let task = tokio::task::spawn_blocking(move || {
                    // Hidden for the viewer, but shown once someone over there moves it
                    let visible = |pos: (i32, i32)| show_cursor || input_state.input.moved_on_host(pos);
                    // Read when the frame is taken (DXGI waits for the next one)
                    let cursor = || input_state.input.cursor_position().filter(|&pos| visible(pos));
                    let result = src.capture(geometry, &cursor, &visible);
                    (src, result)
                });
                capturing = Some(Capturing { task, sharp, light, stretch, video, want_key });
            }
        }
    }

    #[cfg(target_os = "linux")]
    if let Some((mut stream, stream_path)) = screencast {
        state.input.clear_linked_session(&stream_path);
        stream.stop().await;
    }

    println!("🛑 [NovaDesk Stream] Sessione video terminata.");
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

/// Fast non-cryptographic hash used to skip unchanged frames. Four independent lanes:
/// one chain of multiplications took 2.6 ms per 2160x1440 frame, this 1.1 ms (it runs
/// up to 60 times a second on a still screen).
fn frame_hash(data: &[u8]) -> u64 {
    const K: u64 = 0x0000_0100_0000_01b3;
    let mut h = [0xcbf2_9ce4_8422_2325u64, 0x9e37_79b9_7f4a_7c15, 0xc2b2_ae3d_27d4_eb4f, 0x1656_67b1_9e37_79f9];
    let (chunks, remainder) = data.as_chunks::<32>();
    for c in chunks {
        for (i, lane) in h.iter_mut().enumerate() {
            let v = u64::from_le_bytes(c[i * 8..i * 8 + 8].try_into().unwrap());
            *lane = (*lane ^ v).wrapping_mul(K).rotate_left(29);
        }
    }
    let mut out = h[0] ^ h[1].rotate_left(16) ^ h[2].rotate_left(32) ^ h[3].rotate_left(48);
    for &b in remainder {
        out = (out ^ b as u64).wrapping_mul(K);
    }
    out | 1
}

#[derive(Clone, Copy)]
enum PixelOrder {
    Rgba,
    #[cfg_attr(not(any(windows, target_os = "linux")), allow(dead_code))]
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

/// Pixels, width and height of the picture, and the scale actually used.
/// Pixels of the frame to encode: the captured buffer itself when nothing changes it
/// (full size, no pointer drawn), a copy only when scaled or drawn on.
type Composed<'a> = (std::borrow::Cow<'a, [u8]>, u32, u32, f32);
/// Pointer position in captured pixels and the sprite magnification.
type Pointer = (i32, i32, f32);

/// Size of a `width` x `height` capture sent at `scale`, and the scale actually used.
fn scaled_size(width: u32, height: u32, scale: f32) -> (u32, u32, f32) {
    if scale > 0.05 && scale < 0.98 {
        (((width as f32 * scale).round() as u32).max(1), ((height as f32 * scale).round() as u32).max(1), scale)
    } else {
        (width, height, 1.0)
    }
}

/// Downscales a captured frame and draws the cursor: the picture the viewer shows,
/// with its size and the scale actually used.
fn compose(
    data: &[u8],
    width: u32,
    height: u32,
    cursor: Option<(i32, i32, f32)>,
    scale: f32,
) -> Result<Composed<'_>, Box<dyn std::error::Error + Send + Sync>> {
    use std::borrow::Cow;
    use fast_image_resize::{images::{Image, ImageRef}, FilterType, PixelType, ResizeAlg, ResizeOptions, Resizer};

    let (target_w, target_h, scale) = scaled_size(width, height, scale);
    let (out_w, out_h, mut out) = if scale < 1.0 {
        // SIMD and multithreaded: image::imageops::resize took tens of ms per frame
        let src = ImageRef::new(width, height, data, PixelType::U8x4)?;
        let mut dst = Image::new(target_w, target_h, PixelType::U8x4);
        let options = ResizeOptions::new()
            .resize_alg(ResizeAlg::Convolution(FilterType::Bilinear))
            .use_alpha(false);
        Resizer::new().resize(&src, &mut dst, &options)?;
        (target_w, target_h, Cow::Owned(dst.into_vec()))
    } else {
        // Copied below only if the pointer has to be drawn on it (8 MB per 1080p frame)
        (width, height, Cow::Borrowed(data))
    };

    // Drawn after scaling so the pointer stays sharp and keeps its on-screen size
    if let Some((px, py, dpi)) = cursor {
        let x = (px as f32 * scale) as i32;
        let y = (py as f32 * scale) as i32;
        draw_cursor(out.to_mut(), out_w, out_h, x, y, (dpi.round() as u32).max(1));
    }

    Ok((out, out_w, out_h, scale))
}

/// A rectangle of pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Rect {
    x: u32,
    y: u32,
    w: u32,
    h: u32,
}

impl Rect {
    /// Smallest rectangle holding both.
    fn union(self, other: Rect) -> Rect {
        let (x, y) = (self.x.min(other.x), self.y.min(other.y));
        let (x1, y1) = ((self.x + self.w).max(other.x + other.w), (self.y + self.h).max(other.y + other.h));
        Rect { x, y, w: x1 - x, h: y1 - y }
    }
}

/// Side of the squares two frames are compared by.
const DIFF_TILE: u32 = 64;
/// More separate areas than this are sent as the rectangle that holds them all.
const MAX_PATCHES: usize = 12;
/// Changed areas covering more than this share of the picture go as a whole frame.
const MAX_PATCH_SHARE: f32 = 0.6;
/// Patches start and end on multiples of this (the JPEG block of 4:2:0 images), so
/// their blocks fall where those of a whole frame would.
const PATCH_ALIGN: u32 = 16;

/// Areas where two frames of the same size differ (4 bytes per pixel), as rectangles
/// of whole `DIFF_TILE` squares. Empty: the frames are identical.
fn changed_areas(old: &[u8], new: &[u8], width: u32, height: u32) -> Vec<Rect> {
    let stride = width as usize * 4;
    if stride == 0 || old.len() != new.len() || new.len() < stride * height as usize {
        return vec![Rect { x: 0, y: 0, w: width, h: height }];
    }
    let cols = width.div_ceil(DIFF_TILE) as usize;
    let tile_bytes = DIFF_TILE as usize * 4;
    let mut rects: Vec<Rect> = Vec::new();
    let mut dirty = vec![false; cols];
    for band_y in (0..height).step_by(DIFF_TILE as usize) {
        let band_h = DIFF_TILE.min(height - band_y);
        dirty.fill(false);
        for y in band_y..band_y + band_h {
            let at = y as usize * stride;
            let (a, b) = (&old[at..at + stride], &new[at..at + stride]);
            // Most rows are equal: one comparison settles them
            if a == b {
                continue;
            }
            for (col, flag) in dirty.iter_mut().enumerate() {
                let from = col * tile_bytes;
                let to = (from + tile_bytes).min(stride);
                if !*flag && a[from..to] != b[from..to] {
                    *flag = true;
                }
            }
        }
        // Runs of changed squares in this band, joined to the same run of the band above
        let mut col = 0;
        while col < cols {
            if !dirty[col] {
                col += 1;
                continue;
            }
            let start = col;
            while col < cols && dirty[col] {
                col += 1;
            }
            let x = start as u32 * DIFF_TILE;
            let w = (col as u32 * DIFF_TILE).min(width) - x;
            match rects.iter_mut().find(|r| r.x == x && r.w == w && r.y + r.h == band_y) {
                Some(above) => above.h += band_h,
                None => rects.push(Rect { x, y: band_y, w, h: band_h }),
            }
        }
    }
    if rects.len() > MAX_PATCHES {
        let x0 = rects.iter().map(|r| r.x).min().unwrap_or(0);
        let y0 = rects.iter().map(|r| r.y).min().unwrap_or(0);
        let x1 = rects.iter().map(|r| r.x + r.w).max().unwrap_or(width);
        let y1 = rects.iter().map(|r| r.y + r.h).max().unwrap_or(height);
        return vec![Rect { x: x0, y: y0, w: x1 - x0, h: y1 - y0 }];
    }
    rects
}

/// The area of the scaled picture that the pixels `r` of the captured one reach:
/// a little more than their share (the resize blends neighbours), on `PATCH_ALIGN`.
fn scaled_area(r: Rect, sx: f32, sy: f32, out_w: u32, out_h: u32) -> Option<Rect> {
    let floor = |v: f32| ((v.floor() as i64 - 2).max(0) as u32) / PATCH_ALIGN * PATCH_ALIGN;
    let ceil = |v: f32, max: u32| ((v.ceil() as i64 + 2).max(0) as u32).div_ceil(PATCH_ALIGN).saturating_mul(PATCH_ALIGN).min(max);
    let (x0, y0) = (floor(r.x as f32 * sx), floor(r.y as f32 * sy));
    let (x1, y1) = (ceil((r.x + r.w) as f32 * sx, out_w), ceil((r.y + r.h) as f32 * sy, out_h));
    (x1 > x0 && y1 > y0).then(|| Rect { x: x0, y: y0, w: x1 - x0, h: y1 - y0 })
}

/// Where `draw_cursor` paints the pointer at (`x`, `y`) of the scaled picture.
fn cursor_area(x: i32, y: i32, factor: u32, out_w: u32, out_h: u32) -> Option<Rect> {
    let f = factor.max(1) as i32;
    let (w, h) = (CURSOR_SPRITE[0].len() as i32 * f, CURSOR_SPRITE.len() as i32 * f);
    let (x0, y0) = (x.clamp(0, out_w as i32), y.clamp(0, out_h as i32));
    let (x1, y1) = ((x + w).clamp(0, out_w as i32), (y + h).clamp(0, out_h as i32));
    let r = Rect { x: x0 as u32, y: y0 as u32, w: (x1 - x0) as u32, h: (y1 - y0) as u32 };
    // Already in scaled pixels: only the alignment is added
    scaled_area(r, 1.0, 1.0, out_w, out_h)
}

/// `KIND_PATCH` payload: number of patches (u8), then for each one x and y in the
/// viewer's picture (u16 LE), the length of its JPEG (u32 LE) and the JPEG.
fn pack_patches(patches: &[(Rect, Vec<u8>)]) -> Vec<u8> {
    let mut out = Vec::with_capacity(1 + patches.iter().map(|(_, jpeg)| 8 + jpeg.len()).sum::<usize>());
    out.push(patches.len() as u8);
    for (r, jpeg) in patches {
        out.extend_from_slice(&(r.x as u16).to_le_bytes());
        out.extend_from_slice(&(r.y as u16).to_le_bytes());
        out.extend_from_slice(&(jpeg.len() as u32).to_le_bytes());
        out.extend_from_slice(jpeg);
    }
    out
}

/// `KIND_STRETCH` payload: like `pack_patches`, but each JPEG is smaller than the area
/// it covers. Number of patches (u8), then for each one x, y, width and height of that
/// area in the viewer's picture (u16 LE), the length of its JPEG (u32 LE) and the JPEG.
fn pack_stretched(patches: &[(Rect, Vec<u8>)]) -> Vec<u8> {
    let mut out = Vec::with_capacity(1 + patches.iter().map(|(_, jpeg)| 12 + jpeg.len()).sum::<usize>());
    out.push(patches.len() as u8);
    for (r, jpeg) in patches {
        for v in [r.x, r.y, r.w, r.h] {
            out.extend_from_slice(&(v as u16).to_le_bytes());
        }
        out.extend_from_slice(&(jpeg.len() as u32).to_le_bytes());
        out.extend_from_slice(jpeg);
    }
    out
}

/// The pixels of `r` cut out of a picture `out_w` wide (4 bytes per pixel).
fn crop(out: &[u8], out_w: u32, r: Rect) -> Vec<u8> {
    let stride = out_w as usize * 4;
    let mut crop = Vec::with_capacity(r.w as usize * r.h as usize * 4);
    for y in r.y..r.y + r.h {
        let at = y as usize * stride + r.x as usize * 4;
        crop.extend_from_slice(&out[at..at + r.w as usize * 4]);
    }
    crop
}

/// What goes to the viewer for one captured frame.
enum Encoded {
    /// JPEG of the whole picture.
    Full(Vec<u8>),
    /// `pack_patches` of the areas that changed since the previous frame.
    Patches(Vec<u8>),
    /// `pack_stretched` of the areas that changed, sent lighter than the viewer's picture.
    Stretched(Vec<u8>),
    /// One H.264 access unit (`video::VideoFrame::pack`).
    Video(Vec<u8>),
    /// Nothing the viewer would see changed.
    Unchanged,
}

type EncodeError = Box<dyn std::error::Error + Send + Sync>;

/// A captured screen image waiting to be encoded.
#[derive(Clone)]
struct RawFrame {
    data: Arc<Vec<u8>>,
    width: u32,
    height: u32,
    order: PixelOrder,
    cursor: Option<(i32, i32, f32)>,
    /// Areas that differ from the frame captured before, which the viewer has
    /// (`None`: it gets the whole picture), and where the pointer was drawn on that one.
    changed: Option<(Vec<Rect>, Option<Pointer>)>,
}

impl RawFrame {
    /// What the viewer needs to show this frame at `sharp`, its profile. `light`: the
    /// link is slow and the viewer can stretch, so large changes are sent like that
    /// instead. Also returns the area of the viewer's picture left lighter than `sharp`.
    fn encode(&self, sharp: Picture, light: Option<Picture>) -> Result<(Encoded, Option<Rect>), EncodeError> {
        let (quality, scale) = sharp;
        if let Some(light) = light.filter(|_| self.changed.is_some() && self.moves_a_lot()) {
            return self.encode_light(sharp, light);
        }
        let (out, out_w, out_h, scale) = compose(&self.data, self.width, self.height, self.cursor, scale)?;
        let Some(areas) = self.changed_in(out_w, out_h, scale) else {
            return Ok((Encoded::Full(encode_jpeg(&out, out_w, out_h, quality, self.order)?), None));
        };
        if areas.is_empty() {
            return Ok((Encoded::Unchanged, None));
        }
        let covered: u64 = areas.iter().map(|r| r.w as u64 * r.h as u64).sum();
        if areas.len() > u8::MAX as usize || covered as f32 > MAX_PATCH_SHARE * (out_w as f32 * out_h as f32) {
            return Ok((Encoded::Full(encode_jpeg(&out, out_w, out_h, quality, self.order)?), None));
        }
        let mut patches = Vec::with_capacity(areas.len());
        for r in areas {
            patches.push((r, encode_jpeg(&crop(&out, out_w, r), r.w, r.h, quality, self.order)?));
        }
        Ok((Encoded::Patches(pack_patches(&patches)), None))
    }

    /// The picture at `scale` as the next frame of the viewer's video stream.
    fn encode_video(&self, scale: f32, encoder: &mut crate::video::VideoEncoder) -> Result<(Encoded, Option<Rect>), EncodeError> {
        let scale = crate::video::fit_scale(self.width, self.height, scale);
        let (out, out_w, out_h, _) = compose(&self.data, self.width, self.height, self.cursor, scale)?;
        let pixels = match self.order {
            PixelOrder::Rgba => crate::video::Pixels::Rgba,
            PixelOrder::Bgra => crate::video::Pixels::Bgra,
        };
        let frame = encoder.encode(&out, out_w, out_h, pixels)?;
        Ok((Encoded::Video(frame.pack()), None))
    }

    /// More of the screen changed than a slow link carries sharp (or all of it is sent).
    fn moves_a_lot(&self) -> bool {
        let Some((changed, _)) = &self.changed else { return true };
        let moved: u64 = changed.iter().map(|r| r.w as u64 * r.h as u64).sum();
        moved as f32 > LIGHT_SHARE * (self.width as f32 * self.height as f32)
    }

    /// Where a picture of this frame `out_w` x `out_h` large (`scale`, from `compose`) differs from the one of
    /// the frame before, pointer included. `None`: the viewer gets the whole picture.
    fn changed_in(&self, out_w: u32, out_h: u32, scale: f32) -> Option<Vec<Rect>> {
        let (changed, old_cursor) = self.changed.as_ref()?;
        let (sx, sy) = (out_w as f32 / self.width.max(1) as f32, out_h as f32 / self.height.max(1) as f32);
        let mut areas: Vec<Rect> = changed.iter().filter_map(|&r| scaled_area(r, sx, sy, out_w, out_h)).collect();
        if self.cursor != *old_cursor {
            // The pointer is painted on the scaled picture: where it was and where it is now
            for (px, py, dpi) in [*old_cursor, self.cursor].into_iter().flatten() {
                let (x, y) = ((px as f32 * scale) as i32, (py as f32 * scale) as i32);
                areas.extend(cursor_area(x, y, (dpi.round() as u32).max(1), out_w, out_h));
            }
        }
        Some(areas)
    }

    /// The changed areas from a smaller, more compressed picture, each with the area
    /// of the viewer's (`sharp`) picture it is stretched over.
    fn encode_light(&self, sharp: Picture, (quality, scale): Picture) -> Result<(Encoded, Option<Rect>), EncodeError> {
        let (full_w, full_h, _) = scaled_size(self.width, self.height, sharp.1);
        let (out, out_w, out_h, scale) = compose(&self.data, self.width, self.height, self.cursor, scale)?;
        let mut areas = self.changed_in(out_w, out_h, scale).unwrap_or_default();
        let covered: u64 = areas.iter().map(|r| r.w as u64 * r.h as u64).sum();
        if areas.is_empty() || areas.len() > u8::MAX as usize || covered as f32 > MAX_PATCH_SHARE * (out_w as f32 * out_h as f32) {
            areas = vec![Rect { x: 0, y: 0, w: out_w, h: out_h }];
        }
        let (fx, fy) = (full_w as f32 / out_w as f32, full_h as f32 / out_h as f32);
        let mut patches = Vec::with_capacity(areas.len());
        let mut left_light: Option<Rect> = None;
        for r in areas {
            let (x0, y0) = ((r.x as f32 * fx).floor() as u32, (r.y as f32 * fy).floor() as u32);
            let x1 = (((r.x + r.w) as f32 * fx).ceil() as u32).min(full_w);
            let y1 = (((r.y + r.h) as f32 * fy).ceil() as u32).min(full_h);
            if x1 <= x0 || y1 <= y0 {
                continue;
            }
            let over = Rect { x: x0, y: y0, w: x1 - x0, h: y1 - y0 };
            left_light = Some(left_light.map_or(over, |l| l.union(over)));
            patches.push((over, encode_jpeg(&crop(&out, out_w, r), r.w, r.h, quality, self.order)?));
        }
        if patches.is_empty() {
            return Ok((Encoded::Unchanged, None));
        }
        Ok((Encoded::Stretched(pack_stretched(&patches)), left_light))
    }

    /// `area` of the viewer's picture again, as sharp as its profile asks: what
    /// `encode_light` left lighter, once the screen is calm.
    fn encode_area(&self, (quality, scale): Picture, area: Rect) -> Result<(Encoded, Option<Rect>), EncodeError> {
        let (out, out_w, out_h, _) = compose(&self.data, self.width, self.height, self.cursor, scale)?;
        let Some(r) = scaled_area(area, 1.0, 1.0, out_w, out_h) else {
            return Ok((Encoded::Unchanged, None));
        };
        if (r.w as u64 * r.h as u64) as f32 > MAX_PATCH_SHARE * (out_w as f32 * out_h as f32) {
            return Ok((Encoded::Full(encode_jpeg(&out, out_w, out_h, quality, self.order)?), None));
        }
        let jpeg = encode_jpeg(&crop(&out, out_w, r), r.w, r.h, quality, self.order)?;
        Ok((Encoded::Patches(pack_patches(&[(r, jpeg)])), None))
    }
}

/// Captures the monitor with xcap (GDI on Windows).
/// Returns `None` if neither the image nor the pointer changed since `last_hash`.
fn capture_xcap(
    geometry: ScreenGeometry,
    cursor: Option<(i32, i32)>,
    last_hash: u64,
) -> Result<Option<(RawFrame, u64)>, Box<dyn std::error::Error + Send + Sync>> {
    let monitor = monitor_at(geometry.x, geometry.y).ok_or("No monitor available")?;
    let img = monitor.capture_image()?;
    let cursor = cursor_in_frame(cursor, geometry, img.width(), img.height());

    let pointer = cursor.map_or(u64::MAX, |(x, y, _)| ((x as u32 as u64) << 32) | y as u32 as u64);
    let hash = (frame_hash(img.as_raw()) ^ pointer).wrapping_mul(0x0000_0100_0000_01b3) | 1;
    if hash == last_hash {
        return Ok(None);
    }

    let (width, height) = img.dimensions();
    let frame = RawFrame { data: Arc::new(img.into_raw()), width, height, order: PixelOrder::Rgba, cursor, changed: None };
    Ok(Some((frame, hash)))
}

/// Capture state carried across the frames of the fallback streaming loop.
#[derive(Default)]
struct FrameSource {
    /// Identifies the last frame captured; 0 forces the next one out.
    last_hash: u64,
    /// The viewer draws changed areas: frames carry their difference from `previous`.
    patches: bool,
    /// The frame captured before this one, which the viewer has (or is about to get).
    previous: Option<RawFrame>,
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
    /// Connection to the system service's agent, for protected desktops.
    #[cfg(windows)]
    agent: Option<crate::agent::AgentLink>,
    /// X11 capture through shared memory; xcap when it cannot start.
    #[cfg(target_os = "linux")]
    x11: Option<crate::x11capture::X11Capture>,
    #[cfg(target_os = "linux")]
    x11_unavailable: bool,
    /// Frames of the GNOME Wayland screen cast (PipeWire), when there is one.
    #[cfg(target_os = "linux")]
    pipewire: Option<Arc<crate::pwcapture::FrameSlot>>,
    /// Its last frame: Mutter sends none while the screen is still, but a whole
    /// picture may be due anyway (new profile, key frame).
    #[cfg(target_os = "linux")]
    pipewire_last: Option<RawFrame>,
}

impl FrameSource {
    /// Makes the next capture send the screen even if it did not change.
    fn refresh(&mut self) {
        self.last_hash = 0;
        // Viewers that draw changed areas get what differs from the picture they have
        // (on a still screen nothing: a whole picture every few seconds is a lot for a slow link)
        if !self.patches {
            self.previous = None;
        }
        // A new duplication starts with a full image: also recovers one that stopped delivering
        #[cfg(windows)]
        {
            self.dxgi = None;
        }
    }

    /// Makes the next capture send the whole picture, even if the screen did not change.
    fn whole_frame(&mut self) {
        self.last_hash = 0;
        self.previous = None;
    }

    /// Next frame to encode, or `None` if the screen did not change. For viewers
    /// that draw changed areas, the frame says where it differs from the one before.
    fn capture(
        &mut self,
        geometry: ScreenGeometry,
        cursor: &dyn Fn() -> Option<(i32, i32)>,
        show_cursor: &dyn Fn((i32, i32)) -> bool,
    ) -> Result<Option<RawFrame>, Box<dyn std::error::Error + Send + Sync>> {
        let Some(mut frame) = self.capture_whole(geometry, cursor, show_cursor)? else {
            return Ok(None);
        };
        if !self.patches {
            self.previous = None;
            return Ok(Some(frame));
        }
        let same_shape = |p: &RawFrame| p.width == frame.width && p.height == frame.height && p.data.len() == frame.data.len();
        if let Some(previous) = self.previous.as_ref().filter(|p| same_shape(p)) {
            let areas = changed_areas(&previous.data, &frame.data, frame.width, frame.height);
            if areas.is_empty() && previous.cursor == frame.cursor {
                return Ok(None);
            }
            frame.changed = Some((areas, previous.cursor));
        }
        self.previous = Some(RawFrame { data: frame.data.clone(), changed: None, ..frame });
        Ok(Some(frame))
    }

    fn capture_whole(
        &mut self,
        geometry: ScreenGeometry,
        cursor: &dyn Fn() -> Option<(i32, i32)>,
        show_cursor: &dyn Fn((i32, i32)) -> bool,
    ) -> Result<Option<RawFrame>, Box<dyn std::error::Error + Send + Sync>> {
        #[cfg(not(windows))]
        let _ = show_cursor;
        #[cfg(windows)]
        if protected_desktop_active() {
            // UAC prompt or lock screen: neither DXGI nor GDI can grab it,
            // only the system service's agent (if it is running)
            self.dxgi = None;
            if let Some(frame) = self.capture_agent(geometry, show_cursor) {
                return Ok(frame);
            }
            self.refresh();
            return Ok(None);
        }
        #[cfg(windows)]
        if let Some(frame) = self.capture_dxgi(geometry, cursor) {
            return Ok(frame);
        }

        #[cfg(target_os = "linux")]
        if let Some(frame) = self.capture_pipewire() {
            return frame;
        }
        let cursor = cursor();
        #[cfg(target_os = "linux")]
        if let Some(frame) = self.capture_x11(geometry, cursor) {
            return Ok(frame);
        }

        Ok(capture_xcap(geometry, cursor, self.last_hash)?.map(|(frame, hash)| {
            self.last_hash = hash;
            frame
        }))
    }

    /// Frame of the Wayland screen cast; `None`: there is none. Waits a little for one:
    /// Mutter sends a frame as soon as the screen changes, so this answers at once.
    #[cfg(target_os = "linux")]
    #[allow(clippy::type_complexity)]
    fn capture_pipewire(&mut self) -> Option<Result<Option<RawFrame>, Box<dyn std::error::Error + Send + Sync>>> {
        let slot = self.pipewire.clone()?;
        // A whole picture is due: the last frame if the screen is still
        let due = self.last_hash == 0;
        let Some(taken) = slot.take(if due { Duration::ZERO } else { PIPEWIRE_WAIT }) else {
            self.pipewire = None;
            return Some(Err("cattura PipeWire terminata".into()));
        };
        let frame = match taken {
            Some(f) => {
                let order = match f.spec.format {
                    crate::pwcapture::PixelFormat::Bgrx => PixelOrder::Bgra,
                    crate::pwcapture::PixelFormat::Rgbx => PixelOrder::Rgba,
                };
                // The pointer is already in the pixels (Mutter's embedded cursor)
                RawFrame { data: Arc::new(f.data), width: f.spec.width, height: f.spec.height, order, cursor: None, changed: None }
            }
            None if due => match &self.pipewire_last {
                Some(last) => RawFrame { changed: None, ..last.clone() },
                None => return Some(Ok(None)),
            },
            None => return Some(Ok(None)),
        };
        self.last_hash = 1;
        self.pipewire_last = Some(RawFrame { changed: None, ..frame.clone() });
        Some(Ok(Some(frame)))
    }

    /// Frame from the X11 shared memory capture; `None`: use xcap (no X11 session,
    /// no MIT-SHM, or it just failed: tried again from scratch on the next frame).
    #[cfg(target_os = "linux")]
    fn capture_x11(&mut self, geometry: ScreenGeometry, cursor: Option<(i32, i32)>) -> Option<Option<RawFrame>> {
        // Under Wayland the X server is XWayland, which sees only its own windows
        if self.x11_unavailable || is_wayland() || std::env::var_os("WAYLAND_DISPLAY").is_some() {
            return None;
        }
        let ScreenGeometry { x, y, width, height } = geometry;
        if !self.x11.as_ref().is_some_and(|c| c.covers(x, y, width, height)) {
            self.x11 = None;
            match crate::x11capture::X11Capture::new(x, y, width, height) {
                Ok(capture) => self.x11 = Some(capture),
                Err(e) => {
                    eprintln!("ℹ️ [NovaDesk Stream] Cattura X11 a memoria condivisa non disponibile ({}), uso xcap", e);
                    self.x11_unavailable = true;
                    return None;
                }
            }
        }
        let (data, width, height) = match self.x11.as_mut()?.capture() {
            Ok(captured) => captured,
            Err(e) => {
                // Screen resized, server gone...: a new capture next time
                eprintln!("⚠️ [NovaDesk Stream] Cattura X11: {}", e);
                self.x11 = None;
                return None;
            }
        };
        let cursor = cursor_in_frame(cursor, geometry, width, height);
        let pointer = cursor.map_or(u64::MAX, |(x, y, _)| ((x as u32 as u64) << 32) | y as u32 as u64);
        let hash = (frame_hash(data) ^ pointer).wrapping_mul(0x0000_0100_0000_01b3) | 1;
        if hash == self.last_hash {
            // Still screen: not even copied
            return Some(None);
        }
        self.last_hash = hash;
        let data = Arc::new(data.to_vec());
        Some(Some(RawFrame { data, width, height, order: PixelOrder::Bgra, cursor, changed: None }))
    }

    /// Frame from Desktop Duplication; `None` means "use GDI this time"
    /// (duplication unavailable, being recreated, or no image yet).
    #[cfg(windows)]
    fn capture_dxgi(&mut self, geometry: ScreenGeometry, cursor: &dyn Fn() -> Option<(i32, i32)>) -> Option<Option<RawFrame>> {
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
        // Waits for the next presented frame instead of looking once and sleeping until
        // the next capture: a change shows up at once, not up to 16 ms later. A frame
        // already waiting returns immediately; pointer moves wake it up too
        let changed = match capture.poll(DXGI_WAIT_MS) {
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

        let cursor = cursor_in_frame(cursor(), geometry, width, height);
        let pointer = cursor.map(|(x, y, _)| (x, y));
        if !changed && self.last_hash != 0 && pointer == self.last_pointer {
            return Some(None);
        }
        // Any non-zero value: the GDI path never matches it, so switching back sends a frame
        self.last_hash = 1;
        self.last_pointer = pointer;
        Some(Some(RawFrame { data, width, height, order: PixelOrder::Bgra, cursor, changed: None }))
    }

    /// Frame of the protected desktop from the system service's agent; `None`
    /// if the agent is not running.
    #[cfg(windows)]
    fn capture_agent(&mut self, geometry: ScreenGeometry, show_cursor: &dyn Fn((i32, i32)) -> bool) -> Option<Option<RawFrame>> {
        let agent = self.agent.get_or_insert_with(crate::agent::AgentLink::new);
        match agent.capture(geometry.x, geometry.y, AGENT_CAPTURE_WAIT_MS)? {
            Ok(Some(px)) => {
                let cursor = cursor_in_frame(px.cursor.filter(|&pos| show_cursor(pos)), geometry, px.width, px.height);
                self.last_hash = 1;
                self.last_pointer = cursor.map(|(x, y, _)| (x, y));
                Some(Some(RawFrame {
                    data: Arc::new(px.data),
                    width: px.width,
                    height: px.height,
                    order: PixelOrder::Bgra,
                    cursor,
                    changed: None,
                }))
            }
            Ok(None) => Some(None),
            // Desktop switching or mode change: the agent recreates its capture
            Err(_) => Some(None),
        }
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

/// Proof that this session's host holds the key `identity`: its signature over the
/// session's confirmation tag (unique to this session, so it cannot be replayed by
/// another host) and the NovaDesk ID it claims. The viewer moves or merges saved
/// PCs only on a proof matching the key it already knows (client/src/devices.ts).
pub fn identity_proof(identity: &iroh::SecretKey, server_tag: &[u8; 32], device_id: &str) -> serde_json::Value {
    let signature = identity.sign(&identity_message(server_tag, device_id));
    serde_json::json!({ "key": identity.public().to_string(), "sig": B64.encode(signature.to_bytes()) })
}

/// What `identity_proof` signs; `client/src/identity.ts` rebuilds the same bytes.
pub fn identity_message(server_tag: &[u8; 32], device_id: &str) -> Vec<u8> {
    let mut msg = b"NovaDesk identity v1\0".to_vec();
    msg.extend_from_slice(server_tag);
    msg.extend_from_slice(device_id.as_bytes());
    msg
}

/// Turns Internet access on or off as the settings say (creating the
/// host's persistent key the first time). Returns the current status.
pub async fn apply_internet_settings(state: &Arc<AppState>) -> Result<crate::internet::InternetStatus, String> {
    let mut current = state.internet.lock().await;
    if let Some(host) = current.take() {
        host.stop().await;
    }
    let (enabled, secret, relay) = {
        let mut settings = state.settings.write().unwrap();
        if settings.internet_enabled && settings.internet_secret.is_none() {
            settings.internet_secret = Some(crate::internet::new_secret_hex());
            settings.save()?;
        }
        (settings.internet_enabled, settings.internet_secret.clone(), settings.relay_url.clone())
    };
    crate::internet::set_viewer_relay(relay.clone());
    if !enabled {
        return Ok(Default::default());
    }
    let secret = secret.as_deref().and_then(crate::internet::secret_from_hex).ok_or("Chiave per Internet non valida nelle impostazioni")?;
    let host = crate::internet::InternetHost::start(state.clone(), secret, relay.as_deref()).await?;
    let status = host.status();
    *current = Some(host);
    Ok(status)
}

pub async fn start_server(state: Arc<AppState>) {
    let port = state.config.read().unwrap().port;
    // Cisco's H.264 library, downloaded once: ready before the first viewer if possible
    crate::video::set_enabled(state.settings.read().unwrap().video_codec);
    crate::video::prepare();
    crate::internet::set_viewer_relay(state.settings.read().unwrap().relay_url.clone());
    if state.settings.read().unwrap().internet_enabled {
        let state = state.clone();
        tokio::spawn(async move {
            if let Err(e) = apply_internet_settings(&state).await {
                eprintln!("⚠️ [NovaDesk] {}", e);
            }
        });
    }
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
        .layer(axum::middleware::map_response(security_headers))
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

    // Frames, acknowledges and pointer moves are small writes that must leave at once:
    // with Nagle a write waits for the acknowledge of the one before, which the other
    // side may delay (up to 200 ms on Windows), and the picture and the pointer stutter
    let listener = axum::serve::ListenerExt::tap_io(listener, |tcp: &mut tokio::net::TcpStream| {
        let _ = tcp.set_nodelay(true);
    });
    if let Err(e) = axum::serve(listener, app.into_make_service_with_connect_info::<SocketAddr>()).await {
        eprintln!("❌ [NovaDesk Host] Errore server Axum: {}", e);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A frame of `w`x`h` with a soft gradient and a few "windows" drawn on it.
    fn test_picture(w: u32, h: u32, boxes: &[(u32, u32, u32, u32, u8)]) -> Vec<u8> {
        let mut data = vec![0u8; (w * h * 4) as usize];
        for y in 0..h {
            for x in 0..w {
                let i = ((y * w + x) * 4) as usize;
                data[i..i + 4].copy_from_slice(&[(x * 255 / w) as u8, (y * 255 / h) as u8, 90, 255]);
            }
        }
        for &(bx, by, bw, bh, shade) in boxes {
            for y in by..(by + bh).min(h) {
                for x in bx..(bx + bw).min(w) {
                    let i = ((y * w + x) * 4) as usize;
                    data[i..i + 4].copy_from_slice(&[shade, 255 - shade, shade / 2, 255]);
                }
            }
        }
        data
    }

    #[test]
    fn changed_areas_follow_what_changed() {
        let (w, h) = (500, 300);
        let a = test_picture(w, h, &[]);
        assert!(changed_areas(&a, &a, w, h).is_empty());

        // One pixel: its square only
        let mut b = a.clone();
        b[((130 * w + 70) * 4) as usize] ^= 0xff;
        assert_eq!(changed_areas(&a, &b, w, h), vec![Rect { x: 64, y: 128, w: 64, h: 64 }]);

        // A window over several squares is one rectangle, clipped to the picture
        let c = test_picture(w, h, &[(300, 100, 200, 200, 10)]);
        assert_eq!(changed_areas(&a, &c, w, h), vec![Rect { x: 256, y: 64, w: 244, h: 236 }]);

        // Two far apart: two rectangles
        let d = test_picture(w, h, &[(0, 0, 10, 10, 10), (450, 280, 10, 10, 200)]);
        assert_eq!(changed_areas(&a, &d, w, h).len(), 2);

        // Another size cannot be compared: everything
        assert_eq!(changed_areas(&a[..4], &a, w, h), vec![Rect { x: 0, y: 0, w, h }]);
    }

    /// A viewer that draws the patches over the previous frame ends up with the same
    /// picture as one that got the whole frame.
    #[test]
    fn patches_rebuild_the_whole_frame() {
        fn decode(jpeg: &[u8]) -> image::RgbImage {
            image::load_from_memory_with_format(jpeg, image::ImageFormat::Jpeg).unwrap().to_rgb8()
        }
        let (w, h) = (1280, 720);
        for scale in [1.0, 0.75, 0.42] {
            let raw = |boxes: &[(u32, u32, u32, u32, u8)], cursor| RawFrame {
                data: Arc::new(test_picture(w, h, boxes)),
                width: w,
                height: h,
                order: PixelOrder::Rgba,
                cursor,
                changed: None,
            };
            let first = raw(&[(100, 100, 300, 200, 40)], Some((50, 60, 1.0)));
            let mut second = raw(&[(100, 100, 300, 200, 40), (700, 333, 211, 97, 220)], Some((900, 500, 1.0)));
            second.changed = Some((changed_areas(&first.data, &second.data, w, h), first.cursor));

            let (Encoded::Full(base), _) = first.encode((80, scale), None).unwrap() else { panic!("first frame must be whole") };
            let (Encoded::Patches(packed), _) = second.encode((80, scale), None).unwrap() else { panic!("expected patches") };
            let whole = RawFrame { changed: None, data: second.data.clone(), ..second };
            let (Encoded::Full(expected), _) = whole.encode((80, scale), None).unwrap() else { unreachable!() };
            assert!(packed.len() < expected.len() / 3, "patches {} vs whole {}", packed.len(), expected.len());

            // What the viewer does
            let mut canvas = decode(&base);
            let mut at = 1;
            for _ in 0..packed[0] {
                let x = u16::from_le_bytes([packed[at], packed[at + 1]]) as u32;
                let y = u16::from_le_bytes([packed[at + 2], packed[at + 3]]) as u32;
                let len = u32::from_le_bytes(packed[at + 4..at + 8].try_into().unwrap()) as usize;
                let patch = decode(&packed[at + 8..at + 8 + len]);
                assert!(x.is_multiple_of(PATCH_ALIGN) && y.is_multiple_of(PATCH_ALIGN));
                image::imageops::replace(&mut canvas, &patch, x as i64, y as i64);
                at += 8 + len;
            }
            assert_eq!(at, packed.len());

            let expected = decode(&expected);
            assert_eq!(canvas.dimensions(), expected.dimensions());
            let worst = canvas.as_raw().iter().zip(expected.as_raw()).map(|(a, b)| a.abs_diff(*b)).max().unwrap();
            // Only what JPEG does differently at the edge of a patch
            assert!(worst <= 24, "scale {scale}: pixel off by {worst}");
        }
    }

    /// On a slow link a large change goes smaller and more compressed, stretched over
    /// the viewer's picture; a small one stays sharp; then the light area is sent
    /// again sharp and the viewer has the same picture as with a whole frame.
    #[test]
    fn large_changes_go_light_and_get_sharp_again() {
        fn decode(jpeg: &[u8]) -> image::RgbImage {
            image::load_from_memory_with_format(jpeg, image::ImageFormat::Jpeg).unwrap().to_rgb8()
        }
        let (w, h) = (1280, 720);
        let raw = |boxes: &[(u32, u32, u32, u32, u8)]| RawFrame {
            data: Arc::new(test_picture(w, h, boxes)),
            width: w,
            height: h,
            order: PixelOrder::Rgba,
            cursor: Some((50, 60, 1.0)),
            changed: None,
        };
        let (sharp, light) = ((85, 1.0), (38, 0.42));
        let first = raw(&[]);
        let (Encoded::Full(base), None) = first.encode(sharp, Some(light)).unwrap() else { panic!("first frame must be whole and sharp") };
        let mut canvas = decode(&base);

        // A small change: sharp even on a slow link
        let mut small = raw(&[(700, 333, 100, 60, 220)]);
        small.changed = Some((changed_areas(&first.data, &small.data, w, h), first.cursor));
        assert!(matches!(small.encode(sharp, Some(light)).unwrap(), (Encoded::Patches(_), None)));

        // Half the screen: light, and much smaller than the same areas sent sharp
        let mut big = raw(&[(100, 100, 800, 400, 40)]);
        big.changed = Some((changed_areas(&first.data, &big.data, w, h), first.cursor));
        let (Encoded::Stretched(packed), Some(area)) = big.encode(sharp, Some(light)).unwrap() else { panic!("expected stretched areas") };
        let (Encoded::Patches(as_sharp), None) = big.encode(sharp, None).unwrap() else { panic!("expected patches") };
        assert!(packed.len() < as_sharp.len() / 2, "light {} vs sharp {}", packed.len(), as_sharp.len());
        assert!(area.x <= 100 && area.y <= 100 && area.x + area.w >= 900 && area.y + area.h >= 500, "{area:?}");

        // What the viewer does: each one stretched over its area
        let mut at = 1;
        for _ in 0..packed[0] {
            let v = |i: usize| u16::from_le_bytes([packed[at + i], packed[at + i + 1]]) as u32;
            let (x, y, pw, ph) = (v(0), v(2), v(4), v(6));
            let len = u32::from_le_bytes(packed[at + 8..at + 12].try_into().unwrap()) as usize;
            let patch = decode(&packed[at + 12..at + 12 + len]);
            assert!(patch.width() < pw && x + pw <= w && y + ph <= h);
            let stretched = image::imageops::resize(&patch, pw, ph, image::imageops::FilterType::Triangle);
            image::imageops::replace(&mut canvas, &stretched, x as i64, y as i64);
            at += 12 + len;
        }
        assert_eq!(at, packed.len());

        let whole = RawFrame { changed: None, ..big.clone() };
        let (Encoded::Full(expected), _) = whole.encode(sharp, None).unwrap() else { unreachable!() };
        let expected = decode(&expected);
        let off = |canvas: &image::RgbImage| {
            let far = canvas.as_raw().iter().zip(expected.as_raw()).filter(|(a, b)| a.abs_diff(**b) > 24).count();
            far as f32 / expected.as_raw().len() as f32
        };
        // Right everywhere but blurred along the edges
        let light_off = off(&canvas);
        assert!(light_off > 0.0 && light_off < 0.03, "{light_off}");

        // Calm again: that area sharp
        let (Encoded::Patches(packed), None) = whole.encode_area(sharp, area).unwrap() else { panic!("expected a patch") };
        assert_eq!(packed[0], 1);
        let v = |i: usize| u16::from_le_bytes([packed[1 + i], packed[2 + i]]) as u32;
        let patch = decode(&packed[9..]);
        image::imageops::replace(&mut canvas, &patch, v(0) as i64, v(2) as i64);
        let worst = canvas.as_raw().iter().zip(expected.as_raw()).map(|(a, b)| a.abs_diff(*b)).max().unwrap();
        assert!(worst <= 24, "pixel off by {worst}");
    }

    #[test]
    fn slow_link_gets_lighter_and_recovers_slowly() {
        let start = Instant::now();
        let mut link = LinkState::new(start);
        let ms = Duration::from_millis;
        // A LAN: nothing changes, three frames at once
        for i in 0..50 {
            link.record(ms(30), start + ms(i * 20));
        }
        assert_eq!((link.step, link.window(MAX_IN_FLIGHT)), (0, MAX_IN_FLIGHT));

        // Frames suddenly take 2 s, for a minute: one step per second down to the lightest,
        // and a queue that lasts is still a queue
        let mut now = start + ms(1000);
        for _ in 0..30 {
            now += ms(1100);
            link.record(ms(2000), now);
        }
        assert_eq!((link.step, link.window(MAX_IN_FLIGHT)), (LINK_STEPS.len() - 1, 1));

        // Lighter frames get through quickly: heavier again only after a while
        for _ in 0..20 {
            now += ms(100);
            link.record(ms(40), now);
        }
        assert_eq!(link.step, LINK_STEPS.len() - 1);
        for _ in 0..100 {
            now += ms(100);
            link.record(ms(40), now);
        }
        assert_eq!(link.step, LINK_STEPS.len() - 2);
        assert_eq!(link.window(MAX_IN_FLIGHT), MAX_IN_FLIGHT);

        // Too much for the link: back down, and the next try waits twice as long
        now += ms(600);
        link.record(ms(900), now);
        assert_eq!(link.step, LINK_STEPS.len() - 1);
        assert_eq!(link.heavier_after, HEAVIER_AFTER * 2);
    }

    /// A queue between `BUSY_FRAME_MS` and `SLOW_FRAME` that lasts: lighter step by step,
    /// and the video window narrows only halfway at first.
    #[test]
    fn lasting_queue_makes_the_picture_lighter() {
        let start = Instant::now();
        let mut link = LinkState::new(start);
        let ms = Duration::from_millis;
        for i in 0..100 {
            link.record(ms(220), start + ms(i * 50));
        }
        assert_eq!(link.step, 0);
        // 180 ms of queue: never a single frame past SLOW_FRAME
        let mut now = start + ms(5000);
        for _ in 0..12 {
            now += ms(50);
            link.record(ms(400), now);
        }
        assert_eq!(link.window(VIDEO_IN_FLIGHT), VIDEO_IN_FLIGHT / 2);
        for _ in 0..60 {
            now += ms(50);
            link.record(ms(400), now);
        }
        assert!(link.step >= 2, "lighter after a lasting queue, step {}", link.step);
    }

    #[test]
    fn long_round_trip_is_not_a_queue() {
        let start = Instant::now();
        let mut link = LinkState::new(start);
        let ms = Duration::from_millis;
        // A relay with 240 ms of round trip that carries the stream: frames keep
        // flowing several at a time and the picture stays as it is
        for i in 0..200 {
            link.record(ms(240 + (i % 5) * 10), start + ms(i * 50));
        }
        assert_eq!((link.step, link.window(VIDEO_IN_FLIGHT)), (0, VIDEO_IN_FLIGHT));
        // Then frames pile up behind each other: fewer at once, lighter
        let mut now = start + ms(10_000);
        for _ in 0..6 {
            now += ms(300);
            link.record(ms(900), now);
        }
        assert_eq!(link.window(VIDEO_IN_FLIGHT), 2);
        assert!(link.step > 0);
    }

    #[test]
    fn link_step_lowers_quality_and_scale() {
        let flow = FlowControl::new();
        assert_eq!(flow.tuned((65, 0.75)), (65, 0.75));
        flow.link.lock().unwrap().step = LINK_STEPS.len() - 1;
        let (q, s) = flow.tuned((65, 0.75));
        assert!((20..35).contains(&q) && (0.2..0.35).contains(&s), "{q} {s}");
        // Never above what the viewer asked for
        assert_eq!(flow.tuned((10, 0.1)), (10, 0.1));
    }

    #[test]
    fn only_auto_goes_all_the_way_down() {
        let flow = FlowControl::new();
        // A good link: the profile as it is
        assert_eq!(flow.light((85, 1.0), true), None);
        assert_eq!(flow.light((85, 1.0), false), None);
        flow.link.lock().unwrap().step = LINK_STEPS.len() - 1;
        assert_eq!(flow.light((85, 1.0), true), Some(flow.tuned((85, 1.0))));
        // A profile picked by hand stays close to itself
        let (q, s) = flow.light((85, 1.0), false).unwrap();
        assert!(q >= 55 && s >= 0.65, "{q} {s}");
    }

    #[test]
    fn frames_sent_on_purpose_do_not_measure_the_link() {
        let flow = FlowControl::new();
        flow.sent(false);
        std::thread::sleep(SLOW_FRAME + Duration::from_millis(50));
        flow.ack();
        assert_eq!((flow.step(), flow.in_flight.load(Ordering::Acquire)), (0, 0));
        // A quick one gives the link's own delay; the slow one after it is a queue
        flow.sent(true);
        flow.ack();
        flow.sent(true);
        std::thread::sleep(SLOW_FRAME + Duration::from_millis(50));
        flow.ack();
        assert_eq!(flow.step(), 1);
    }

    /// Captures the real screen (needs a desktop session): run by hand with `--ignored`.
    #[test]
    #[ignore]
    fn test_screen_capture() {
        let monitors = Monitor::all().expect("Monitor::all() failed");
        if !monitors.is_empty() {
            let frame = FrameSource::default().capture(monitor_geometry(), &|| Some((100, 100)), &|_| true);
            let frame = frame.expect("Capture failed").expect("First frame is never skipped");
            assert!(frame.encode((70, 0.75), None).is_ok(), "Encoding failed");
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
    fn viewer_websocket_refuses_other_sites() {
        let req = |host: &str, origin: Option<&str>| {
            let mut h = HeaderMap::new();
            h.insert(header::HOST, host.parse().unwrap());
            if let Some(o) = origin {
                h.insert(header::ORIGIN, o.parse().unwrap());
            }
            h
        };
        // Native viewers and Node send no Origin; the apps' webviews
        assert!(is_allowed_ws_origin(&req("192.168.1.20:7860", None), true));
        assert!(is_allowed_ws_origin(&req("192.168.1.20:7860", Some("tauri://localhost")), true));
        assert!(is_allowed_ws_origin(&req("192.168.1.20:7860", Some("http://tauri.localhost")), true));
        // Browser client served by this host, also by name; the dev server
        assert!(is_allowed_ws_origin(&req("192.168.1.20:7860", Some("http://192.168.1.20:7860")), true));
        assert!(is_allowed_ws_origin(&req("192.168.1.5:7860", Some("http://192.168.1.5:7860")), true));
        assert!(is_allowed_ws_origin(&req("[fd00::1]:7860", Some("http://[fd00::1]:7860")), true));
        assert!(is_allowed_ws_origin(&req("Ufficio.local:7860", Some("http://ufficio.local:7860")), true));
        assert!(is_allowed_ws_origin(&req("192.168.1.20:7860", Some("http://localhost:1420")), true));
        // DNS rebinding (matching Host and Origin on a public domain)
        assert!(!is_allowed_ws_origin(&req("attacker.com:7860", Some("http://attacker.com:7860")), true));
        assert!(!is_allowed_ws_origin(&req(".local:7860", Some("http://.local:7860")), true));
        // Any other site, and opaque origins
        assert!(!is_allowed_ws_origin(&req("192.168.1.20:7860", Some("https://evil.example")), true));
        assert!(!is_allowed_ws_origin(&req("127.0.0.1:7860", Some("http://evil.example")), true));
        assert!(!is_allowed_ws_origin(&req("192.168.1.20:7860", Some("http://192.168.1.20:8080")), true));
        assert!(!is_allowed_ws_origin(&req("192.168.1.20:7860", Some("null")), true));
        assert!(is_own_address("127.0.0.1".parse().unwrap()));
        assert!(is_own_address("::1".parse().unwrap()));
        assert!(is_own_address("::ffff:127.0.0.1".parse().unwrap()));
        assert!(is_own_address(get_local_ip().parse().unwrap()));
        assert!(!is_own_address("203.0.113.9".parse().unwrap()));
        assert!(!is_own_address("192.0.2.77".parse().unwrap()));
        // Browser client off: its pages from the LAN are refused, the app and this PC are not
        assert!(!is_allowed_ws_origin(&req("192.168.1.20:7860", Some("http://192.168.1.20:7860")), false));
        assert!(is_allowed_ws_origin(&req("192.168.1.20:7860", Some("tauri://localhost")), false));
        assert!(is_allowed_ws_origin(&req("192.168.1.20:7860", None), false));
    }

    #[test]
    fn login_attempts_are_limited_per_address() {
        let state = state_with_settings(Settings::default());
        let a: IpAddr = "192.168.1.20".parse().unwrap();
        let b: IpAddr = "192.168.1.21".parse().unwrap();
        // Attempts are counted when they start, so parallel ones are limited too
        for _ in 0..AUTH_MAX_FAILURES {
            assert!(state.begin_auth_attempt(a, false));
        }
        assert!(!state.begin_auth_attempt(a, false));
        assert!(state.begin_auth_attempt(b, false));
        state.auth_succeeded(b, false);
        assert!(state.begin_auth_attempt(b, false));
    }

    #[test]
    fn login_attempts_are_limited_per_ipv6_prefix_and_in_total() {
        let state = state_with_settings(Settings::default());
        for i in 0..AUTH_MAX_FAILURES {
            assert!(state.begin_auth_attempt(format!("2001:db8:1:2::{:x}", i + 1).parse().unwrap(), false));
        }
        // Another address of the same /64 is the same machine
        assert!(!state.begin_auth_attempt("2001:db8:1:2::ffff".parse().unwrap(), false));
        // An IPv4-mapped address counts as the IPv4 one
        for _ in 0..AUTH_MAX_FAILURES {
            assert!(state.begin_auth_attempt("10.0.0.9".parse().unwrap(), false));
        }
        assert!(!state.begin_auth_attempt("::ffff:10.0.0.9".parse().unwrap(), false));

        // Many addresses together: the total limit stops them
        let state = state_with_settings(Settings::default());
        for i in 0..AUTH_MAX_FAILURES_TOTAL {
            assert!(state.begin_auth_attempt(format!("2001:db8:{:x}::1", i + 1).parse().unwrap(), false));
        }
        assert!(!state.begin_auth_attempt("192.168.1.50".parse().unwrap(), false));
        // ...on that path only: new Internet IDs do not lock out the LAN, and back
        let state = state_with_settings(Settings::default());
        for i in 0..AUTH_MAX_FAILURES_TOTAL {
            assert!(state.begin_auth_attempt(format!("fd{:02x}::", i).parse().unwrap(), true));
        }
        assert!(!state.begin_auth_attempt("fdee::".parse().unwrap(), true));
        assert!(state.begin_auth_attempt("192.168.1.50".parse().unwrap(), false));
    }

    #[test]
    fn the_watched_monitor_is_found_again() {
        let monitor = |name: &str, x: i32, width: u32, primary: bool| MonitorInfo {
            name: name.into(), x, y: 0, width, height: 1080, primary, connector: None,
        };
        let (a, b) = (monitor("A", 0, 1920, true), monitor("B", 1920, 1920, false));
        // Other resolution, same place
        assert_eq!(same_monitor(&[a.clone(), monitor("B", 1920, 1280, false)], &b, 1), 1);
        // The first one unplugged: it moves up in the list
        assert_eq!(same_monitor(&[monitor("B", 0, 1920, true)], &b, 1), 0);
        // Unplugged itself: the primary one
        assert_eq!(same_monitor(&[monitor("C", 0, 1920, false), a.clone()], &b, 1), 1);
        // Twins with the same name
        assert_eq!(same_monitor(&[a.clone(), a.clone()], &a, 1), 1);
    }

    #[test]
    fn handshakes_in_progress_are_limited() {
        let state = state_with_settings(Settings::default());
        let ip = |n: usize| IpAddr::from([10, 0, 0, n as u8]);
        let mut slots: Vec<_> =
            (0..MAX_PENDING_AUTH).map(|n| state.begin_pending_auth(ip(n / MAX_PENDING_PER_ADDRESS), true).unwrap()).collect();
        assert!(state.begin_pending_auth(ip(99), true).is_none());
        // Handshakes from the Internet leave the LAN's free
        assert!(state.begin_pending_auth(ip(99), false).is_some());
        slots.pop();
        assert!(state.begin_pending_auth(ip(99), true).is_some());
        slots[0].done();
        drop(slots);
        // One address alone cannot take every slot
        let slots: Vec<_> = (0..MAX_PENDING_PER_ADDRESS).map(|_| state.begin_pending_auth(ip(1), false).unwrap()).collect();
        assert!(state.begin_pending_auth(ip(1), false).is_none());
        assert!(state.begin_pending_auth(ip(2), false).is_some());
        drop(slots);
        assert!(state.pending_by_address.lock().unwrap().is_empty());
        assert_eq!(state.pending_auth[INTERNET].load(Ordering::Acquire), 0);
        assert_eq!(state.pending_auth[LAN].load(Ordering::Acquire), 0);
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

#[cfg(test)]
mod request_tests {
    use super::*;
    use crate::secure::{request_commitment, request_prs, tests::ViewerExchange};
    use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};

    type ToHost = UnboundedSender<Result<Message, axum::Error>>;

    /// Viewer side of a session over in-memory channels: messages in, messages out.
    fn session(state: Arc<AppState>) -> (ToHost, UnboundedReceiver<Message>) {
        let (to_host, from_viewer) = unbounded_channel::<Result<Message, axum::Error>>();
        let (to_viewer, from_host) = unbounded_channel::<Message>();
        let stream = futures_util::stream::unfold(from_viewer, |mut rx| async move { rx.recv().await.map(|m| (m, rx)) });
        let sink = futures_util::sink::unfold(to_viewer, |tx, m: Message| async move {
            tx.send(m).map_err(|_| axum::Error::new(std::io::Error::other("chiuso")))?;
            Ok::<_, axum::Error>(tx)
        });
        tokio::spawn(handle_session(Box::pin(sink), Box::pin(stream), state, "10.0.0.9".parse().unwrap(), None));
        (to_host, from_host)
    }

    async fn next_json(rx: &mut UnboundedReceiver<Message>) -> serde_json::Value {
        loop {
            match tokio::time::timeout(Duration::from_secs(10), rx.recv()).await.unwrap().unwrap() {
                Message::Text(t) => return serde_json::from_str(&t).unwrap(),
                _ => continue,
            }
        }
    }

    fn send(tx: &ToHost, v: serde_json::Value) {
        tx.send(Ok(Message::Text(v.to_string().into()))).unwrap();
    }

    fn state_accepting(codes: std::sync::mpsc::Sender<Option<String>>) -> Arc<AppState> {
        let state = state_with_settings(crate::settings::Settings::default());
        let weak = Arc::downgrade(&state);
        state.approvals.set_notifier(move |r| {
            let _ = codes.send(r.code.clone());
            if let Some(s) = weak.upgrade() {
                s.approvals.answer(r.id, true);
            }
        });
        state
    }

    /// Without password both screens show the same 6 digits, settled by the nonce the
    /// viewer committed to; a reveal that does not match the commitment is refused.
    #[tokio::test]
    async fn request_code_with_commit_and_reveal() {
        let (codes_tx, codes_rx) = std::sync::mpsc::channel();
        let state = state_accepting(codes_tx);
        let (tx, mut rx) = session(state.clone());
        let hello = next_json(&mut rx).await;
        assert_eq!(hello["request"], true, "{}", hello);
        let sid = B64.decode(hello["sid"].as_str().unwrap()).unwrap();
        let viewer = ViewerExchange::start(&request_prs(), &sid, CredentialKind::Request);
        let nonce = [9u8; secure::REQUEST_NONCE_LEN];
        send(&tx, serde_json::json!({ "type": "pake_init", "session": null, "unattended": null,
            "request": B64.encode(viewer.share), "request_commit": B64.encode(request_commitment(&nonce)) }));
        let reply = next_json(&mut rx).await;
        assert_eq!(reply["type"], "pake_reply", "{}", reply);
        let host_nonce = B64.decode(reply["request_nonce"].as_str().unwrap()).unwrap();
        let keys = viewer.finish(&sid, reply["request"].as_str().unwrap()).unwrap();
        send(&tx, serde_json::json!({ "type": "pake_confirm", "session": null, "unattended": null,
            "request": B64.encode(keys.client_tag()), "request_reveal": B64.encode(nonce) }));
        assert_eq!(next_json(&mut rx).await["type"], "auth_wait");
        let shown = tokio::task::spawn_blocking(move || codes_rx.recv_timeout(Duration::from_secs(10)).unwrap()).await.unwrap();
        assert_eq!(shown, Some(keys.request_code(&nonce, &host_nonce)));
        assert_eq!(next_json(&mut rx).await["type"], "pake_ok");

        // Revealing another nonce than the committed one
        let (codes_tx, _codes_rx) = std::sync::mpsc::channel();
        let (tx, mut rx) = session(state_accepting(codes_tx));
        let sid = B64.decode(next_json(&mut rx).await["sid"].as_str().unwrap()).unwrap();
        let viewer = ViewerExchange::start(&request_prs(), &sid, CredentialKind::Request);
        send(&tx, serde_json::json!({ "type": "pake_init", "request": B64.encode(viewer.share),
            "request_commit": B64.encode(request_commitment(&nonce)) }));
        let reply = next_json(&mut rx).await;
        let keys = viewer.finish(&sid, reply["request"].as_str().unwrap()).unwrap();
        send(&tx, serde_json::json!({ "type": "pake_confirm", "request": B64.encode(keys.client_tag()),
            "request_reveal": B64.encode([8u8; secure::REQUEST_NONCE_LEN]) }));
        let refused = next_json(&mut rx).await;
        assert_eq!(refused["success"], false, "{}", refused);

        // A viewer without the commitment (before the 6-digit code) is told to update
        let (codes_tx, _codes_rx) = std::sync::mpsc::channel();
        let (tx, mut rx) = session(state_accepting(codes_tx));
        let sid = B64.decode(next_json(&mut rx).await["sid"].as_str().unwrap()).unwrap();
        let viewer = ViewerExchange::start(&request_prs(), &sid, CredentialKind::Request);
        send(&tx, serde_json::json!({ "type": "pake_init", "request": B64.encode(viewer.share) }));
        let refused = next_json(&mut rx).await;
        assert!(refused["message"].as_str().unwrap().contains("aggiorna"), "{}", refused);
    }
}
