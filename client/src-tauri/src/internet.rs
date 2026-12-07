//! Connections over the Internet with iroh (QUIC): the two computers connect
//! directly through NATs when they can, and through a relay only when they
//! cannot. Relays and the address lookup by ID are n0's free public ones, or a
//! relay of one's own (settings). The relay only ever sees bytes already
//! encrypted by the session's PAKE channel (secure.rs): iroh is just the pipe.
//!
//! Host: with "Accesso via Internet" on, an endpoint with a persistent key (its
//! public half is the Internet ID) accepts connections and runs each one as a
//! normal session (`server::handle_session`).
//!
//! Viewer: the webview cannot speak iroh, so a local WebSocket proxy
//! (127.0.0.1, random port, secret token) dials the host and relays messages:
//! `ws://127.0.0.1:<port>/iroh/<id>?t=<token>`.
//!
//! Short ID: the 64-character Internet ID cannot be dictated over the phone, so
//! the host also publishes a signed record "NovaDesk ID → Internet ID" on n0's
//! free pkarr relay (the one iroh already uses for address lookup). Its key is
//! derived from the 9 digits with Argon2id: whoever knows the digits can read it,
//! and also overwrite it. That only lets them make the ID point elsewhere: the
//! PAKE (secure.rs) still stops a host that does not know the password.
//!
//! On the QUIC stream every message is a frame: kind byte, u32 little-endian
//! length, payload. The viewer opens the stream with a `FRAME_OPEN` frame
//! (QUIC streams only reach the other side once something is written).

// The phone app is a viewer only: the host side and the short ID publishing are unused there
#![cfg_attr(mobile, allow(dead_code, unused_imports))]

use std::net::{IpAddr, Ipv6Addr, SocketAddr};
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{Path, Query, State};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::{Router, http::StatusCode};
use futures_util::{Sink, SinkExt, Stream, StreamExt};
use iroh::endpoint::{RecvStream, SendStream, presets};
use iroh::{Endpoint, EndpointId, RelayMode, RelayUrl, SecretKey};
use rand::Rng;
use serde::Serialize;
use tokio::sync::OnceCell;

#[cfg(desktop)]
use crate::server::AppState;

pub const ALPN: &[u8] = b"novadesk/1";

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{:02x}", b)).collect()
}

const FRAME_TEXT: u8 = 0;
const FRAME_BINARY: u8 = 1;
/// First frame of the viewer: makes the stream exist for the host.
const FRAME_OPEN: u8 = 2;
const OPEN_PAYLOAD: &[u8] = b"NovaDesk/1";

/// Largest frame from a viewer (the host's WebSocket limit, plus margin).
const MAX_FROM_VIEWER: usize = 2 * 1024 * 1024 + 4096;
/// Largest frame from a host (a JPEG frame or a file chunk).
const MAX_FROM_HOST: usize = 64 * 1024 * 1024;
/// A dial that takes longer than this gives up.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(20);

async fn write_frame(send: &mut SendStream, kind: u8, payload: &[u8]) -> std::io::Result<()> {
    let len = u32::try_from(payload.len()).map_err(std::io::Error::other)?;
    let mut head = [0u8; 5];
    head[0] = kind;
    head[1..].copy_from_slice(&len.to_le_bytes());
    send.write_all(&head).await.map_err(std::io::Error::other)?;
    send.write_all(payload).await.map_err(std::io::Error::other)
}

/// Next frame; `None` when the other side finished the stream.
async fn read_frame(recv: &mut RecvStream, max: usize) -> std::io::Result<Option<(u8, Vec<u8>)>> {
    let mut head = [0u8; 5];
    if recv.read_exact(&mut head).await.is_err() {
        return Ok(None);
    }
    let len = u32::from_le_bytes(head[1..].try_into().unwrap()) as usize;
    if len > max {
        return Err(std::io::Error::other("messaggio troppo grande"));
    }
    let mut payload = vec![0u8; len];
    recv.read_exact(&mut payload).await.map_err(std::io::Error::other)?;
    Ok(Some((head[0], payload)))
}

/// Address the login limits use for a peer reached over iroh: its ID mapped
/// into a private IPv6 range. Anyone can make new IDs, so the per-address
/// limit only slows one ID down; the global limit is what holds.
fn limit_address(id: &EndpointId) -> IpAddr {
    let b = id.as_bytes();
    IpAddr::V6(Ipv6Addr::from([0xfd, b[0], b[1], b[2], b[3], b[4], b[5], b[6], 0, 0, 0, 0, 0, 0, 0, 0]))
}

/// The persistent key of this host, from its hex form in the settings.
pub fn secret_from_hex(hex: &str) -> Option<SecretKey> {
    let bytes: Vec<u8> = (0..hex.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(hex.get(i..i + 2)?, 16).ok())
        .collect::<Option<_>>()?;
    Some(SecretKey::from_bytes(&bytes.try_into().ok()?))
}

pub fn new_secret_hex() -> String {
    hex(&SecretKey::generate().to_bytes())
}

