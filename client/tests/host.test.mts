/**
 * Protocol tests against the real host: starts `novadesk --server` (debug
 * build, no display needed) on a free port with its own config folder, and
 * talks to it with the same code the viewer uses (secure/channel.ts, transfers.ts).
 *
 *   npm run test:host        (builds the host first; Linux)
 *
 * NOVADESK_BIN overrides the host executable.
 */
import { after, before, test } from 'node:test';
import assert from 'node:assert/strict';
import { spawn, type ChildProcess } from 'node:child_process';
import { createHash, randomBytes } from 'node:crypto';
import { mkdtempSync, readdirSync, readFileSync, rmSync, writeFileSync, mkdirSync, existsSync } from 'node:fs';
import { createServer } from 'node:net';
import { tmpdir } from 'node:os';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';

import { argon2id } from '@noble/hashes/argon2.js';
import { SecureChannel, _requestCodeVector, _testVector } from '../src/secure/channel.ts';
import type { SavedCredential } from '../src/secure/channel.ts';
import { CipherState } from '../src/secure/cipher.ts';
import { TransferClient, type DownloadSink } from '../src/transfers.ts';

const here = dirname(fileURLToPath(import.meta.url));
const BIN = process.env.NOVADESK_BIN ?? join(here, '../src-tauri/target/debug/client');
const PASSWORD = 'prova-host-1234';
const FIXED_PASSWORD = 'password-fissa-5678';

let host: ChildProcess;
let port = 0;
let root = '';
let hostLog = '';

const freePort = () =>
  new Promise<number>(resolve => {
    const srv = createServer();
    srv.listen(0, '127.0.0.1', () => {
      const p = (srv.address() as { port: number }).port;
      srv.close(() => resolve(p));
    });
  });

before(async () => {
  root = mkdtempSync(join(tmpdir(), 'novadesk-host-test-'));
  port = await freePort();
  // Fixed password, as `hash_password` in settings.rs stores it (Argon2 PHC string)
  const salt = randomBytes(16);
  const phc = (b: Uint8Array) => Buffer.from(b).toString('base64').replace(/=+$/, '');
  const hash = argon2id(FIXED_PASSWORD, new Uint8Array(salt), { t: 2, m: 19456, p: 1, dkLen: 32 });
  mkdirSync(join(root, 'config', 'novadesk'), { recursive: true });
  writeFileSync(join(root, 'config', 'novadesk', 'settings.json'), JSON.stringify({
    unattended_password_hash: `$argon2id$v=19$m=19456,t=2,p=1$${phc(salt)}$${phc(hash)}`,
  }));
  const env = { ...process.env, XDG_CONFIG_HOME: join(root, 'config'), XDG_SESSION_TYPE: 'tty' };
  delete env.DISPLAY;
  delete env.WAYLAND_DISPLAY;
  host = spawn(BIN, ['--server', '--port', String(port), '--password', PASSWORD], { env });
  host.stdout?.on('data', d => (hostLog += d));
  host.stderr?.on('data', d => (hostLog += d));
  for (let i = 0; i < 100; i++) {
    if (hostLog.includes('In ascolto')) return;
    await new Promise(r => setTimeout(r, 100));
  }
  throw new Error(`L'host non è partito:\n${hostLog}`);
});

after(() => {
  host?.kill();
  if (root) rmSync(root, { recursive: true, force: true });
});

interface Session {
  ws: WebSocket;
  channel: SecureChannel;
  transfers: TransferClient;
  messages: any[];
  /** Resolves with the first JSON message matching `pred` (also one already received). */
  next(pred: (m: any) => boolean, timeoutMs?: number): Promise<any>;
  closed: Promise<void>;
  /** What the channel asked to remember. */
  credential?: SavedCredential | null;
}

/**
 * Stand-in for decryptWorker.ts (Node has no Web Workers): same protocol, but it
 * starts late and answers after random delays, in order, as a busy worker would,
 * so that messages keep arriving while earlier ones are still being opened.
 */
