/**
 * File transfer, viewer side. The protocol is described in
 * `src-tauri/src/transfer.rs`; this module knows nothing about where files
 * come from or end up: uploads read from an `UploadSource`, downloads write
 * to a `DownloadSink` (local folder in the app, browser download on the web).
 */
import type { SecureChannel } from './secure/channel';

export const CHUNK_SIZE = 64 * 1024;
/** Upload pauses while this much is still queued on the WebSocket, checked every 20 ms:
 *  2 MiB keeps a LAN at ~100 MB/s (256 KiB held it near 13). Over the Internet the
 *  local proxy empties the WebSocket into the QUIC stream at once, so a smaller value
 *  would not shorten the queue there. */
const MAX_BUFFERED = 2 * 1024 * 1024;
/** Folders created with one message. */
const MKDIRS_BLOCK = 500;

export interface FsEntry {
  name: string;
  dir: boolean;
  size: number;
  /** Seconds since the Unix epoch, 0 if unknown. */
  modified: number;
}

export interface FsListing {
  path: string;
  parent: string | null;
  entries: FsEntry[];
  places: { name: string; path: string }[];
}

export interface UploadFile {
  /** Path relative to the target folder, with `/`. */
  rel: string;
  size: number;
  read(offset: number, length: number): Promise<Uint8Array>;
}

export interface UploadSource {
  files: UploadFile[];
  /** Folders to create, empty ones included. */
  dirs: string[];
}

export interface DownloadSink {
  mkdirs(dirs: string[]): Promise<void>;
  begin(rel: string, size: number): Promise<void>;
  write(data: Uint8Array): Promise<void>;
  /** Current file complete (`ok`) or to discard. `sha256`: the host's digest of
   *  the file, to check what was written (absent from older hosts). */
  end(ok: boolean, sha256?: string): Promise<void>;
}

export type TransferStatus = 'running' | 'done' | 'error' | 'cancelled';

export interface Transfer {
  id: number;
  direction: 'up' | 'down';
  label: string;
  total: number;
  done: number;
  files: number;
  status: TransferStatus;
  error?: string;
  started: number;
}

interface Waiter {
  match(msg: any): boolean;
  resolve(msg: any): void;
}

interface ActiveDownload {
  transfer: Transfer;
  sink: DownloadSink;
  /** Names of the items asked for: the host may only send these and what is inside them. */
  names: Set<string>;
  files: { rel: string; size: number }[];
  /** Writes happen in order, one after the other. */
  queue: Promise<void>;
  open: boolean;
  /** Host's SHA-256 of the file being received, once it has all been sent. */
  sha256?: string;
  errors: string[];
  /** Largest total accepted: the host's announced size is checked against it. */
  maxTotal?: number;
  resolve(): void;
}

export class TransferClient {
  private waiters: Waiter[] = [];
  private nextId = 1;
  private transfers: Transfer[] = [];
  private downloads = new Map<number, ActiveDownload>();
  private cancelled = new Set<number>();
  private listeners = new Set<(t: Transfer[]) => void>();
  private disposed = false;

  constructor(private channel: SecureChannel, private bufferedAmount: () => number) {}

  /** Feed JSON messages of the channel; returns true if it was a transfer message. */
  handleJson(msg: any): boolean {
    const type: string = msg?.type ?? '';
    if (!/^(fs_|upload_|download_)/.test(type)) return false;
    for (const w of [...this.waiters]) {
      if (w.match(msg)) {
        this.waiters.splice(this.waiters.indexOf(w), 1);
        w.resolve(msg);
      }
    }
    if (type.startsWith('download_')) this.onDownloadMessage(msg);
    return true;
  }

  /** Feed file chunks of the channel. */
  handleFile(id: number, data: Uint8Array) {
    const d = this.downloads.get(id);
    if (!d || !d.open) return;
    const copy = data.slice();
    d.transfer.done += copy.length;
    d.queue = d.queue.then(() => d.sink.write(copy));
    this.changed();
  }

  subscribe(listener: (t: Transfer[]) => void): () => void {
    this.listeners.add(listener);
    listener(this.transfers);
    return () => this.listeners.delete(listener);
  }