/// Relay of one's own, or n0's public ones.
fn relay_mode(relay: Option<&str>) -> Result<RelayMode, String> {
    match relay.map(str::trim).filter(|r| !r.is_empty()) {
        None => Ok(presets_relay()),
        Some(url) => {
            let parsed: RelayUrl = url.parse().map_err(|_| format!("Indirizzo del relay non valido: {}", url))?;
            if parsed.scheme() != "https" && parsed.scheme() != "http" {
                return Err("L'indirizzo del relay deve iniziare con https://".into());
            }
            // iroh always asks the relay for /relay and /ping at the root of the host
            if !matches!(parsed.path(), "" | "/") || parsed.query().is_some() {
                return Err(format!(
                    "Il relay deve rispondere alla radice dell'indirizzo, senza percorso: usa https://{} (un sottodominio o una porta dedicati), non una sottocartella come {}",
                    parsed.host_str().unwrap_or("relay.esempio.it"),
                    parsed.path(),
                ));
            }
            Ok(RelayMode::custom([parsed]))
        }
    }
}

fn presets_relay() -> RelayMode {
    iroh::endpoint::default_relay_mode()
}

/// Checks a relay address typed in the settings.
pub fn validate_relay(relay: &str) -> Result<(), String> {
    relay_mode(Some(relay)).map(|_| ())
}

/// Link to this host: what "Copia link" copies and the QR code holds. The
/// viewer's address field accepts it as it is.
pub fn link(id: &str) -> String {
    format!("novadesk:{}", id)
}

#[cfg(desktop)]
/// QR code of the link, as SVG (dark modules on white, for any phone camera).
pub fn qr_svg(id: &str) -> Result<String, String> {
    text_qr_svg(&link(id))
}

#[cfg(desktop)]
/// QR code of any text, as SVG.
pub fn text_qr_svg(text: &str) -> Result<String, String> {
    use qrcode::render::svg;
    let code = qrcode::QrCode::new(text.as_bytes()).map_err(|e| e.to_string())?;
    Ok(code.render::<svg::Color>().min_dimensions(200, 200).quiet_zone(true).build())
}

/// What the QR code in the sidebar holds, read by the phone app (`parseConnectLink`
/// in internetId.ts): `novadesk:<9 digits>?a=<ip:port>&i=<Internet ID>&p=<password>`.
/// The address is tried on the same Wi-Fi, the Internet ID otherwise (the key itself:
/// it cannot be pointed elsewhere like the 9 digits). The password is the one shown
/// next to it on the screen.
pub fn connect_link(device_id: &str, address: &str, internet_id: Option<&str>, password: &str) -> String {
    let enc = |v: &str| -> String {
        v.bytes()
            .map(|b| if b.is_ascii_alphanumeric() || b"-._~:".contains(&b) { (b as char).to_string() } else { format!("%{:02X}", b) })
            .collect()
    };
    let digits: String = device_id.chars().filter(|c| c.is_ascii_digit()).collect();
    let mut link = format!("novadesk:{}?a={}", digits, enc(address));
    if let Some(id) = internet_id {
        link.push_str(&format!("&i={}", enc(id)));
    }
    link.push_str(&format!("&p={}", enc(password)));
    link
}

#[cfg(desktop)]
/// The host side, while Internet access is on.
pub struct InternetHost {
    endpoint: Endpoint,
    task: tokio::task::JoinHandle<()>,
    /// Keeps the short ID's record up to date (`publish_pointer`).
    pointer: tokio::task::JoinHandle<()>,
    /// The record is published: the host is reachable by its NovaDesk ID too.
    pointer_ok: Arc<std::sync::atomic::AtomicBool>,
    /// Someone else pointed the NovaDesk ID elsewhere while this host was online.
    pointer_taken: Arc<std::sync::atomic::AtomicBool>,
    generation: u64,
    short_id: String,
}

#[derive(Serialize, Clone, Default)]
pub struct InternetStatus {
    pub id: Option<String>,
    /// Relay the host is reachable through (`None`: not online yet or offline).
    pub relay: Option<String>,
    /// NovaDesk ID that also leads here over the Internet, once its record is published.
    pub short_id: Option<String>,
    /// Someone pointed the NovaDesk ID to another PC (put back, but it may happen again):
    /// over the Internet the long ID is the one to give out.
    pub short_id_taken: bool,
}

#[cfg(desktop)]
impl InternetHost {
    pub async fn start(state: Arc<AppState>, secret: SecretKey, relay: Option<&str>) -> Result<Self, String> {
        let endpoint = Endpoint::builder(presets::N0)
            .secret_key(secret)
            .alpns(vec![ALPN.to_vec()])
            .relay_mode(relay_mode(relay)?)
            .bind()
            .await
            .map_err(|e| format!("Accesso via Internet non disponibile: {}", e))?;
        let short_id = state.config.read().unwrap().device_id.clone();
        let accepting = endpoint.clone();
        let task = tokio::spawn(async move {
            while let Some(incoming) = accepting.accept().await {
                tokio::spawn(serve_incoming(incoming, state.clone()));
            }
        });
        let pointer_ok = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let pointer_taken = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let generation = POINTER_GENERATION.fetch_add(1, std::sync::atomic::Ordering::AcqRel) + 1;
        let pointer = tokio::spawn(keep_pointer(short_id.clone(), endpoint.id(), pointer_ok.clone(), pointer_taken.clone()));
        println!("🌍 [NovaDesk] Accesso via Internet attivo, ID: {}", endpoint.id());
        Ok(Self { endpoint, task, pointer, pointer_ok, pointer_taken, generation, short_id })
    }