class FakeDecryptWorker {
  onmessage: ((e: { data: unknown }) => void) | null = null;
  onerror: (() => void) | null = null;
  opened = 0;
  terminated = false;
  private rx: CipherState | null = null;
  private failed = false;
  private chain = Promise.resolve();

  constructor() {
    setTimeout(() => this.reply('up'), 20);
  }

  postMessage(data: ArrayBuffer | { key: Uint8Array; counter: bigint }) {
    this.chain = this.chain
      .then(() => new Promise(r => setTimeout(r, Math.random() * 3)))
      .then(() => {
        if (!(data instanceof ArrayBuffer)) {
          this.rx = new CipherState(data.key, data.counter);
          return;
        }
        if (this.failed || !this.rx) return;
        const opened = this.rx.open(new Uint8Array(data));
        if (!opened) {
          this.failed = true;
          this.reply(null);
          return;
        }
        this.opened++;
        this.reply({ kind: opened[0], payload: opened[1].slice().buffer });
      });
  }

  terminate() {
    this.terminated = true;
  }

  private reply(data: unknown) {
    if (!this.terminated) this.onmessage?.({ data });
  }
}

/** Connects and authenticates; rejects with the host's message if refused. */
function connect(password: string, filesOnly = false, worker?: FakeDecryptWorker, saved?: SavedCredential): Promise<Session> {
  return new Promise((resolve, reject) => {
    const ws = new WebSocket(`ws://127.0.0.1:${port}/ws`);
    ws.binaryType = 'arraybuffer';
    const messages: any[] = [];
    const waiters: { pred: (m: any) => boolean; resolve: (m: any) => void }[] = [];
    let transfers: TransferClient;
    let remembered: SavedCredential | null | undefined;
    const closed = new Promise<void>(r => ws.addEventListener('close', () => r()));
    const channel = new SecureChannel(password, {
      send: d => ws.send(d),
      onReady() {},
      onFrame() {
        channel.sendJson({ type: 'ack' });
      },
      onFile: (id, data) => transfers.handleFile(id, data),
      onJson(m) {
        messages.push(m);
        transfers.handleJson(m);
        for (const w of [...waiters]) {
          if (w.pred(m)) {
            waiters.splice(waiters.indexOf(w), 1);
            w.resolve(m);
          }
        }
        if (m.type === 'auth_result' && m.success) {
          session.credential = remembered;
          resolve(session);
        }
      },
      onFailure: message => reject(new Error(message)),
      onCredential: c => {
        remembered = c;
      },
    }, saved);
    channel.filesOnly = filesOnly;
    if (worker) channel.useWorker(worker as unknown as Worker);
    transfers = new TransferClient(channel, () => ws.bufferedAmount);
    const session: Session = {
      ws,
      channel,
      transfers,
      messages,
      closed,
      next(pred, timeoutMs = 5000) {
        const found = messages.find(pred);
        if (found) return Promise.resolve(found);
        return new Promise((res, rej) => {
          waiters.push({ pred, resolve: res });
          setTimeout(() => rej(new Error('Nessuna risposta dall\'host')), timeoutMs);
        });
      },
    };
    ws.onmessage = e => channel.receive(e.data);
    ws.onclose = () => reject(new Error('connessione chiusa'));
  });
}

/** Opens a raw socket and waits for the host's `hello`. */
async function rawSocket(): Promise<{ ws: WebSocket; closed: Promise<void>; next: () => Promise<any>; hello: any }> {
  const ws = new WebSocket(`ws://127.0.0.1:${port}/ws`);
  const queue: any[] = [];
  let wake: (() => void) | null = null;
  ws.onmessage = e => {
    queue.push(JSON.parse(e.data));
    wake?.();
  };
  const closed = new Promise<void>(r => ws.addEventListener('close', () => r()));
  await new Promise(r => ws.addEventListener('open', r));
  const next = async () => {
    while (!queue.length) await new Promise<void>(r => (wake = r));
    return queue.shift();
  };
  const hello = await next();
  assert.equal(hello.type, 'hello');
  return { ws, closed, next, hello };
}

