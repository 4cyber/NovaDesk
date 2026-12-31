/**
 * Viewer side of the encrypted, password-authenticated channel (CPace on
 * ristretto255 + ChaCha20-Poly1305). The host side and the wire format are
 * described in `src-tauri/src/secure.rs`; keep the two in sync.
 *
 * Pure JavaScript (noble libraries) on purpose: the browser client is served
 * over plain http://, where WebCrypto (`crypto.subtle`) is not available.
 * Used by the app and by the browser client (`static/novadesk-web.js`).
 */
import { ed25519, ristretto255, ristretto255_hasher } from '@noble/curves/ed25519.js';
import { bytesToNumberLE } from '@noble/curves/utils.js';
import { sha256, sha512 } from '@noble/hashes/sha2.js';
import { hkdf } from '@noble/hashes/hkdf.js';
import { hmac } from '@noble/hashes/hmac.js';
import { argon2idAsync } from '@noble/hashes/argon2.js';
import { concatBytes, randomBytes, utf8ToBytes } from '@noble/hashes/utils.js';
import { CipherState } from './cipher.ts';

export const PROTOCOL_VERSION = 1;
const KIND_JSON = 0;
const KIND_FRAME = 1;
const KIND_FILE = 2;
const KIND_PATCH = 3;
const KIND_STRETCH = 4;
const KIND_VIDEO = 5;

type Point = InstanceType<typeof ristretto255.Point>;
/** `request`: no password, someone at the host must accept (see approval.rs). */
type Kind = 'session' | 'unattended' | 'request';
const KINDS: Kind[] = ['session', 'unattended', 'request'];

/**
 * A host's fixed (unattended) password, remembered to reconnect without typing
 * it. Stored derived: the Argon2id output for the host's salt, never the
 * password itself. It still opens that host, so it must stay on this device.
 */
export interface SavedCredential {
  salt: string;
  key: string;
}

export interface ChannelHandlers {
  /** Sends a raw WebSocket message. */
  send(data: string | Uint8Array): void;
  /** Authenticated: from now on everything is encrypted. */
  onReady(): void;
  onJson(msg: any): void;
  onFrame(jpeg: Uint8Array): void;
  /** Changed areas of the picture, for viewers that asked for them (`set_quality` with `patches`). */
  onPatch?(payload: Uint8Array): void;
  /** Changed areas sent smaller than the picture, to stretch over it (`set_quality` with `stretch`). */
  onStretch?(payload: Uint8Array): void;
  /** H.264 access unit, for viewers that can decode it (`set_quality` with `video`, see videoStream.ts). */
  onVideo?(payload: Uint8Array): void;
  /** File content of a transfer (see src-tauri/src/transfer.rs). */
  onFile?(id: number, data: Uint8Array): void;
  /** Someone at the host must accept (within `timeout` seconds). `code`: the
   *  verification code of a request without password, shown on both screens. */
  onWaitingApproval?(timeout: number, code: string | null): void;
  /** Wrong password, locked out, outdated host, tampering... The socket should be closed. */
  onFailure(message: string): void;
  /** Authenticated with the fixed password: to remember. */
  onCredential?(credential: SavedCredential | null): void;
  /** The saved password does not fit this host (`onFailure` follows): ask for it. */
  onStaleCredential?(): void;
}

const enc = (s: string) => utf8ToBytes(s);
const toB64 = (b: Uint8Array) => btoa(String.fromCharCode(...b));
const fromB64 = (s: string) => Uint8Array.from(atob(s), c => c.charCodeAt(0));

function lv(data: Uint8Array): Uint8Array {
  const len = new Uint8Array(4);
  new DataView(len.buffer).setUint32(0, data.length, true);
  return concatBytes(len, data);
}

function sessionPrs(password: string): Uint8Array {
  return sha512(concatBytes(enc('NovaDesk session password v1'), enc(password)));
}