    pub fn status(&self) -> InternetStatus {
        let published = self.pointer_ok.load(std::sync::atomic::Ordering::Acquire);
        InternetStatus {
            id: Some(self.endpoint.id().to_string()),
            relay: self.endpoint.addr().relay_urls().next().map(|u| u.to_string()),
            short_id: published.then(|| self.short_id.clone()),
            short_id_taken: self.pointer_taken.load(std::sync::atomic::Ordering::Acquire),
        }
    }

    pub async fn stop(self) {
        self.task.abort();
        self.pointer.abort();
        // The NovaDesk ID stops leading here (best effort: offline, the record stays
        // and points to an endpoint that no longer answers). In the background: it
        // takes an Argon2 hash and up to two HTTP requests, and the caller holds the
        // lock of Internet access meanwhile
        let (short_id, generation) = (self.short_id.clone(), self.generation);
        tokio::spawn(async move {
            let _turn = POINTER_TURN.lock().await;
            // Internet access was turned on again meanwhile: its record must stay
            if POINTER_GENERATION.load(std::sync::atomic::Ordering::Acquire) != generation {
                return;
            }
            if let Err(e) = publish_pointer(&short_id, None).await {
                eprintln!("⚠️ [NovaDesk] ID breve non ritirato: {}", e);
            }
        });
        self.endpoint.close().await;
        println!("🌍 [NovaDesk] Accesso via Internet disattivato");
    }
}

#[cfg(desktop)]
type BoxSink = Pin<Box<dyn Sink<Message, Error = axum::Error> + Send>>;
#[cfg(desktop)]
type BoxStream = Pin<Box<dyn Stream<Item = Result<Message, axum::Error>> + Send>>;

#[cfg(desktop)]
/// One viewer coming in over iroh: the same session as over the LAN.
async fn serve_incoming(incoming: iroh::endpoint::Incoming, state: Arc<AppState>) {
    let Ok(conn) = incoming.await else { return };
    let remote = conn.remote_id();
    let Ok(Ok((send, mut recv))) = tokio::time::timeout(Duration::from_secs(10), conn.accept_bi()).await else {
        return;
    };
    // The viewer must open with FRAME_OPEN; anything else is not a NovaDesk viewer
    match tokio::time::timeout(Duration::from_secs(10), read_frame(&mut recv, 64)).await {
        Ok(Ok(Some((FRAME_OPEN, payload)))) if payload == OPEN_PAYLOAD => {}
        _ => return,
    }

    let sink: BoxSink = Box::pin(futures_util::sink::unfold(send, |mut send, msg: Message| async move {
        let written = match msg {
            Message::Text(text) => write_frame(&mut send, FRAME_TEXT, text.as_bytes()).await,
            Message::Binary(data) => write_frame(&mut send, FRAME_BINARY, &data).await,
            Message::Close(_) => send.finish().map_err(std::io::Error::other),
            _ => Ok(()),
        };
        written.map(|_| send).map_err(axum::Error::new)
    }));
    let stream: BoxStream = Box::pin(futures_util::stream::unfold(recv, |mut recv| async move {
        let item = match read_frame(&mut recv, MAX_FROM_VIEWER).await {
            Ok(None) => return None,
            Ok(Some((FRAME_TEXT, data))) => {
                String::from_utf8(data).map(|t| Message::Text(t.into())).map_err(axum::Error::new)
            }
            Ok(Some((FRAME_BINARY, data))) => Ok(Message::Binary(data.into())),
            Ok(Some(_)) => Err(axum::Error::new(std::io::Error::other("tipo di messaggio sconosciuto"))),
            Err(e) => Err(axum::Error::new(e)),
        };
        Some((item, recv))
    }));

    let label = format!("Internet · {}", remote.fmt_short());
    crate::server::handle_session(sink, stream, state, limit_address(&remote), Some(label)).await;
    conn.close(0u32.into(), b"fine");
}

// ---------------------------------------------------------------- short ID

/// n0's pkarr relay: free, and already used by iroh to look endpoints up.
const POINTER_RELAY: &str = "https://dns.iroh.link/pkarr";
/// DNS name of the record, inside the zone of the derived key.
const POINTER_NAME: &str = "_novadesk";
/// Records get dropped when not refreshed: iroh republishes its own every 5 minutes too.
const POINTER_REPUBLISH: Duration = Duration::from_secs(5 * 60);
/// After a failed publish (offline, relay down).
const POINTER_RETRY: Duration = Duration::from_secs(30);
const POINTER_TIMEOUT: Duration = Duration::from_secs(15);

/// `213-483-503` from the 9 digits however they are written, or `None`.
pub fn normalize_short_id(raw: &str) -> Option<String> {
    let digits: String = raw.chars().filter(|c| !c.is_whitespace() && *c != '-').collect();
    (digits.len() == 9 && digits.bytes().all(|b| b.is_ascii_digit()))
        .then(|| format!("{}-{}-{}", &digits[0..3], &digits[3..6], &digits[6..9]))
}