const sha256 = (data: Uint8Array) => createHash('sha256').update(data).digest('hex');

test('il generatore CPace coincide con quello di Rust', () => {
  // GENERATOR_VECTOR in src-tauri/src/secure.rs
  assert.equal(_testVector(), 'uovhn9Fc5hprmCeZZsbfD2EsmLfdlk4OZbV7MbO1dF4=');
});

test('il codice delle richieste senza password coincide con quello di Rust', () => {
  // request_code_vector in src-tauri/src/secure.rs
  assert.deepEqual(_requestCodeVector(), ['674 308', 'ag+AE4Ok+pI1L1VRQ1Ve2v2ldSx0IDxJtoS08aMT62A=']);
});

test('password errata rifiutata', async () => {
  await assert.rejects(connect('sbagliata'), /Password non valida/);
});

test('senza password: un host senza nessuno davanti non accetta richieste', async () => {
  await assert.rejects(connect(''), /non accetta richieste senza password/);
});

test('i viewer con il vecchio protocollo in chiaro vengono respinti', async () => {
  const { ws, next } = await rawSocket();
  ws.send(JSON.stringify({ type: 'auth', password: PASSWORD }));
  const reply = await next();
  assert.equal(reply.success, false);
  assert.match(reply.message, /non compatibile/);
});

test('un messaggio enorme prima della password chiude la connessione', async () => {
  const { ws, closed } = await rawSocket();
  ws.send('x'.repeat(10_000));
  await closed;
});

test('auth_result con versione, funzioni e monitor; scelta del monitor', async () => {
  const s = await connect(PASSWORD);
  assert.ok(s.channel.verified, 'the host proved the password');
  const auth = s.messages.find(m => m.type === 'auth_result');
  assert.match(auth.version, /^\d+\.\d+\.\d+$/);
  assert.ok(auth.features.includes('files_sha256'));
  assert.ok(auth.features.includes('monitors'));
  assert.ok(auth.monitors.length >= 1);
  // Internet access is off in the test host: the key is there, empty
  assert.ok('internet_id' in auth);
  assert.equal(auth.internet_id, null);
  // The host proves its identity key for this session and its NovaDesk ID
  const key = s.channel.verifyIdentity(auth.identity, auth.device_id);
  assert.match(key ?? '', /^[0-9a-f]{64}$/);
  // Claimed for another NovaDesk ID, or with another key, it does not check out
  assert.equal(s.channel.verifyIdentity(auth.identity, '000-000-000'), null);
  assert.equal(s.channel.verifyIdentity({ ...auth.identity, key: 'ab'.repeat(32) }, auth.device_id), null);
  // A second session gets a different signature for the same key (bound to the session)
  const s2 = await connect(PASSWORD);
  const auth2 = s2.messages.find(m => m.type === 'auth_result');
  assert.equal(s2.channel.verifyIdentity(auth2.identity, auth2.device_id), key);
  assert.notEqual(auth2.identity.sig, auth.identity.sig);
  assert.equal(s2.channel.verifyIdentity(auth.identity, auth.device_id), null);
  s2.ws.close();
  await s2.closed;
  s.channel.sendJson({ type: 'select_monitor', index: 99 });
  const reply = await s.next(m => m.type === 'monitor');
  assert.equal(reply.index, auth.monitor);
  s.ws.close();
  await s.closed;
});

async function fileRoundTrip(s: Session, dir: string) {
  mkdirSync(dir);
  const content = new Uint8Array(randomBytes(700_000)); // più pezzi da 192 KB
  const upload = await s.transfers.upload('prova', {
    dirs: ['cartella'],
    files: [{ rel: 'cartella/dati.bin', size: content.length, read: async (o, l) => content.slice(o, o + l) }],
  }, dir);
  assert.equal(upload.status, 'done', upload.error);
  const saved = join(dir, 'cartella', 'dati.bin');
  assert.equal(sha256(readFileSync(saved)), sha256(content));

  const received: Uint8Array[] = [];
  let hostHash: string | undefined;
  const sink: DownloadSink = {
    mkdirs: async () => {},
    begin: async () => {},
    write: async d => {
      received.push(d);
    },
    end: async (_ok, hash) => {
      hostHash = hash;
    },
  };
  const download = await s.transfers.download('prova', [saved], sink);
  assert.equal(download.status, 'done', download.error);
  const all = Buffer.concat(received);
  assert.equal(sha256(all), sha256(content));
  assert.equal(hostHash, sha256(content));

  // Picked item removed meanwhile: an error, not an empty success
  const missing = await s.transfers.download('prova', [join(dir, 'sparito.bin')], sink);
  assert.equal(missing.status, 'error');
  assert.match(missing.error ?? '', /Non trovato sul PC remoto/);
}