function generator(prs: Uint8Array, sid: Uint8Array, kind: Kind): Point {
  const digest = sha512(concatBytes(lv(enc('NovaDesk-CPace-v1')), lv(prs), lv(sid), lv(enc(kind))));
  return ristretto255_hasher.deriveToCurve!(digest) as Point;
}

function randomScalar(): bigint {
  const n = ristretto255.Point.Fn.ORDER;
  let s = 0n;
  while (s === 0n) s = bytesToNumberLE(randomBytes(64)) % n;
  return s;
}

interface Keys {
  clientTag: Uint8Array;
  serverTag: Uint8Array;
  c2s: Uint8Array;
  s2c: Uint8Array;
  /** Key of the access request code, and what it is computed over. */
  verification: Uint8Array;
  transcript: Uint8Array;
}

/** Six digits shown on both sides for an access request, `123 456`: same as
 *  `SessionKeys::request_code` in secure.rs (commit and reveal, see there). */
function requestCode(keys: Keys, viewerNonce: Uint8Array, hostNonce: Uint8Array): string {
  const mac = hmac(sha256, keys.verification, concatBytes(enc('NovaDesk request code v2'), keys.transcript, viewerNonce, hostNonce));
  const n = new DataView(mac.buffer, mac.byteOffset, 4).getUint32(0, true) % 1_000_000;
  return `${String(Math.floor(n / 1000)).padStart(3, '0')} ${String(n % 1000).padStart(3, '0')}`;
}

/** What the viewer sends first for an access request: `request_commitment` in secure.rs. */
function requestCommitment(nonce: Uint8Array): Uint8Array {
  return sha256(concatBytes(enc('NovaDesk request commit v1'), nonce));
}

function deriveKeys(sid: Uint8Array, clientShare: Uint8Array, serverShare: Uint8Array, shared: Point): Keys {
  const transcript = concatBytes(sid, clientShare, serverShare);
  const isk = sha512(concatBytes(lv(enc('NovaDesk-ISK-v1')), lv(transcript), lv(shared.toBytes())));
  const expand = (info: string) => hkdf(sha256, isk, sid, enc(info), 32);
  return {
    clientTag: hmac(sha256, expand('NovaDesk confirm client'), concatBytes(enc('client'), transcript)),
    serverTag: hmac(sha256, expand('NovaDesk confirm server'), concatBytes(enc('server'), transcript)),
    c2s: expand('NovaDesk client to server'),
    s2c: expand('NovaDesk server to client'),
    verification: expand('NovaDesk verification code'),
    transcript,
  };
}

class Exchange {
  private scalar = randomScalar();
  readonly share: Uint8Array;
  keys: Keys | null = null;

  constructor(prs: Uint8Array, private sid: Uint8Array, kind: Kind) {
    this.share = generator(prs, sid, kind).multiply(this.scalar).toBytes();
  }

  finish(serverShareB64: string): Keys | null {
    try {
      const serverShare = fromB64(serverShareB64);
      const x = ristretto255.Point.fromBytes(serverShare);
      const shared = x.multiply(this.scalar);
      if (x.equals(ristretto255.Point.ZERO) || shared.equals(ristretto255.Point.ZERO)) return null;
      this.keys = deriveKeys(this.sid, this.share, serverShare, shared);
      return this.keys;
    } catch {
      return null;
    }
  }
}

/**
 * The host picks the Argon2id parameters: a fake host could ask for gigabytes
 * of memory and freeze this device. Limits well above what the host uses
 * (`Argon2::default()`: 19 MiB, t = 2, p = 1, 32 bytes).
 */
function argon2ParamsOk(u: any): boolean {
  const int = (v: unknown, min: number, max: number) => Number.isInteger(v) && (v as number) >= min && (v as number) <= max;
  return typeof u.salt === 'string' && u.salt.length <= 128
    && int(u.m, 8, 256 * 1024) && int(u.t, 1, 10) && int(u.p, 1, 4) && int(u.len, 16, 64);
}