/// Key of the record for a NovaDesk ID. Argon2id makes it slow to compute (~0.1 s):
/// trying every ID to list the PCs online would take years of CPU time.
fn pointer_key(short_id: &str) -> Result<SecretKey, String> {
    use argon2::{Algorithm, Argon2, Params, Version};
    let digits: String = short_id.chars().filter(|c| c.is_ascii_digit()).collect();
    let params = Params::new(32 * 1024, 3, 1, Some(32)).map_err(|e| e.to_string())?;
    let mut seed = [0u8; 32];
    Argon2::new(Algorithm::Argon2id, Version::V0x13, params)
        .hash_password_into(digits.as_bytes(), b"NovaDesk short ID pointer v1", &mut seed)
        .map_err(|e| e.to_string())?;
    Ok(SecretKey::from_bytes(&seed))
}

async fn pointer_key_async(short_id: &str) -> Result<SecretKey, String> {
    let short_id = short_id.to_string();
    tokio::task::spawn_blocking(move || pointer_key(&short_id)).await.map_err(|e| e.to_string())?
}

fn http_client() -> Result<reqwest::Client, String> {
    // reqwest comes without a TLS crypto provider here (see video.rs)
    let _ = rustls::crypto::ring::default_provider().install_default();
    reqwest::Client::builder().timeout(POINTER_TIMEOUT).build().map_err(|e| e.to_string())
}

fn pointer_url(key: &iroh::PublicKey) -> String {
    format!("{}/{}", POINTER_RELAY, key.to_z32())
}

/// Record currently published for a pointer key (`None`: there is none).
async fn fetch_pointer(client: &reqwest::Client, key: &iroh::PublicKey) -> Result<Option<iroh_dns::pkarr::SignedPacket>, String> {
    let response = client.get(pointer_url(key)).send().await.map_err(|e| e.to_string())?;
    if response.status() == reqwest::StatusCode::NOT_FOUND {
        return Ok(None);
    }
    if !response.status().is_success() {
        return Err(format!("il server degli ID ha risposto {}", response.status()));
    }
    let payload = response.bytes().await.map_err(|e| e.to_string())?;
    // Signed with the key of these 9 digits, or rejected
    iroh_dns::pkarr::SignedPacket::from_relay_payload(key, &payload)
        .map(Some)
        .map_err(|_| "risposta del server degli ID non valida".to_string())
}

/// Endpoint a pointer record leads to (`None`: withdrawn, or not a NovaDesk record).
fn pointer_target(packet: &iroh_dns::pkarr::SignedPacket) -> Option<EndpointId> {
    packet
        .txt_records(POINTER_NAME)
        .iter()
        .find_map(|v| v.strip_prefix("id=")?.trim().parse::<EndpointId>().ok())
}

/// `packet` signed again with timestamp `micros` (the relay keeps the newest record).
fn with_timestamp(key: &SecretKey, packet: &iroh_dns::pkarr::SignedPacket, micros: u64) -> Result<iroh_dns::pkarr::SignedPacket, String> {
    let encoded = packet.encoded_packet();
    // pkarr's signed form (BEP 44): what `SignedPacket` verifies
    let mut signable = format!("3:seqi{}e1:v{}:", micros, encoded.len()).into_bytes();
    signable.extend_from_slice(encoded);
    let signature = key.sign(&signable);
    iroh_dns::pkarr::SignedPacket::from_parts_unchecked(
        key.public().as_bytes(),
        &signature.to_bytes(),
        iroh_dns::pkarr::Timestamp::from_micros(micros),
        encoded,
    )
    .map_err(|e| e.to_string())
}

/// What publishing found at the short ID.
#[derive(Debug, PartialEq, Eq)]
enum PointerOutcome {
    Published,
    /// Someone else had pointed this NovaDesk ID elsewhere (it now points here again).
    Retaken,
}

#[derive(Debug, PartialEq, Eq)]
enum PointerError {
    /// Another device locked the record at the maximum timestamp, so it cannot be superseded.
    Blocked,
    Other(String),
}

impl std::fmt::Display for PointerError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Blocked => f.write_str("il record dell'ID è stato bloccato da un altro dispositivo"),
            Self::Other(msg) => f.write_str(msg),
        }
    }
}

/// Picks the timestamp needed to supersede `current` when publishing `target`.
fn next_pointer_timestamp(
    current: &iroh_dns::pkarr::SignedPacket,
    ours: u64,
    target: Option<EndpointId>,
) -> Result<Option<u64>, PointerError> {
    let theirs = current.timestamp().as_micros();
    if theirs < ours {
        return Ok(None);
    }
    theirs.checked_add(1).map(Some).ok_or_else(|| {
        if pointer_target(current) != target {
            PointerError::Blocked
        } else {
            PointerError::Other("il record dell'ID è stato bloccato da un altro dispositivo".into())
        }
    })
}

/// A record dated this far ahead was not written by a clock that is merely off:
/// it is there to make every later record look older.
const FUTURE_SLACK_MICROS: u64 = 10 * 60 * 1_000_000;