test('file: invio al PC remoto e ricezione con SHA-256', async () => {
  const s = await connect(PASSWORD);
  await fileRoundTrip(s, join(root, 'scambio'));
  s.ws.close();
  await s.closed;
});

test('decifratura in un worker: messaggi e pezzi di file nello stesso ordine', async () => {
  const worker = new FakeDecryptWorker();
  const s = await connect(PASSWORD, false, worker);
  // JSON and file chunks interleaved: any message out of order breaks the transfer
  await fileRoundTrip(s, join(root, 'scambio-worker'));
  assert.ok(worker.opened > 3, `aperti nel worker: ${worker.opened}`);
  // A message that is not authentic still ends the session
  const failure = new Promise<string>(resolve => {
    (s.channel as any).handlers.onFailure = resolve;
  });
  s.channel.receive(new Uint8Array(100).buffer);
  assert.match(await failure, /non autentico/);
  assert.ok(worker.terminated);
  s.ws.close();
  await s.closed;
});

test('password fissa: ricordata, riusata senza scriverla, mai dimenticata per un hello diverso', async () => {
  const s = await connect(FIXED_PASSWORD);
  assert.ok(s.channel.verified);
  assert.ok(s.credential?.key && s.credential.salt);
  s.ws.close();
  await s.closed;
  const again = await connect('', false, undefined, s.credential!);
  assert.ok(again.channel.verified);
  again.ws.close();
  await again.closed;
  // Another salt (password changed there, or another PC): stops, and keeps what was saved
  const other = { ...s.credential!, salt: Buffer.from(randomBytes(16)).toString('base64') };
  let stale = false;
  const channel = new SecureChannel('', {
    send: () => assert.fail('niente va mandato'),
    onReady: () => assert.fail('non deve collegarsi'),
    onJson() {},
    onFrame() {},
    onFailure() {},
    onCredential: () => assert.fail('la password salvata non va toccata'),
    onStaleCredential: () => {
      stale = true;
    },
  }, other);
  const raw = await rawSocket();
  channel.receive(JSON.stringify(raw.hello));
  assert.ok(stale);
  raw.ws.close();
  await raw.closed;
});

test('con la password salvata il viewer non prova mai la password vuota', async () => {
  const sent: any[] = [];
  const raw = await rawSocket();
  const channel = new SecureChannel('', {
    send: d => sent.push(JSON.parse(d as string)), onReady() {}, onJson() {}, onFrame() {}, onFailure() {},
  }, { salt: raw.hello.unattended.salt, key: Buffer.from(randomBytes(32)).toString('base64') });
  channel.receive(JSON.stringify(raw.hello));
  await new Promise(r => setTimeout(r, 50));
  assert.equal(sent.length, 1);
  assert.equal(sent[0].session, null);
  assert.ok(sent[0].unattended);
  raw.ws.close();
  await raw.closed;
});

