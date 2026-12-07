//! Encrypted, password-authenticated viewer channel.
//!
//! The password is never sent. Viewer and host run CPace (a balanced PAKE) on
//! ristretto255: both derive a generator from the password and exchange
//! ephemeral Diffie-Hellman shares on it, so only someone who knows the
//! password ends up with the same key. A passive eavesdropper learns nothing
//! it could brute-force offline, an active attacker gets one guess per
//! connection (rate-limited by the server), and each session has fresh keys.
//! Key-confirmation tags authenticate both sides; then every message travels
//! encrypted with ChaCha20-Poly1305 (one key and nonce counter per direction).
//!
//! The viewer does not know whether the user typed the temporary password or
//! the unattended one, so it runs one exchange per credential in parallel and
//! the host keeps the one whose confirmation tag checks out.
//!
//! Wire format (JSON text until authenticated, then binary):
//!   host   -> {"type":"hello","protocol":1,"sid":B64,"unattended":{"salt":B64,"m":..,"t":..,"p":..}|null}
//!   viewer -> {"type":"pake_init","session":B64(Y),"unattended":B64(Y)|null}
//!   host   -> {"type":"pake_reply","session":B64(X),"unattended":B64(X)|null}
//!   viewer -> {"type":"pake_confirm","session":B64(tag),"unattended":B64(tag)|null}
//!   host   -> {"type":"pake_ok","tag":B64} or {"type":"auth_result","success":false,...}
//!
//! Access request (no password): the exchange proves nothing about either side, so both
//! screens show a 6-digit code built with commit and reveal, the way Bluetooth and ZRTP
//! do it. The viewer sends `request_commit` = SHA-256 of a random nonce in `pake_init`,
//! the host answers with its own `request_nonce` in `pake_reply`, the viewer reveals
//! its nonce as `request_reveal` in `pake_confirm`. Someone in between has to choose
//! its keys before learning the nonce that settles the code: one chance in a million
//! per attempt. Towards the viewer each attempt is a request the person has to make;
//! towards the host the one in between can see the code before confirming and start
//! over, but host attempts are capped (30 a minute in all), so a million of them take
//! weeks. Before, the code came from the keys alone and the side in the middle could
//! try keys offline until it matched.
//!   then each message is ChaCha20-Poly1305(kind byte + payload), kind 0 = JSON, 1 = JPEG frame,
//!   2 = file content (see transfer.rs), 3/4 = changed areas, 5 = H.264 (see video.rs),
//!   nonce = 64-bit little-endian message counter + 4 zero bytes.
//!
//! The JavaScript side is `client/src/secure/channel.ts`; keep them in sync.

use base64::engine::general_purpose::STANDARD as B64;
use base64::Engine;
use chacha20poly1305::aead::{Aead, KeyInit};
use chacha20poly1305::{ChaCha20Poly1305, Key, Nonce};
use curve25519_dalek::ristretto::{CompressedRistretto, RistrettoPoint};
use curve25519_dalek::scalar::Scalar;
use curve25519_dalek::traits::Identity;
use hkdf::Hkdf;
use hmac::{Hmac, Mac};
use rand_core::{OsRng, RngCore};
use sha2::{Digest, Sha256, Sha512};

pub const PROTOCOL_VERSION: u32 = 1;

/// Message kinds inside the encrypted channel.
pub const KIND_JSON: u8 = 0;
pub const KIND_FRAME: u8 = 1;
pub const KIND_FILE: u8 = 2;
/// Changed areas of the screen, for viewers that asked for them (server.rs, `pack_patches`).
pub const KIND_PATCH: u8 = 3;
/// Changed areas sent smaller than the viewer's picture and stretched over it
/// (server.rs, `pack_stretched`), for viewers that asked for them.
pub const KIND_STRETCH: u8 = 4;
/// H.264 access unit, for viewers that can decode it (video.rs).
pub const KIND_VIDEO: u8 = 5;

/// Which password a credential is: they derive different generators.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum CredentialKind {
    Session,
    Unattended,
    /// No password: an access request that someone at the host must accept
    /// (approval.rs). The exchange still encrypts the channel but proves nothing,
    /// so both sides show a verification code derived from the keys.
    Request,
}