  /** Session over: whatever is still running is lost. */
  dispose() {
    this.disposed = true;
    for (const t of this.transfers) {
      if (t.status === 'running') {
        t.status = 'error';
        t.error = 'Connessione chiusa';
      }
    }
    for (const d of this.downloads.values()) {
      d.queue.catch(() => {}).then(() => (d.open ? d.sink.end(false) : undefined)).catch(() => {});
      d.resolve();
    }
    this.downloads.clear();
    // Whoever waits for an answer of the host stops: `upload` leaves its loop
    for (const w of this.waiters.splice(0)) w.resolve({ type: 'fs_error', error: 'Connessione chiusa' });
    this.changed();
    this.listeners.clear();
  }

  clearFinished() {
    this.transfers = this.transfers.filter(t => t.status === 'running');
    this.changed();
  }

  private changed() {
    const snapshot = this.transfers.map(t => ({ ...t }));
    this.listeners.forEach(l => l(snapshot));
  }

  private wait(match: (m: any) => boolean): Promise<any> {
    return new Promise(resolve => this.waiters.push({ match, resolve }));
  }

  private async request(msg: object): Promise<any> {
    if (this.disposed) throw new Error('Connessione chiusa');
    const req = this.nextId++;
    const reply = this.wait(m => m.req === req);
    this.channel.sendJson({ ...msg, req });
    const r = await reply;
    if (r.type === 'fs_error') throw new Error(r.error);
    return r;
  }

  list(path: string | null): Promise<FsListing> {
    return this.request({ type: 'fs_list', path });
  }

  async mkdir(path: string): Promise<void> {
    await this.request({ type: 'fs_mkdir', path });
  }

  /** Fresh host folder for files about to be pasted there. */
  async pasteDir(): Promise<string> {
    return (await this.request({ type: 'fs_paste_dir' })).path;
  }

  /** Puts host files on the host's clipboard. */
  async pasteSet(paths: string[]): Promise<void> {
    await this.request({ type: 'fs_paste_set', paths });
  }

  cancel(id: number) {
    const t = this.transfers.find(x => x.id === id);
    if (!t || t.status !== 'running') return;
    this.cancelled.add(id);
    if (t.direction === 'down') {
      this.channel.sendJson({ type: 'download_cancel', id });
      this.finishDownload(id, 'cancelled');
    }
  }

  private newTransfer(direction: 'up' | 'down', label: string): Transfer {
    const t: Transfer = { id: this.nextId++, direction, label, total: 0, done: 0, files: 0, status: 'running', started: Date.now() };
    this.transfers.push(t);
    this.changed();
    return t;
  }

  /** Sends files to `dir` on the host (absolute path or `@desktop`). Resolves when done. */
  async upload(label: string, source: UploadSource, dir: string): Promise<Transfer> {
    const t = this.newTransfer('up', label);
    t.total = source.files.reduce((s, f) => s + f.size, 0);
    t.files = source.files.length;
    this.changed();
    try {
      // In blocks: the host closes the connection on a message over 2 MiB
      for (let i = 0; i < source.dirs.length; i += MKDIRS_BLOCK) {
        if (this.cancelled.has(t.id)) break;
        await this.request({ type: 'fs_mkdirs', dir, rels: source.dirs.slice(i, i + MKDIRS_BLOCK) });
      }
      for (const file of source.files) {
        if (this.cancelled.has(t.id)) break;
        const fid = this.nextId++;
        this.channel.sendJson({ type: 'upload_start', id: fid, dir, name: file.rel, size: file.size });
        const result = this.wait(m => (m.type === 'upload_done' || m.type === 'upload_error') && m.id === fid);
        let failed: string | null = null;
        result.then(r => { if (r.type !== 'upload_done') failed = String(r.error); });
        for (let offset = 0; offset < file.size && !failed; offset += CHUNK_SIZE) {
          if (this.cancelled.has(t.id)) break;
          // `bufferedAmount` never goes back to 0 once the socket is closed
          while (!this.disposed && this.bufferedAmount() > MAX_BUFFERED) await new Promise(r => setTimeout(r, 20));
          if (this.disposed) break;
          let data: Uint8Array;
          try {
            data = await file.read(offset, Math.min(CHUNK_SIZE, file.size - offset));
          } catch (e) {
            // The host drops the part it has
            this.channel.sendJson({ type: 'upload_cancel', id: fid });
            throw e;
          }
          this.channel.sendFile(fid, data);
          t.done += data.length;
          this.changed();
        }
        if (this.cancelled.has(t.id)) {
          this.channel.sendJson({ type: 'upload_cancel', id: fid });
          break;
        }
        if (!failed) this.channel.sendJson({ type: 'upload_end', id: fid });
        const r = await result;
        if (r.type !== 'upload_done') throw new Error(`${file.rel}: ${r.error}`);
      }
      t.status = this.cancelled.has(t.id) ? 'cancelled' : 'done';
    } catch (e) {
      t.status = 'error';
      t.error = e instanceof Error ? e.message : String(e);
    }
    this.changed();
    return t;
  }