/// Points `short_id` to `target`, or to nothing (Internet access turned off).
/// Anyone who knows the 9 digits can write this record too: the newest one wins,
/// so a record dated in the future is outdated by dating ours just after it.
async fn publish_pointer(short_id: &str, target: Option<EndpointId>) -> Result<PointerOutcome, PointerError> {
    let key = pointer_key_async(short_id).await.map_err(PointerError::Other)?;
    let client = http_client().map_err(PointerError::Other)?;
    let current = fetch_pointer(&client, &key.public()).await.unwrap_or(None);
    let value = format!("id={}", target.map(|t| t.to_string()).unwrap_or_default());
    let mut packet = iroh_dns::pkarr::SignedPacket::from_txt_strings(&key, POINTER_NAME, [value], 30)
        .map_err(|e| PointerError::Other(e.to_string()))?;
    let mut outcome = PointerOutcome::Published;
    if let Some(current) = &current {
        let foreign = pointer_target(current).is_some_and(|t| Some(t) != target);
        if foreign && target.is_some() {
            outcome = PointerOutcome::Retaken;
        }
        let theirs = current.timestamp().as_micros();
        let ours = packet.timestamp().as_micros();
        if let Some(next) = next_pointer_timestamp(current, ours, target)? {
            if theirs > ours.saturating_add(FUTURE_SLACK_MICROS) && (foreign || target.is_none()) {
                eprintln!("⚠️ [NovaDesk] Il record dell'ID {} era datato nel futuro: superato", short_id);
            }
            packet = with_timestamp(&key, &packet, next).map_err(PointerError::Other)?;
        }
    }
    let response = client
        .put(pointer_url(&key.public()))
        .body(packet.to_relay_payload())
        .send()
        .await
        .map_err(|e| PointerError::Other(e.to_string()))?;
    if !response.status().is_success() {
        return Err(PointerError::Other(format!("il server degli ID ha risposto {}", response.status())));
    }
    Ok(outcome)
}

/// Keeps the record of `short_id` pointing to `target` while the host is online.
async fn keep_pointer(short_id: String, target: EndpointId, ok: Arc<std::sync::atomic::AtomicBool>, taken: Arc<std::sync::atomic::AtomicBool>) {
    use std::sync::atomic::Ordering;
    loop {
        let result = {
            let _turn = POINTER_TURN.lock().await;
            publish_pointer(&short_id, Some(target)).await
        };
        ok.store(result.is_ok(), Ordering::Release);
        let wait = match result {
            Ok(PointerOutcome::Published) => POINTER_REPUBLISH,
            Ok(PointerOutcome::Retaken) => {
                // Shown in the settings: the long Internet ID is the one to trust
                eprintln!("⚠️ [NovaDesk] Qualcuno aveva puntato l'ID {} altrove: ripristinato", short_id);
                taken.store(true, Ordering::Release);
                // Checked again sooner: whoever did it may be doing it on a loop
                POINTER_RETRY
            }
            Err(e) => {
                if e == PointerError::Blocked {
                    taken.store(true, Ordering::Release);
                }
                eprintln!("⚠️ [NovaDesk] ID breve non pubblicato: {}", e);
                POINTER_RETRY
            }
        };
        tokio::time::sleep(wait).await;
    }
}

/// One pointer update at a time: a withdrawal still on its way (Internet access
/// turned off) must not land after the record of the access turned on again.
static POINTER_TURN: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
/// Bumped at each start of Internet access: a withdrawal from an older one is skipped.
static POINTER_GENERATION: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Internet ID (64 hex characters) the NovaDesk ID `short_id` currently points to.
pub async fn resolve_short_id(short_id: &str) -> Result<String, String> {
    let short_id = normalize_short_id(short_id).ok_or("ID NovaDesk non valido: sono 9 cifre")?;
    let not_online = || format!("Nessun PC con ID {} è raggiungibile via Internet adesso: deve essere acceso, con NovaDesk aperto e l'accesso via Internet attivo", short_id);
    let key = pointer_key_async(&short_id).await?.public();
    let packet = fetch_pointer(&http_client()?, &key).await.map_err(|e| {
        if e.starts_with("il server") || e.starts_with("risposta") {
            let mut e = e;
            e[..1].make_ascii_uppercase();
            e
        } else {
            "Server degli ID non raggiungibile: controlla la connessione a Internet".to_string()
        }
    })?;
    packet.as_ref().and_then(pointer_target).map(|id| id.to_string()).ok_or_else(not_online)
}

// ---------------------------------------------------------------- viewer side

/// The viewer's endpoint (no fixed key: a viewer needs no identity), with the relay
/// it was made with.
static CLIENT: tokio::sync::Mutex<Option<(Option<String>, Endpoint)>> = tokio::sync::Mutex::const_new(None);
/// Endpoints made for a relay changed since: kept, so that the connections still open
/// on them (a session in progress) are not cut.
static RETIRED: std::sync::Mutex<Vec<Endpoint>> = std::sync::Mutex::new(Vec::new());
/// The relay of the settings, for the viewer's endpoint too (`set_viewer_relay`).
static VIEWER_RELAY: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);
static PROXY: OnceCell<ProxyInfo> = OnceCell::const_new();
/// Open connections of the viewer, by host: the viewer shows which path they take.
static LINKS: std::sync::Mutex<Vec<(EndpointId, iroh::endpoint::Connection)>> = std::sync::Mutex::new(Vec::new());