impl CredentialKind {
    fn tag(self) -> &'static [u8] {
        match self {
            CredentialKind::Session => b"session",
            CredentialKind::Unattended => b"unattended",
            CredentialKind::Request => b"request",
        }
    }

    /// Field name in `pake_init`, `pake_reply` and `pake_confirm`.
    pub fn field(self) -> &'static str {
        std::str::from_utf8(self.tag()).unwrap_or("")
    }
}

/// Secret of an access request: public, the same for everyone.
pub fn request_prs() -> Vec<u8> {
    session_prs("")
}

/// Password-derived secret ("PRS" in CPace terms).
/// Temporary password: SHA-512 of the password. Unattended password: the raw
/// Argon2id output, i.e. the hash already stored in the settings (the viewer
/// recomputes it from the salt and parameters sent in `hello`).
pub fn session_prs(password: &str) -> Vec<u8> {
    let mut h = Sha512::new();
    h.update(b"NovaDesk session password v1");
    h.update(password.as_bytes());
    h.finalize().to_vec()
}

fn lv(h: &mut Sha512, data: &[u8]) {
    h.update((data.len() as u32).to_le_bytes());
    h.update(data);
}

fn generator(prs: &[u8], sid: &[u8], kind: CredentialKind) -> RistrettoPoint {
    let mut h = Sha512::new();
    lv(&mut h, b"NovaDesk-CPace-v1");
    lv(&mut h, prs);
    lv(&mut h, sid);
    lv(&mut h, kind.tag());
    let digest: [u8; 64] = h.finalize().into();
    RistrettoPoint::from_uniform_bytes(&digest)
}

fn random_scalar() -> Scalar {
    let mut wide = [0u8; 64];
    OsRng.fill_bytes(&mut wide);
    Scalar::from_bytes_mod_order_wide(&wide)
}

/// Keys derived from one successful exchange.
pub struct SessionKeys {
    confirm_client: [u8; 32],
    confirm_server: [u8; 32],
    pub client_to_server: [u8; 32],
    pub server_to_client: [u8; 32],
    verification: [u8; 32],
    transcript: Vec<u8>,
}

impl SessionKeys {
    fn derive(sid: &[u8], client_share: &[u8; 32], server_share: &[u8; 32], shared: &RistrettoPoint) -> Self {
        let mut transcript = Vec::with_capacity(sid.len() + 64);
        transcript.extend_from_slice(sid);
        transcript.extend_from_slice(client_share);
        transcript.extend_from_slice(server_share);

        let mut h = Sha512::new();
        lv(&mut h, b"NovaDesk-ISK-v1");
        lv(&mut h, &transcript);
        lv(&mut h, shared.compress().as_bytes());
        let isk = h.finalize();

        let hk = Hkdf::<Sha256>::new(Some(sid), &isk);
        let expand = |info: &[u8]| {
            let mut out = [0u8; 32];
            hk.expand(info, &mut out).expect("32 bytes is a valid HKDF length");
            out
        };
        Self {
            confirm_client: expand(b"NovaDesk confirm client"),
            confirm_server: expand(b"NovaDesk confirm server"),
            client_to_server: expand(b"NovaDesk client to server"),
            server_to_client: expand(b"NovaDesk server to client"),
            verification: expand(b"NovaDesk verification code"),
            transcript,
        }
    }

    fn tag(key: &[u8; 32], label: &[u8], transcript: &[u8]) -> [u8; 32] {
        let mut mac = <Hmac<Sha256> as Mac>::new_from_slice(key).expect("HMAC accepts any key length");
        mac.update(label);
        mac.update(transcript);
        mac.finalize().into_bytes().into()
    }

    /// Six digits both sides show for an access request (`123 456`), from the keys and
    /// the nonces of both sides (see the module comment). Same as `requestCode` in channel.ts.
    pub fn request_code(&self, viewer_nonce: &[u8], host_nonce: &[u8]) -> String {
        let mut mac = <Hmac<Sha256> as Mac>::new_from_slice(&self.verification).expect("HMAC accepts any key length");
        mac.update(b"NovaDesk request code v2");
        mac.update(&self.transcript);
        mac.update(viewer_nonce);
        mac.update(host_nonce);
        let out = mac.finalize().into_bytes();
        let n = u32::from_le_bytes(out[..4].try_into().unwrap()) % 1_000_000;
        format!("{:03} {:03}", n / 1000, n % 1000)
    }