  /** Receives host paths (files or folders) into `sink`. Resolves when done.
   *  `maxTotal`: stops if the host lists more bytes than that (downloads nobody asked for). */
  download(label: string, paths: string[], sink: DownloadSink, maxTotal?: number): Promise<Transfer> {
    const t = this.newTransfer('down', label);
    return new Promise(resolve => {
      this.downloads.set(t.id, {
        transfer: t, sink, names: new Set(paths.map(baseName)), files: [], queue: Promise.resolve(), open: false, errors: [], maxTotal,
        resolve: () => resolve(t),
      });
      this.channel.sendJson({ type: 'download_start', id: t.id, paths });
    });
  }

  private onDownloadMessage(msg: any) {
    const d = this.downloads.get(msg.id);
    if (!d) return;
    const refuse = (error: string) => {
      this.channel.sendJson({ type: 'download_cancel', id: msg.id });
      d.errors.push(error);
      this.finishDownload(msg.id, 'error');
    };
    const closeCurrent = () => {
      if (d.open) {
        d.open = false;
        const sha256 = d.sha256;
        d.sha256 = undefined;
        // A broken file is reported, the others still arrive
        d.queue = d.queue
          .then(() => d.sink.end(true, sha256))
          .catch(e => {
            d.errors.push(e instanceof Error ? e.message : String(e));
            // A write that failed (disk full) skipped `end`: closes the file, drops the part
            return d.sink.end(false).catch(() => {});
          });
      }
    };
    switch (msg.type) {
      case 'download_list':
        // The files' own sizes count too: each one is written up to the size given for it
        if (d.maxTotal !== undefined && !(typeof msg.total === 'number' && msg.total <= d.maxTotal
          && Array.isArray(msg.files) && msg.files.reduce((n: number, f: any) => n + (Number.isFinite(f?.size) && f.size >= 0 ? f.size : Infinity), 0) <= d.maxTotal)) {
          refuse('Il PC remoto manda più dati di quanti ne aveva annunciati');
          break;
        }
        // Asked for `foto.jpg`, a hostile host could list `.config/autostart/x.desktop`
        if (!validList(msg, d.names)) {
          refuse('Il PC remoto ha mandato file diversi da quelli richiesti: trasferimento interrotto');
          break;
        }
        d.files = msg.files;
        d.transfer.total = msg.total;
        d.transfer.files = msg.files.length;
        d.queue = d.queue.then(() => d.sink.mkdirs(msg.dirs));
        this.changed();
        break;
      case 'download_file': {
        closeCurrent();
        const f = Number.isInteger(msg.index) ? d.files[msg.index] : undefined;
        if (!f) {
          refuse('Risposta del PC remoto non valida');
          break;
        }
        d.open = true;
        d.queue = d.queue.then(() => d.sink.begin(f.rel, f.size));
        break;
      }
      case 'download_file_done':
        if (typeof msg.sha256 === 'string') d.sha256 = msg.sha256;
        break;
      case 'download_skip':
        closeCurrent();
        d.errors.push(String(msg.error));
        break;
      case 'download_end':
        closeCurrent();
        if (msg.error) d.errors.push(String(msg.error));
        this.finishDownload(msg.id, d.errors.length ? 'error' : 'done');
        break;
    }
  }