function sameBytes(a: Uint8Array, b: Uint8Array): boolean {
  if (a.length !== b.length) return false;
  let diff = 0;
  for (let i = 0; i < a.length; i++) diff |= a[i] ^ b[i];
  return diff === 0;
}

/** A message received while earlier ones are still being opened by the worker. */
type Pending = { text: string } | { opened: [number, Uint8Array] | null | undefined };

/** What the decryption worker (decryptWorker.ts) answers: 'up' once started, then
 *  each message opened, in order, or `null` for one that is not authentic. */
type WorkerReply = 'up' | { kind: number; payload: ArrayBuffer } | null;

export class SecureChannel {
  private state: 'hello' | 'deriving' | 'reply' | 'ok' | 'ready' | 'failed' = 'hello';
  private sid = new Uint8Array();
  private exchanges: Partial<Record<Kind, Exchange>> = {};
  private tx: CipherState | null = null;
  private rx: CipherState | null = null;
  private credential: SavedCredential | null = null;
  /** The host's confirmation tag: unique to this session, the host signs it (`verifyIdentity`). */
  private binding: Uint8Array | null = null;
  /** The host proved it knows a password (`session` or `unattended`); false for an
   *  access request, where nothing proves who the host is (the code can be matched by
   *  someone in between, see secure.rs). */
  verified = false;
  /** Access request: nonce committed to in `pake_init`, and the code shown on both screens. */
  private requestNonce: Uint8Array | null = null;
  private requestCode: string | null = null;
  /** The host said it is asking whoever sits there: the code has been shown here. */
  private codeShown = false;
  /** Ask for file transfer only (no screen, no input); set before the first message. */
  filesOnly = false;
  /** Opens the host's messages off the main thread, see `useWorker`. */
  private worker: Worker | null = null;
  private workerUp = false;
  /** The receiving cipher state now lives in the worker. */
  private workerRx = false;
  /** In order of arrival, while any message is in the worker: handled from the front. */
  private queue: Pending[] = [];

  /** `saved` is used only when no password is typed. */
  constructor(private password: string, private handlers: ChannelHandlers, private saved?: SavedCredential) {}

  get ready(): boolean {
    return this.state === 'ready';
  }

  /**
   * Decrypt the host's binary messages in `worker` (decryptWorker.ts), off the
   * main thread; call before the first message. Handlers still run on this
   * thread, in the order the messages came. Until the worker is up, or if it
   * cannot start, messages are opened here as without it.
   */
  useWorker(worker: Worker): void {
    this.worker = worker;
    worker.onmessage = (e: MessageEvent<WorkerReply>) => this.fromWorker(e.data);
    worker.onerror = () => {
      const inUse = this.workerRx;
      this.stopWorker();
      // Messages it took are lost, and with them the order of the nonces
      if (inUse) this.fail('Errore nella decifratura dei dati: connessione interrotta');
    };
  }

  /** Stops the worker, if any. Whatever is received afterwards is ignored. */
  close(): void {
    this.state = 'failed';
    this.queue = [];
    this.stopWorker();
  }

  /** Feed every message received on the WebSocket. */
  receive(data: string | ArrayBuffer): void {
    if (this.state === 'failed') return;
    if (this.queue.length > 0) {
      // Earlier messages are still in the worker: this one waits its turn
      if (typeof data === 'string') this.queue.push({ text: data });
      else this.toWorker(data);
      return;
    }
    if (typeof data !== 'string') {
      if (this.state !== 'ready' || !this.rx) return;
      if (this.workerRx) this.toWorker(data);
      else this.dispatch(this.rx.open(new Uint8Array(data)));
      return;
    }
    this.receiveText(data);
  }

  private toWorker(data: ArrayBuffer) {
    this.queue.push({ opened: undefined });
    this.worker!.postMessage(data, [data]);
  }