    pub fn client_tag(&self) -> [u8; 32] {
        Self::tag(&self.confirm_client, b"client", &self.transcript)
    }

    pub fn server_tag(&self) -> [u8; 32] {
        Self::tag(&self.confirm_server, b"server", &self.transcript)
    }

    /// Constant-time check of the viewer's confirmation tag.
    pub fn verify_client_tag(&self, tag: &[u8]) -> bool {
        let mut mac = <Hmac<Sha256> as Mac>::new_from_slice(&self.confirm_client).expect("HMAC accepts any key length");
        mac.update(b"client");
        mac.update(&self.transcript);
        mac.verify_slice(tag).is_ok()
    }
}

fn decode_point(b64: &str) -> Option<([u8; 32], RistrettoPoint)> {
    let bytes: [u8; 32] = B64.decode(b64).ok()?.try_into().ok()?;
    let point = CompressedRistretto(bytes).decompress()?;
    (point != RistrettoPoint::identity()).then_some((bytes, point))
}

/// Host side of one exchange: answers the viewer's share and derives the keys.
pub struct HostExchange {
    pub server_share_b64: String,
    keys: SessionKeys,
}

impl HostExchange {
    /// `None` if the viewer's share is not a valid non-identity point.
    pub fn respond(prs: &[u8], sid: &[u8], kind: CredentialKind, client_share_b64: &str) -> Option<Self> {
        let (client_share, y) = decode_point(client_share_b64)?;
        let g = generator(prs, sid, kind);
        let x = random_scalar();
        let server_share = (g * x).compress().to_bytes();
        let shared = y * x;
        if shared == RistrettoPoint::identity() {
            return None;
        }
        Some(Self {
            server_share_b64: B64.encode(server_share),
            keys: SessionKeys::derive(sid, &client_share, &server_share, &shared),
        })
    }

    pub fn keys(&self) -> &SessionKeys {
        &self.keys
    }

    pub fn into_keys(self) -> SessionKeys {
        self.keys
    }
}

/// A share that answers no real exchange (e.g. a credential the host lacks):
/// the viewer cannot tell it apart from a real one.
pub fn decoy_share_b64() -> String {
    let p = RistrettoPoint::mul_base(&random_scalar());
    B64.encode(p.compress().as_bytes())
}

/// Length of the nonces of an access request.
pub const REQUEST_NONCE_LEN: usize = 32;

/// What the viewer sends first for an access request: binds it to its nonce.
pub fn request_commitment(nonce: &[u8]) -> [u8; 32] {
    let mut h = Sha256::new();
    h.update(b"NovaDesk request commit v1");
    h.update(nonce);
    h.finalize().into()
}

/// The host's nonce for an access request.
pub fn new_request_nonce() -> [u8; REQUEST_NONCE_LEN] {
    let mut n = [0u8; REQUEST_NONCE_LEN];
    OsRng.fill_bytes(&mut n);
    n
}

pub fn new_session_id() -> [u8; 16] {
    let mut sid = [0u8; 16];
    OsRng.fill_bytes(&mut sid);
    sid
}

/// One direction of the encrypted channel.
pub struct CipherState {
    aead: ChaCha20Poly1305,
    counter: u64,
}

impl CipherState {
    pub fn new(key: &[u8; 32]) -> Self {
        Self { aead: ChaCha20Poly1305::new(Key::from_slice(key)), counter: 0 }
    }

    fn next_nonce(&mut self) -> [u8; 12] {
        let mut nonce = [0u8; 12];
        nonce[..8].copy_from_slice(&self.counter.to_le_bytes());
        self.counter += 1;
        nonce
    }

    pub fn seal(&mut self, kind: u8, payload: &[u8]) -> Vec<u8> {
        let nonce = self.next_nonce();
        let mut plain = Vec::with_capacity(payload.len() + 1);
        plain.push(kind);
        plain.extend_from_slice(payload);
        self.aead
            .encrypt(Nonce::from_slice(&nonce), plain.as_slice())
            .expect("ChaCha20-Poly1305 encryption cannot fail for in-memory buffers")
    }