/// Path of a viewer's connection to an Internet host.
#[derive(Serialize)]
pub struct LinkInfo {
    /// Straight between the two computers; `false`: through a relay, whose
    /// bandwidth is limited (n0's free ones give about 1 MB/s).
    pub direct: bool,
    pub rtt_ms: u32,
}

/// Path of the newest open connection to the host `id`.
pub fn link_info(id: &str) -> Option<LinkInfo> {
    let id = id.trim().parse::<EndpointId>().ok()?;
    let links = LINKS.lock().unwrap();
    let (_, conn) = links.iter().rev().find(|(host, _)| *host == id)?;
    let paths = conn.paths();
    let path = paths.iter().find(|p| p.is_selected())?;
    Some(LinkInfo { direct: path.is_ip(), rtt_ms: path.rtt().as_millis().min(u32::MAX as u128) as u32 })
}

#[derive(Serialize, Clone)]
pub struct ProxyInfo {
    pub port: u16,
    pub token: String,
}

/// The relay of one's own in the settings (`None`: n0's): used from the next
/// connection the viewer opens, as the host does (`InternetHost::start`), so the way
/// back from a host reaches this computer through it too.
pub fn set_viewer_relay(relay: Option<String>) {
    *VIEWER_RELAY.lock().unwrap() = relay.map(|r| r.trim().to_string()).filter(|r| !r.is_empty());
}

async fn client_endpoint() -> Result<Endpoint, String> {
    let relay = VIEWER_RELAY.lock().unwrap().clone();
    let mut client = CLIENT.lock().await;
    if let Some((made_for, endpoint)) = client.as_ref()
        && *made_for == relay
    {
        return Ok(endpoint.clone());
    }
    let endpoint = Endpoint::builder(presets::N0)
        .relay_mode(relay_mode(relay.as_deref())?)
        .bind()
        .await
        .map_err(|e| e.to_string())?;
    if let Some((_, old)) = client.replace((relay, endpoint.clone())) {
        RETIRED.lock().unwrap().push(old);
    }
    Ok(endpoint)
}

/// Starts the local proxy (once) and tells the webview where it is.
pub async fn proxy() -> Result<ProxyInfo, String> {
    PROXY
        .get_or_try_init(|| async {
            let token: String = {
                let bytes: [u8; 24] = rand::rng().random();
                hex(&bytes)
            };
            let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0)).await.map_err(|e| e.to_string())?;
            let port = listener.local_addr().map_err(|e| e.to_string())?.port();
            let app = Router::new()
                .route("/iroh/{id}", get(proxy_handler))
                .with_state(Arc::new(token.clone()));
            // No Nagle between the webview and the proxy either (see `server::start_server`)
            let listener = axum::serve::ListenerExt::tap_io(listener, |tcp: &mut tokio::net::TcpStream| {
                let _ = tcp.set_nodelay(true);
            });
            tokio::spawn(async move {
                let _ = axum::serve(listener, app.into_make_service_with_connect_info::<SocketAddr>()).await;
            });
            Ok::<_, String>(ProxyInfo { port, token })
        })
        .await
        .cloned()
}

#[derive(serde::Deserialize)]
struct ProxyQuery {
    t: String,
}

async fn proxy_handler(
    ws: WebSocketUpgrade,
    Path(id): Path<String>,
    Query(query): Query<ProxyQuery>,
    State(token): State<Arc<String>>,
) -> Response {
    // Only this app's webview knows the token
    if query.t != *token {
        return StatusCode::FORBIDDEN.into_response();
    }
    ws.max_message_size(MAX_FROM_VIEWER)
        .max_frame_size(MAX_FROM_VIEWER)
        .on_upgrade(move |socket| bridge(socket, id))
        .into_response()
}

/// Tells the viewer why the connection failed, the way a host would.
async fn refuse(mut socket: WebSocket, message: String) {
    let msg = serde_json::json!({ "type": "auth_result", "success": false, "message": message });
    let _ = socket.send(Message::Text(msg.to_string().into())).await;
    let _ = socket.close().await;
}

async fn bridge(socket: WebSocket, id: String) {
    let Ok(id) = id.trim().parse::<EndpointId>() else {
        return refuse(socket, "ID Internet non valido".into()).await;
    };
    let endpoint = match client_endpoint().await {
        Ok(e) => e,
        Err(e) => return refuse(socket, format!("Connessione a Internet non disponibile: {}", e)).await,
    };
    let conn = match tokio::time::timeout(CONNECT_TIMEOUT, endpoint.connect(id, ALPN)).await {
        Ok(Ok(conn)) => conn,
        _ => {
            let message = "PC non raggiungibile via Internet: controlla che sia acceso, con NovaDesk aperto e l'accesso via Internet attivo";
            return refuse(socket, message.into()).await;
        }
    };
    let Ok((mut send, mut recv)) = conn.open_bi().await else {
        return refuse(socket, "Connessione interrotta".into()).await;
    };
    if write_frame(&mut send, FRAME_OPEN, OPEN_PAYLOAD).await.is_err() {
        return refuse(socket, "Connessione interrotta".into()).await;
    }
    LINKS.lock().unwrap().push((id, conn.clone()));

    let (mut ws_tx, mut ws_rx) = socket.split();
    let to_host = async move {
        while let Some(Ok(msg)) = ws_rx.next().await {
            let written = match msg {
                Message::Text(text) => write_frame(&mut send, FRAME_TEXT, text.as_bytes()).await,
                Message::Binary(data) => write_frame(&mut send, FRAME_BINARY, &data).await,
                Message::Close(_) => break,
                _ => Ok(()),
            };
            if written.is_err() {
                break;
            }
        }
        let _ = send.finish();
    };
    let to_viewer = async move {
        while let Ok(Some((kind, data))) = read_frame(&mut recv, MAX_FROM_HOST).await {
            let msg = match kind {
                FRAME_TEXT => match String::from_utf8(data) {
                    Ok(text) => Message::Text(text.into()),
                    Err(_) => break,
                },
                FRAME_BINARY => Message::Binary(data.into()),
                _ => break,
            };
            if ws_tx.send(msg).await.is_err() {
                break;
            }
        }
        let _ = ws_tx.close().await;
    };
    // Either side ending ends the session
    tokio::select! {
        _ = to_host => {}
        _ = to_viewer => {}
    }
    LINKS.lock().unwrap().retain(|(_, c)| c.stable_id() != conn.stable_id());
    conn.close(0u32.into(), b"fine");
}