test('richiesta senza password: senza il codice da confrontare non si entra', async () => {
  const failures: string[] = [];
  const codes: (string | null)[] = [];
  const channel: any = new SecureChannel('', {
    send() {}, onReady: () => assert.fail('non deve collegarsi'), onJson() {}, onFrame() {},
    onFailure: m => failures.push(m), onWaitingApproval: (_t, code) => codes.push(code),
  });
  const tag = new Uint8Array(32).fill(9);
  const keys = { serverTag: tag, c2s: tag, s2c: tag };
  // The state after `pake_confirm`, with a host that knows the exchange's keys
  Object.assign(channel, { state: 'ok', exchanges: { request: { keys } }, requestCode: '123 456' });
  channel.receive(JSON.stringify({ type: 'auth_wait', kind: 'unattended', timeout: 30 }));
  assert.deepEqual(codes, ['123 456']);
  Object.assign(channel, { codeShown: false });
  channel.receive(JSON.stringify({ type: 'pake_ok', tag: Buffer.from(tag).toString('base64') }));
  assert.equal(failures.length, 1);
  assert.match(failures[0], /codice/);
});

test('download: solo i file richiesti e ciò che contengono', async () => {
  const attempt = async (list: object) => {
    const calls: string[] = [];
    let id = 0;
    const client = new TransferClient({ sendJson: (m: any) => { if (m.type === 'download_start') id = m.id; } } as any, () => 0);
    const done = client.download('prova', ['C:\\Utenti\\x\\foto.jpg', '/home/x/Album'], {
      mkdirs: async d => void calls.push(...d),
      begin: async rel => void calls.push(rel),
      write: async () => {},
      end: async () => {},
    });
    client.handleJson({ type: 'download_list', id, ...list });
    client.handleJson({ type: 'download_file', id, index: 0 });
    client.handleJson({ type: 'download_end', id });
    return { status: (await done).status, calls };
  };
  const good = await attempt({ files: [{ rel: 'foto.jpg', size: 0 }, { rel: 'Album/a.txt', size: 0 }], dirs: ['Album'], total: 0 });
  assert.deepEqual(good, { status: 'done', calls: ['Album', 'foto.jpg'] });
  for (const list of [
    { files: [{ rel: 'altro/x.desktop', size: 0 }], dirs: [], total: 0 },
    { files: [{ rel: 'Album/../altro/x', size: 0 }], dirs: [], total: 0 },
    { files: [{ rel: 'foto.jpg', size: 0 }], dirs: ['altro'], total: 0 },
    { files: [{ rel: 'foto.jpg', size: -1 }], dirs: [], total: 0 },
    { files: [{ rel: 7, size: 0 }], dirs: [], total: 0 },
    { files: 'x', dirs: [], total: 0 },
  ]) {
    assert.deepEqual(await attempt(list), { status: 'error', calls: [] });
  }
});

test('molte sottocartelle in blocchi, lettura fallita annullata, chiusura senza attese appese', async () => {
  const s = await connect(PASSWORD);
  const dir = join(root, 'tante');
  mkdirSync(dir);
  const dirs = Array.from({ length: 1200 }, (_, i) => `d/${String(i).padStart(5, '0')}`);
  const many = await s.transfers.upload('cartelle', { dirs, files: [] }, dir);
  assert.equal(many.status, 'done', many.error);
  assert.ok(existsSync(join(dir, 'd', '01199')));
  // The local file goes away half-way: nothing is left on the host
  const broken = await s.transfers.upload('rotto', {
    dirs: [],
    files: [{ rel: 'rotto.bin', size: 200_000, read: async (o, l) => {
      if (o > 0) throw new Error('disco staccato');
      return new Uint8Array(l);
    } }],
  }, dir);
  assert.equal(broken.status, 'error');
  assert.match(broken.error ?? '', /disco staccato/);
  await s.transfers.list(dir);
  assert.deepEqual(readdirSync(dir), ['d']);
  // Session closed during an upload: it ends instead of reading on
  let reads = 0;
  const cut = s.transfers.upload('tagliato', {
    dirs: [],
    files: [{ rel: 'grande.bin', size: 1e9, read: async (_o, l) => {
      if (++reads === 3) s.transfers.dispose();
      return new Uint8Array(l);
    } }],
  }, dir);
  assert.equal((await cut).status, 'error');
  assert.ok(reads < 5);
  s.ws.close();
  await s.closed;
});