    /// Returns (kind, payload); `None` if the message was forged, altered or replayed.
    pub fn open(&mut self, sealed: &[u8]) -> Option<(u8, Vec<u8>)> {
        let nonce = self.next_nonce();
        let mut plain = self.aead.decrypt(Nonce::from_slice(&nonce), sealed).ok()?;
        if plain.is_empty() {
            return None;
        }
        let kind = plain.remove(0);
        Some((kind, plain))
    }
}

/// Argon2 parameters and salt of a stored PHC hash, plus the raw hash (the PRS).
pub struct UnattendedSecret {
    pub prs: Vec<u8>,
    pub salt_b64: String,
    pub m_cost: u32,
    pub t_cost: u32,
    pub p_cost: u32,
}

impl UnattendedSecret {
    pub fn from_phc(phc: &str) -> Option<Self> {
        let parsed = argon2::PasswordHash::new(phc).ok()?;
        if parsed.algorithm.as_str() != "argon2id" {
            return None;
        }
        let params = argon2::Params::try_from(&parsed).ok()?;
        let prs = parsed.hash?.as_bytes().to_vec();
        let mut salt_buf = [0u8; 64];
        let salt = parsed.salt?.decode_b64(&mut salt_buf).ok()?;
        Some(Self {
            prs,
            salt_b64: B64.encode(salt),
            m_cost: params.m_cost(),
            t_cost: params.t_cost(),
            p_cost: params.p_cost(),
        })
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// Viewer side, as the JavaScript client does it (used to test the host).
    pub(crate) struct ViewerExchange {
        scalar: Scalar,
        pub share: [u8; 32],
    }

    impl ViewerExchange {
        pub(crate) fn start(prs: &[u8], sid: &[u8], kind: CredentialKind) -> Self {
            let scalar = random_scalar();
            let share = (generator(prs, sid, kind) * scalar).compress().to_bytes();
            Self { scalar, share }
        }

        pub(crate) fn finish(&self, sid: &[u8], server_share_b64: &str) -> Option<SessionKeys> {
            let (server_share, x) = decode_point(server_share_b64)?;
            Some(SessionKeys::derive(sid, &self.share, &server_share, &(x * self.scalar)))
        }
    }

    #[test]
    fn same_password_gives_same_keys() {
        let sid = new_session_id();
        let prs = session_prs("abc123");
        let viewer = ViewerExchange::start(&prs, &sid, CredentialKind::Session);
        let host = HostExchange::respond(&prs, &sid, CredentialKind::Session, &B64.encode(viewer.share)).unwrap();
        let vk = viewer.finish(&sid, &host.server_share_b64).unwrap();
        assert!(host.keys().verify_client_tag(&vk.client_tag()));
        assert_eq!(vk.server_tag(), host.keys().server_tag());

        let mut to_host = CipherState::new(&vk.client_to_server);
        let mut host_in = CipherState::new(&host.keys().client_to_server);
        let sealed = to_host.seal(KIND_JSON, b"{\"type\":\"ack\"}");
        assert_eq!(host_in.open(&sealed), Some((KIND_JSON, b"{\"type\":\"ack\"}".to_vec())));
        // Replaying the same message fails (the counter moved on)
        assert_eq!(host_in.open(&sealed), None);
    }

    #[test]
    fn wrong_password_or_kind_fails() {
        let sid = new_session_id();
        let viewer = ViewerExchange::start(&session_prs("sbagliata"), &sid, CredentialKind::Session);
        let host = HostExchange::respond(&session_prs("abc123"), &sid, CredentialKind::Session, &B64.encode(viewer.share)).unwrap();
        let vk = viewer.finish(&sid, &host.server_share_b64).unwrap();
        assert!(!host.keys().verify_client_tag(&vk.client_tag()));

        let prs = session_prs("abc123");
        let viewer = ViewerExchange::start(&prs, &sid, CredentialKind::Unattended);
        let host = HostExchange::respond(&prs, &sid, CredentialKind::Session, &B64.encode(viewer.share)).unwrap();
        let vk = viewer.finish(&sid, &host.server_share_b64).unwrap();
        assert!(!host.keys().verify_client_tag(&vk.client_tag()));
    }

    #[test]
    fn request_exchange_and_verification_code() {
        let sid = new_session_id();
        let prs = request_prs();
        let viewer = ViewerExchange::start(&prs, &sid, CredentialKind::Request);
        let host = HostExchange::respond(&prs, &sid, CredentialKind::Request, &B64.encode(viewer.share)).unwrap();
        let vk = viewer.finish(&sid, &host.server_share_b64).unwrap();
        assert!(host.keys().verify_client_tag(&vk.client_tag()));
        let (vn, hn) = ([1u8; REQUEST_NONCE_LEN], new_request_nonce());
        let code = vk.request_code(&vn, &hn);
        assert_eq!(code, host.keys().request_code(&vn, &hn));
        assert!(code.len() == 7 && code.as_bytes()[3] == b' ');
        // Another nonce from either side gives another code
        assert_ne!(code, vk.request_code(&[2u8; REQUEST_NONCE_LEN], &hn));
        assert_ne!(request_commitment(&vn), request_commitment(&[2u8; REQUEST_NONCE_LEN]));
        // A request does not pass for a temporary password, even an empty one
        let host = HostExchange::respond(&prs, &sid, CredentialKind::Session, &B64.encode(viewer.share)).unwrap();
        let vk = viewer.finish(&sid, &host.server_share_b64).unwrap();
        assert!(!host.keys().verify_client_tag(&vk.client_tag()));
    }

    /// Same inputs as `requestCodeVector` in channel.ts: both sides must agree.
    #[test]
    fn request_code_vector() {
        let keys = SessionKeys::derive(&[7u8; 16], &[3u8; 32], &[4u8; 32], &RistrettoPoint::mul_base(&Scalar::from(5u8)));
        let code = keys.request_code(&[1u8; 32], &[2u8; 32]);
        let commit = B64.encode(request_commitment(&[1u8; 32]));
        assert_eq!((code.as_str(), commit.as_str()), ("674 308", "ag+AE4Ok+pI1L1VRQ1Ve2v2ldSx0IDxJtoS08aMT62A="));
    }

    #[test]
    fn rejects_invalid_shares() {
        let sid = new_session_id();
        let prs = session_prs("abc123");
        let identity = B64.encode(RistrettoPoint::identity().compress().as_bytes());
        assert!(HostExchange::respond(&prs, &sid, CredentialKind::Session, &identity).is_none());
        assert!(HostExchange::respond(&prs, &sid, CredentialKind::Session, "non-base64!").is_none());
        assert!(HostExchange::respond(&prs, &sid, CredentialKind::Session, &B64.encode([0xffu8; 32])).is_none());
    }

    #[test]
    fn unattended_prs_is_the_argon2_output() {
        let mut s = crate::settings::Settings::default();
        s.set_unattended_password(Some("password-fissa-123")).unwrap();
        let secret = UnattendedSecret::from_phc(s.unattended_password_hash.as_deref().unwrap()).unwrap();
        let salt = B64.decode(&secret.salt_b64).unwrap();
        let params = argon2::Params::new(secret.m_cost, secret.t_cost, secret.p_cost, Some(secret.prs.len())).unwrap();
        let mut out = vec![0u8; secret.prs.len()];
        argon2::Argon2::new(argon2::Algorithm::Argon2id, argon2::Version::V0x13, params)
            .hash_password_into(b"password-fissa-123", &salt, &mut out)
            .unwrap();
        assert_eq!(out, secret.prs);
    }

    /// Fixed vector shared with the JavaScript client (`client/tests/host.test.mts`):
    /// both sides must derive the same generator from the same password.
    pub(crate) const GENERATOR_VECTOR: &str = "uovhn9Fc5hprmCeZZsbfD2EsmLfdlk4OZbV7MbO1dF4=";

    #[test]
    fn generator_vector() {
        let g = generator(&session_prs("abc123"), &[7u8; 16], CredentialKind::Session);
        let y = Scalar::from_bytes_mod_order([3u8; 32]);
        assert_eq!(B64.encode((g * y).compress().as_bytes()), GENERATOR_VECTOR);
    }
}