  private finishDownload(id: number, status: TransferStatus) {
    const d = this.downloads.get(id);
    if (!d) return;
    this.downloads.delete(id);
    if (d.open) {
      d.open = false;
      d.queue = d.queue.catch(() => {}).then(() => d.sink.end(false)).catch(() => {});
    }
    d.queue
      .then(() => {
        // Writes end after the host's last message: their errors are known only now
        d.transfer.status = status === 'done' && d.errors.length ? 'error' : status;
        if (d.errors.length) d.transfer.error = d.errors.join('\n');
      })
      .catch(e => {
        d.transfer.status = 'error';
        d.transfer.error = e instanceof Error ? e.message : String(e);
      })
      .finally(() => {
        this.changed();
        d.resolve();
      });
  }
}

/** A `download_list` with only the items in `names` and what is inside them. The host
 *  starts each `rel` with the name of the item asked for (transfer.rs, `collect`). */
function validList(msg: any, names: Set<string>): boolean {
  const asked = (rel: unknown) => {
    if (typeof rel !== 'string') return false;
    const parts = rel.split(/[\\/]/);
    return names.has(parts[0]) && !parts.includes('..');
  };
  return Array.isArray(msg.files) && Array.isArray(msg.dirs) && Number.isSafeInteger(msg.total) && msg.total >= 0
    && msg.files.every((f: any) => asked(f?.rel) && Number.isSafeInteger(f.size) && f.size >= 0)
    && msg.dirs.every(asked);
}

/** Upload source from browser `File`s (file picker, drag and drop, web client). */
export function filesSource(files: { file: File; rel: string }[], dirs: string[] = []): UploadSource {
  return {
    dirs,
    files: files.map(({ file, rel }) => ({
      rel,
      size: file.size,
      read: async (offset, length) => new Uint8Array(await file.slice(offset, offset + length).arrayBuffer()),
    })),
  };
}

/** Files and folders dropped on the page, folders walked recursively. */
export async function droppedFiles(items: DataTransferItemList): Promise<{ files: { file: File; rel: string }[]; dirs: string[] }> {
  const files: { file: File; rel: string }[] = [];
  const dirs: string[] = [];
  const walk = async (entry: FileSystemEntry, rel: string): Promise<void> => {
    if (entry.isFile) {
      const file = await new Promise<File>((res, rej) => (entry as FileSystemFileEntry).file(res, rej));
      files.push({ file, rel });
    } else if (entry.isDirectory) {
      dirs.push(rel);
      const reader = (entry as FileSystemDirectoryEntry).createReader();
      // readEntries returns the children in batches
      for (;;) {
        const batch = await new Promise<FileSystemEntry[]>((res, rej) => reader.readEntries(res, rej));
        if (!batch.length) break;
        for (const child of batch) await walk(child, `${rel}/${child.name}`);
      }
    }
  };
  const entries = Array.from(items).map(i => i.webkitGetAsEntry()).filter((e): e is FileSystemEntry => !!e);
  for (const entry of entries) await walk(entry, entry.name);
  return { files, dirs };
}

/** Download sink of the browser: each file is saved through a download link. */
export function browserSink(): DownloadSink {
  let name = '';
  let parts: Uint8Array[] = [];
  return {
    mkdirs: async () => {},
    begin: async rel => {
      name = rel.replace(/\//g, '_');
      parts = [];
    },
    write: async data => {
      parts.push(data);
    },
    end: async ok => {
      if (!ok) return;
      const url = URL.createObjectURL(new Blob(parts as BlobPart[]));
      const a = document.createElement('a');
      a.href = url;
      a.download = name;
      a.click();
      setTimeout(() => URL.revokeObjectURL(url), 60_000);
      parts = [];
    },
  };
}

/** Joins with the separator the folder already uses (`\` on Windows). */
export function joinPath(dir: string, name: string): string {
  const sep = dir.includes('\\') && !dir.includes('/') ? '\\' : '/';
  return dir.endsWith(sep) ? dir + name : dir + sep + name;
}

export function baseName(path: string): string {
  return path.split(/[\\/]/).filter(Boolean).pop() ?? path;
}

export function formatSize(bytes: number): string {
  if (bytes < 1024) return `${bytes} B`;
  const units = ['KB', 'MB', 'GB', 'TB'];
  let v = bytes / 1024;
  let i = 0;
  while (v >= 1024 && i < units.length - 1) {
    v /= 1024;
    i++;
  }
  return `${v < 10 ? v.toFixed(1) : Math.round(v)} ${units[i]}`;
}