  private fromWorker(reply: WorkerReply) {
    if (reply === 'up') {
      this.workerUp = true;
      this.handOver();
      return;
    }
    // Answers come in the order the messages went (none waits once failed: `fail` empties the queue)
    const item = this.queue.find(p => 'opened' in p && p.opened === undefined);
    if (!item) return;
    (item as { opened: [number, Uint8Array] | null }).opened = reply ? [reply.kind, new Uint8Array(reply.payload)] : null;
    while (this.queue.length > 0) {
      const head = this.queue[0];
      if ('opened' in head && head.opened === undefined) return;
      this.queue.shift();
      if ('text' in head) this.receiveText(head.text);
      else this.dispatch(head.opened!);
    }
  }

  /** From now on the worker opens the binary messages, continuing the nonce counter. */
  private handOver() {
    if (!this.worker || !this.workerUp || this.workerRx || this.state !== 'ready' || !this.rx) return;
    this.worker.postMessage({ key: this.rx.key, counter: this.rx.next });
    this.workerRx = true;
  }

  private stopWorker() {
    this.worker?.terminate();
    this.worker = null;
    this.workerRx = false;
  }

  private dispatch(opened: [number, Uint8Array] | null) {
    if (!opened) {
      this.fail('Messaggio non autentico: connessione interrotta');
      return;
    }
    const [kind, payload] = opened;
    if (kind === KIND_FRAME) {
      this.handlers.onFrame(payload);
    } else if (kind === KIND_PATCH && payload.length >= 1) {
      this.handlers.onPatch?.(payload);
    } else if (kind === KIND_STRETCH && payload.length >= 1) {
      this.handlers.onStretch?.(payload);
    } else if (kind === KIND_VIDEO) {
      this.handlers.onVideo?.(payload);
    } else if (kind === KIND_FILE && payload.length >= 4) {
      const id = new DataView(payload.buffer, payload.byteOffset, 4).getUint32(0, true);
      this.handlers.onFile?.(id, payload.subarray(4));
    } else if (kind === KIND_JSON) {
      try {
        this.handlers.onJson(JSON.parse(new TextDecoder().decode(payload)));
      } catch {
        // Malformed JSON from an authenticated host: ignore
      }
    }
  }

  private receiveText(data: string) {
    let msg: any;
    try {
      msg = JSON.parse(data);
    } catch {
      return;
    }
    if (msg.type === 'auth_result' && msg.success === false) {
      this.fail(msg.message || 'Accesso negato');
      return;
    }
    if (msg.type === 'auth_wait' && this.state === 'ok') {
      // Which exchange this is, is known here: `msg.kind` is not authenticated, and someone
      // in between could change it so that the code to compare never shows up
      if (this.exchanges.request) {
        if (!this.requestCode) {
          this.fail('Risposta del PC remoto non valida');
          return;
        }
        this.codeShown = true;
      }
      this.handlers.onWaitingApproval?.(typeof msg.timeout === 'number' ? msg.timeout : 30, this.requestCode);
      return;
    }
    if (this.state === 'hello' && msg.type === 'hello') {
      void this.start(msg);
    } else if (this.state === 'reply' && msg.type === 'pake_reply') {
      this.confirm(msg);
    } else if (this.state === 'ok' && msg.type === 'pake_ok') {
      this.verifyHost(msg);
    }
  }

  /** The host's identity key (64 hex characters, its Internet ID) if `auth_result.identity`
   *  proves it holds that key in this very session for the NovaDesk ID `deviceId`;
   *  `null` otherwise (older hosts send no proof). Same message as `identity_message`
   *  in server.rs. A saved PC is recognized only by this key: anyone on the LAN can
   *  announce someone else's NovaDesk ID. */
  verifyIdentity(proof: unknown, deviceId: string): string | null {
    if (this.state !== 'ready' || !this.binding || !proof || typeof proof !== 'object') return null;
    const { key, sig } = proof as { key?: unknown; sig?: unknown };
    if (typeof key !== 'string' || typeof sig !== 'string' || !/^[0-9a-f]{64}$/.test(key)) return null;
    try {
      const keyBytes = Uint8Array.from(key.match(/../g)!, h => parseInt(h, 16));
      const message = concatBytes(enc('NovaDesk identity v1\0'), this.binding, enc(deviceId));
      return ed25519.verify(fromB64(sig), message, keyBytes) ? key : null;
    } catch {
      return null;
    }
  }

