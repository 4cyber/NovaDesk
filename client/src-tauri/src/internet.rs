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
//! On the QUIC stream every message is a frame: kind byte, u32 little-endian
//! length, payload. The viewer opens the stream with a `FRAME_OPEN` frame
//! (QUIC streams only reach the other side once something is written).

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

use crate::server::AppState;

pub const ALPN: &[u8] = b"novadesk/1";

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
    crate::transfer::hex(&SecretKey::generate().to_bytes())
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

/// QR code of the link, as SVG (dark modules on white, for any phone camera).
pub fn qr_svg(id: &str) -> Result<String, String> {
    use qrcode::render::svg;
    let code = qrcode::QrCode::new(link(id).as_bytes()).map_err(|e| e.to_string())?;
    Ok(code.render::<svg::Color>().min_dimensions(200, 200).quiet_zone(true).build())
}

/// The host side, while Internet access is on.
pub struct InternetHost {
    endpoint: Endpoint,
    task: tokio::task::JoinHandle<()>,
}

#[derive(Serialize, Clone, Default)]
pub struct InternetStatus {
    pub id: Option<String>,
    /// Relay the host is reachable through (`None`: not online yet or offline).
    pub relay: Option<String>,
}

impl InternetHost {
    pub async fn start(state: Arc<AppState>, secret: SecretKey, relay: Option<&str>) -> Result<Self, String> {
        let endpoint = Endpoint::builder(presets::N0)
            .secret_key(secret)
            .alpns(vec![ALPN.to_vec()])
            .relay_mode(relay_mode(relay)?)
            .bind()
            .await
            .map_err(|e| format!("Accesso via Internet non disponibile: {}", e))?;
        let accepting = endpoint.clone();
        let task = tokio::spawn(async move {
            while let Some(incoming) = accepting.accept().await {
                tokio::spawn(serve_incoming(incoming, state.clone()));
            }
        });
        println!("🌍 [NovaDesk] Accesso via Internet attivo, ID: {}", endpoint.id());
        Ok(Self { endpoint, task })
    }

    pub fn status(&self) -> InternetStatus {
        InternetStatus {
            id: Some(self.endpoint.id().to_string()),
            relay: self.endpoint.addr().relay_urls().next().map(|u| u.to_string()),
        }
    }

    pub async fn stop(self) {
        self.task.abort();
        self.endpoint.close().await;
        println!("🌍 [NovaDesk] Accesso via Internet disattivato");
    }
}

type BoxSink = Pin<Box<dyn Sink<Message, Error = axum::Error> + Send>>;
type BoxStream = Pin<Box<dyn Stream<Item = Result<Message, axum::Error>> + Send>>;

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

// ---------------------------------------------------------------- viewer side

/// The viewer's endpoint (no fixed key: a viewer needs no identity).
static CLIENT: OnceCell<Endpoint> = OnceCell::const_new();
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

async fn client_endpoint() -> Result<&'static Endpoint, String> {
    CLIENT
        .get_or_try_init(|| async { Endpoint::bind(presets::N0).await.map_err(|e| e.to_string()) })
        .await
}

/// Starts the local proxy (once) and tells the webview where it is.
pub async fn proxy() -> Result<ProxyInfo, String> {
    PROXY
        .get_or_try_init(|| async {
            let token: String = {
                let bytes: [u8; 24] = rand::rng().random();
                crate::transfer::hex(&bytes)
            };
            let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0)).await.map_err(|e| e.to_string())?;
            let port = listener.local_addr().map_err(|e| e.to_string())?.port();
            let app = Router::new()
                .route("/iroh/{id}", get(proxy_handler))
                .with_state(Arc::new(token.clone()));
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

#[cfg(test)]
mod tests {
    use super::*;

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
        assert_eq!(crate::transfer::hex(&key.to_bytes()), hex);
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