test('download: se il disco si riempie il file parziale viene scartato', async () => {
  let id = 0;
  const client = new TransferClient({ sendJson: (m: any) => { if (m.type === 'download_start') id = m.id; } } as any, () => 0);
  const ends: boolean[] = [];
  const done = client.download('prova', ['/x/a'], {
    mkdirs: async () => {},
    begin: async () => {},
    write: async () => { throw new Error('disco pieno'); },
    end: async ok => void ends.push(ok),
  });
  client.handleJson({ type: 'download_list', id, files: [{ rel: 'a', size: 4 }], dirs: [], total: 4 });
  client.handleJson({ type: 'download_file', id, index: 0 });
  client.handleFile(id, new Uint8Array(4));
  client.handleJson({ type: 'download_end', id });
  const t = await done;
  assert.equal(t.status, 'error');
  assert.match(t.error ?? '', /disco pieno/);
  assert.deepEqual(ends, [false]);
});

test('blocco input e oscuramento: risposta chiara dove non sono supportati', async t => {
  if (process.platform === 'win32') return t.skip('su Windows sono supportati');
  const s = await connect(PASSWORD);
  s.channel.sendJson({ type: 'block_input', enabled: true });
  s.channel.sendJson({ type: 'privacy', enabled: true });
  const block = await s.next(m => m.type === 'input_block');
  const privacy = await s.next(m => m.type === 'privacy');
  assert.equal(block.enabled, false);
  assert.match(block.error, /solo con il PC remoto Windows/);
  assert.equal(privacy.enabled, false);
  assert.match(privacy.error, /solo con il PC remoto Windows/);
  s.ws.close();
  await s.closed;
});

test('solo file: niente schermo né comandi dello schermo, i file sì', async () => {
  // Announced before the password: viewers leave older hosts without authenticating
  const raw = await rawSocket();
  assert.equal(raw.hello.files_only, true);
  raw.ws.close();
  await raw.closed;
  const s = await connect(PASSWORD, true);
  const auth = await s.next(m => m.type === 'auth_result');
  assert.equal(auth.mode, 'files');
  assert.ok(auth.features.includes('files_only'));
  const home = await s.transfers.list(null);
  assert.ok(home.path);
  // Commands about the screen get no answer in this session
  s.channel.sendJson({ type: 'select_monitor', index: 0 });
  s.channel.sendJson({ type: 'privacy', enabled: true });
  await assert.rejects(s.next(m => m.type === 'monitor' || m.type === 'privacy', 800));
  s.ws.close();
  await s.closed;

  // A normal session still says so
  const full = await connect(PASSWORD);
  assert.equal((await full.next(m => m.type === 'auth_result')).mode, 'full');
  full.ws.close();
  await full.closed;
});

// Last: it locks this address out for a minute
test('troppi tentativi: indirizzo bloccato, tutto nel registro accessi', async () => {
  for (let i = 0; i < 5; i++) {
    await assert.rejects(connect('ancora-sbagliata'), /Password non valida/);
  }
  await assert.rejects(connect(PASSWORD), /Troppi tentativi/);

  const logFile = join(root, 'config', 'novadesk', 'access-log.json');
  assert.ok(existsSync(logFile), 'registro non salvato');
  const log: any[] = JSON.parse(readFileSync(logFile, 'utf8'));
  const outcomes = new Set(log.map(e => e.outcome));
  assert.ok(outcomes.has('wrong_password') && outcomes.has('locked_out') && outcomes.has('connected'));
  const sessions = log.filter(e => e.outcome === 'connected');
  assert.ok(sessions.every(e => e.end && ['temporary', 'fixed'].includes(e.credential)), 'sessioni senza fine o con la password sbagliata');
  assert.ok(sessions.some(e => e.files_only) && sessions.some(e => !e.files_only), 'sessioni solo file non segnate');
  const wrong = log.filter(e => e.outcome === 'wrong_password').reduce((n, e) => n + e.count, 0);
  assert.equal(wrong, 6);
});

// Keeps a temp file out of the way if a test failed half-way
process.on('exit', () => {
  if (root && existsSync(root)) {
    try {
      writeFileSync(join(root, 'host.log'), hostLog);
    } catch {}
  }
});