  sendJson(msg: object): void {
    if (this.state !== 'ready' || !this.tx) return;
    this.handlers.send(this.tx.seal(KIND_JSON, enc(JSON.stringify(msg))));
  }

  /** Sends a chunk of a file being uploaded. */
  sendFile(id: number, data: Uint8Array): void {
    if (this.state !== 'ready' || !this.tx) return;
    const payload = new Uint8Array(4 + data.length);
    new DataView(payload.buffer).setUint32(0, id, true);
    payload.set(data, 4);
    this.handlers.send(this.tx.seal(KIND_FILE, payload));
  }

  private fail(message: string) {
    if (this.state === 'failed') return;
    this.state = 'failed';
    this.queue = [];
    this.stopWorker();
    this.handlers.onFailure(message);
  }

  private async start(hello: any) {
    if (hello.protocol !== PROTOCOL_VERSION) {
      this.fail('Versione di NovaDesk diversa sul PC remoto: aggiorna entrambi');
      return;
    }
    this.state = 'deriving';
    try {
      this.sid = fromB64(hello.sid);
      if (this.filesOnly && hello.files_only !== true) {
        // Older hosts would start capturing the screen anyway
        this.fail('Il PC remoto ha una versione di NovaDesk senza il solo trasferimento file: aggiornala, o collegati normalmente');
        return;
      }
      if (!this.password && !this.saved) {
        // No password at all: ask whoever sits at the host
        if (hello.request !== true) {
          this.fail('Il PC remoto non accetta richieste senza password: inserisci la password');
          return;
        }
        this.exchanges.request = new Exchange(sessionPrs(''), this.sid, 'request');
        this.requestNonce = randomBytes(32);
        this.state = 'reply';
        this.handlers.send(JSON.stringify({
          type: 'pake_init',
          session: null,
          unattended: null,
          request: toB64(this.exchanges.request.share),
          request_commit: toB64(requestCommitment(this.requestNonce)),
          ...this.mode(),
        }));
        return;
      }
      const u = hello.unattended;
      const useSaved = !this.password && !!this.saved;
      // Only secrets the user really has: an exchange with an empty password would accept
      // any host, since everybody knows it
      if (!useSaved) this.exchanges.session = new Exchange(sessionPrs(this.password), this.sid, 'session');
      if (useSaved && this.saved!.salt !== u?.salt) {
        // Changed or removed on the host, or another PC answers here: nothing proves
        // which one (`hello` is in clear), so the saved password is not forgotten
        this.handlers.onStaleCredential?.();
        this.fail('La password fissa salvata non vale più per questo PC: scrivi la password e riprova');
        return;
      }
      if (u) {
        if (!argon2ParamsOk(u)) {
          this.fail('Parametri della password del PC remoto non validi');
          return;
        }
        // Same Argon2id computation that produced the hash stored on the host
        const prs = useSaved
          ? fromB64(this.saved!.key)
          : await argon2idAsync(enc(this.password), fromB64(u.salt), {
            t: u.t, m: u.m, p: u.p, dkLen: u.len, asyncTick: 10,
          });
        this.credential = { salt: u.salt, key: toB64(prs) };
        this.exchanges.unattended = new Exchange(prs, this.sid, 'unattended');
      }
    } catch {
      this.fail('Risposta del PC remoto non valida');
      return;
    }
    if (this.state !== 'deriving') return;
    this.state = 'reply';
    this.handlers.send(JSON.stringify({
      type: 'pake_init',
      session: this.exchanges.session ? toB64(this.exchanges.session.share) : null,
      unattended: this.exchanges.unattended ? toB64(this.exchanges.unattended.share) : null,
      ...this.mode(),
    }));
  }