#[cfg(all(test, desktop))]
mod tests {
    use super::*;

    #[test]
    fn connect_link_form() {
        assert_eq!(
            connect_link("213-483-503", "192.168.1.5:7860", Some("abc"), "x y&z"),
            "novadesk:213483503?a=192.168.1.5:7860&i=abc&p=x%20y%26z"
        );
        assert_eq!(connect_link("213-483-503", "10.0.0.2:7860", None, "pw"), "novadesk:213483503?a=10.0.0.2:7860&p=pw");
    }

    #[test]
    fn short_id_forms() {
        assert_eq!(normalize_short_id("213 483 503").as_deref(), Some("213-483-503"));
        assert_eq!(normalize_short_id(" 213-483-503 ").as_deref(), Some("213-483-503"));
        assert_eq!(normalize_short_id("213483503").as_deref(), Some("213-483-503"));
        assert_eq!(normalize_short_id("21348350"), None);
        assert_eq!(normalize_short_id("192.168.1.5"), None);
        assert_eq!(normalize_short_id("21a483503"), None);
        // The same digits however written give the same key, other digits another one
        let a = pointer_key("213-483-503").unwrap().public();
        assert_eq!(a, pointer_key("213483503").unwrap().public());
        assert_ne!(a, pointer_key("213-483-504").unwrap().public());
    }

    #[test]
    fn redated_records_verify() {
        let key = pointer_key("213-483-503").unwrap();
        let packet = iroh_dns::pkarr::SignedPacket::from_txt_strings(&key, POINTER_NAME, ["id=x"], 30).unwrap();
        let later = with_timestamp(&key, &packet, packet.timestamp().as_micros() + 5).unwrap();
        let checked = iroh_dns::pkarr::SignedPacket::from_relay_payload(&key.public(), &later.to_relay_payload()).unwrap();
        assert_eq!(checked.timestamp().as_micros(), packet.timestamp().as_micros() + 5);
        assert_eq!(checked.txt_records(POINTER_NAME), vec!["id=x".to_string()]);

        // A foreign record at u64::MAX cannot be superseded and is flagged as blocked
        let ours = SecretKey::generate().public();
        let theirs = SecretKey::generate().public();
        let foreign = iroh_dns::pkarr::SignedPacket::from_txt_strings(&key, POINTER_NAME, [format!("id={}", theirs)], 30).unwrap();
        let locked = with_timestamp(&key, &foreign, u64::MAX).unwrap();
        assert_eq!(next_pointer_timestamp(&locked, 1000, Some(ours)), Err(PointerError::Blocked));
        assert!(matches!(next_pointer_timestamp(&locked, 1000, Some(theirs)), Err(PointerError::Other(_))));
    }

    /// Publishes a record on n0's pkarr relay and reads it back, then withdraws it.
    /// Needs Internet: `cargo test --lib internet::tests::short_id_roundtrip -- --ignored --nocapture`
    #[tokio::test]
    #[ignore]
    async fn short_id_roundtrip() {
        // A random ID, so that runs do not step on each other or on real PCs
        let short = normalize_short_id(&format!("9{:08}", rand::rng().random_range(0..100_000_000u32))).unwrap();
        let target = SecretKey::generate().public();
        let started = std::time::Instant::now();
        publish_pointer(&short, Some(target)).await.unwrap();
        println!("pubblicato {} in {:?}", short, started.elapsed());
        let started = std::time::Instant::now();
        assert_eq!(resolve_short_id(&short).await.unwrap(), target.to_string());
        println!("risolto in {:?}", started.elapsed());

        // Someone who knows the digits points them elsewhere, dated ten years ahead
        let key = pointer_key(&short).unwrap();
        let intruder = SecretKey::generate().public();
        let fake = iroh_dns::pkarr::SignedPacket::from_txt_strings(&key, POINTER_NAME, [format!("id={}", intruder)], 30).unwrap();
        let ahead = fake.timestamp().as_micros() + 10 * 365 * 24 * 3600 * 1_000_000;
        let fake = with_timestamp(&key, &fake, ahead).unwrap();
        let put = http_client().unwrap().put(pointer_url(&key.public())).body(fake.to_relay_payload()).send().await.unwrap();
        println!("record falso: {}", put.status());
        if put.status().is_success() {
            assert_eq!(resolve_short_id(&short).await.unwrap(), intruder.to_string());
            // The host takes it back at its next publish
            assert_eq!(publish_pointer(&short, Some(target)).await.unwrap(), PointerOutcome::Retaken);
            assert_eq!(resolve_short_id(&short).await.unwrap(), target.to_string());
            assert_eq!(publish_pointer(&short, Some(target)).await.unwrap(), PointerOutcome::Published);
        }

        publish_pointer(&short, None).await.unwrap();
        let err = resolve_short_id(&short).await.unwrap_err();
        println!("dopo il ritiro: {}", err);
        assert!(err.contains("Nessun PC"));
        // Never published at all
        let unknown = normalize_short_id("999999999").unwrap();
        println!("mai pubblicato: {:?}", resolve_short_id(&unknown).await);
    }

    /// Whole path over the real Internet: host endpoint, viewer proxy, PAKE.
    /// Needs network access (n0 address lookup and relays): run by hand with
    /// `cargo test --lib internet -- --ignored --nocapture`.
    #[tokio::test]
    #[ignore]
    async fn viewer_reaches_host_through_proxy() {
        use base64::Engine;
        use base64::engine::general_purpose::STANDARD as B64;
        use crate::secure::{CredentialKind, session_prs, tests::ViewerExchange};
        use tokio_tungstenite::tungstenite::Message as WsMessage;

        let state = crate::server::state_with_settings(crate::settings::Settings::default());
        let password = state.config.read().unwrap().password.clone();
        let host = InternetHost::start(state.clone(), SecretKey::generate(), None).await.unwrap();
        let id = host.status().id.unwrap();
        let proxy = proxy().await.unwrap();

        // Wrong token: refused before anything else
        let bad = format!("ws://127.0.0.1:{}/iroh/{}?t=sbagliato", proxy.port, id);
        assert!(tokio_tungstenite::connect_async(bad).await.is_err());

        let started = std::time::Instant::now();
        let url = format!("ws://127.0.0.1:{}/iroh/{}?t={}", proxy.port, id, proxy.token);
        let (mut ws, _) = tokio_tungstenite::connect_async(url).await.unwrap();
        let mut next_json = async || -> serde_json::Value {
            loop {
                match ws.next().await.unwrap().unwrap() {
                    WsMessage::Text(t) => return serde_json::from_str(&t).unwrap(),
                    _ => continue,
                }
            }
        };
        let hello = next_json().await;
        assert_eq!(hello["type"], "hello");
        println!("hello via Internet in {:?}", started.elapsed());
        let sid = B64.decode(hello["sid"].as_str().unwrap()).unwrap();
        let viewer = ViewerExchange::start(&session_prs(&password), &sid, CredentialKind::Session);
        drop(next_json);
        let init = serde_json::json!({ "type": "pake_init", "session": B64.encode(viewer.share), "unattended": null });
        ws.send(WsMessage::Text(init.to_string().into())).await.unwrap();
        let reply = loop {
            if let WsMessage::Text(t) = ws.next().await.unwrap().unwrap() {
                break serde_json::from_str::<serde_json::Value>(&t).unwrap();
            }
        };
        assert_eq!(reply["type"], "pake_reply");
        let keys = viewer.finish(&sid, reply["session"].as_str().unwrap()).unwrap();
        let confirm = serde_json::json!({ "type": "pake_confirm", "session": B64.encode(keys.client_tag()), "unattended": null });
        ws.send(WsMessage::Text(confirm.to_string().into())).await.unwrap();
        let ok = loop {
            if let WsMessage::Text(t) = ws.next().await.unwrap().unwrap() {
                break serde_json::from_str::<serde_json::Value>(&t).unwrap();
            }
        };
        assert_eq!(ok["type"], "pake_ok", "{}", ok);
        assert_eq!(B64.decode(ok["tag"].as_str().unwrap()).unwrap(), keys.server_tag());
        println!("autenticato via Internet in {:?}", started.elapsed());

        // The access log knows it came over the Internet
        let entry = state.access_log.entries().into_iter().next().unwrap();
        assert!(entry.active && entry.ip.starts_with("Internet"), "{:?}", entry);
        let _ = ws.close(None).await;
        host.stop().await;
    }

    #[test]
    fn secret_roundtrip_and_relay_validation() {
        let hex = new_secret_hex();
        assert_eq!(hex.len(), 64);
        let key = secret_from_hex(&hex).unwrap();
        assert_eq!(super::hex(&key.to_bytes()), hex);
        assert!(secret_from_hex("zz").is_none());
        assert!(validate_relay("https://relay.example.org").is_ok());
        assert!(validate_relay("https://relay.example.org:8443/").is_ok());
        assert!(validate_relay("non un url").is_err());
        assert!(validate_relay("https://example.org/iroh").is_err());
        assert!(validate_relay("ftp://example.org").is_err());
        let svg = qr_svg(&"ab".repeat(32)).unwrap();
        assert!(svg.starts_with("<?xml") && svg.contains("<svg"));
        assert_eq!(link("abc"), "novadesk:abc");
    }
}