  private mode() {
    return this.filesOnly ? { mode: 'files' } : {};
  }

  private confirm(reply: any) {
    let reveal: string | null = null;
    if (this.exchanges.request && this.requestNonce) {
      // Hosts before the 6-digit code send no nonce: their 4 digits could be matched by
      // someone in between, so no request without password goes to them
      let hostNonce: Uint8Array | null = null;
      try {
        hostNonce = typeof reply.request_nonce === 'string' ? fromB64(reply.request_nonce) : null;
      } catch { /* invalid */ }
      if (!hostNonce || hostNonce.length !== 32) {
        this.fail('Il PC remoto ha una versione di NovaDesk vecchia: aggiornalo, oppure collegati con la password');
        return;
      }
      const keys = typeof reply.request === 'string' ? this.exchanges.request.finish(reply.request) : null;
      if (keys) this.requestCode = requestCode(keys, this.requestNonce, hostNonce);
      reveal = toB64(this.requestNonce);
    }
    const tags: Partial<Record<Kind, string>> = {};
    for (const kind of KINDS) {
      const ex = this.exchanges[kind];
      const share = reply[kind];
      if (ex && typeof share === 'string') {
        const keys = ex.finish(share);
        if (keys) tags[kind] = toB64(keys.clientTag);
      }
    }
    this.state = 'ok';
    this.handlers.send(JSON.stringify({
      type: 'pake_confirm',
      session: tags.session ?? null,
      unattended: tags.unattended ?? null,
      request: tags.request ?? null,
      ...(reveal ? { request_reveal: reveal } : {}),
    }));
  }

  private verifyHost(ok: any) {
    let tag: Uint8Array;
    try {
      tag = fromB64(ok.tag);
    } catch {
      this.fail('Risposta del PC remoto non valida');
      return;
    }
    // The host proves it knows the password too: this rules out an impostor in between
    const kind = KINDS
      .find(k => { const keys = this.exchanges[k]?.keys; return keys && sameBytes(keys.serverTag, tag); });
    const keys = kind && this.exchanges[kind]!.keys;
    if (!keys) {
      this.fail('Il PC remoto non ha dimostrato di conoscere la password: connessione interrotta');
      return;
    }
    if (kind === 'request' && !this.codeShown) {
      // Accepted without the wait every host announces: nobody could compare the code
      this.fail('Il PC remoto ha accettato senza far confrontare il codice: connessione interrotta');
      return;
    }
    if (kind === 'unattended' && this.credential) this.handlers.onCredential?.(this.credential);
    this.verified = kind !== 'request';
    this.binding = tag;
    this.tx = new CipherState(keys.c2s);
    this.rx = new CipherState(keys.s2c);
    this.exchanges = {};
    this.state = 'ready';
    this.handOver();
    this.handlers.onReady();
  }
}

/** Test hook: same inputs as `request_code_vector` in secure.rs. */
export function _requestCodeVector(): [string, string] {
  const shared = ristretto255.Point.BASE.multiply(5n);
  const keys = deriveKeys(new Uint8Array(16).fill(7), new Uint8Array(32).fill(3), new Uint8Array(32).fill(4), shared);
  return [requestCode(keys, new Uint8Array(32).fill(1), new Uint8Array(32).fill(2)), toB64(requestCommitment(new Uint8Array(32).fill(1)))];
}

/** Test hook: the generator for fixed inputs, compared with the Rust side. */
export function _testVector(): string {
  const g = generator(sessionPrs('abc123'), new Uint8Array(16).fill(7), 'session');
  const y = bytesToNumberLE(new Uint8Array(32).fill(3)) % ristretto255.Point.Fn.ORDER;
  return toB64(g.multiply(y).toBytes());
}
