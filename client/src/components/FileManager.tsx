import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { ANDROID_APP } from '../androidApp';
import type { ChangeEvent, DragEvent, FC, KeyboardEvent, MouseEvent, ReactNode } from 'react';
import {
  ArrowDown, ArrowLeft, ArrowRight, ArrowUp, Download, Eye, EyeOff, File as FileIcon, Folder, FolderPlus,
  LoaderCircle, Monitor, RefreshCw, Upload, X, Laptop
} from 'lucide-react';
import {
  TransferClient, baseName, browserSink, droppedFiles, filesSource, formatSize, joinPath
} from '../transfers';
import type { FsListing, Transfer } from '../transfers';
import { localList, localMkdir, localSink, localSource } from '../localFiles';

const IS_TOUCH = typeof window !== 'undefined' && ('ontouchstart' in window || navigator.maxTouchPoints > 0);

interface Backend {
  list(path: string | null): Promise<FsListing>;
  mkdir(path: string): Promise<void>;
}

function formatDate(seconds: number): string {
  if (!seconds) return '';
  return new Date(seconds * 1000).toLocaleString('it-IT', {
    day: '2-digit', month: '2-digit', year: '2-digit', hour: '2-digit', minute: '2-digit',
  });
}

function describe(paths: string[]): string {
  return paths.length === 1 ? baseName(paths[0]) : `${paths.length} elementi`;
}

/** One side of the file manager: a folder of this PC or of the remote one. */
function usePane(backend: Backend) {
  const [listing, setListing] = useState<FsListing | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [loading, setLoading] = useState(false);
  const [selected, setSelected] = useState<string[]>([]);

  // Folder shown now, and the last one asked for: an answer that comes late is dropped
  const currentRef = useRef<string | null>(null);
  const askedRef = useRef(0);
  const open = useCallback(async (path: string | null) => {
    const asked = ++askedRef.current;
    setLoading(true);
    try {
      const next = await backend.list(path);
      if (asked !== askedRef.current) return;
      currentRef.current = next.path;
      setListing(next);
      setError(null);
      setSelected([]);
    } catch (e) {
      if (asked === askedRef.current) setError(e instanceof Error ? e.message : String(e));
    } finally {
      if (asked === askedRef.current) setLoading(false);
    }
  }, [backend]);
  /** Shows what a transfer changed in `path`, unless another folder is open by now. */
  const reload = useCallback((path: string) => {
    if (currentRef.current === path) void open(path);
  }, [open]);

  return { backend, listing, error, loading, selected, setSelected, open, reload };
}

type PaneState = ReturnType<typeof usePane>;

interface PaneProps {
  title: string;
  icon: ReactNode;
  pane: PaneState;
  onDrop?: (e: DragEvent<HTMLDivElement>) => void;
  onToast: (msg: string, type?: 'info' | 'success' | 'warning') => void;
}

const Pane: FC<PaneProps> = ({ title, icon, pane, onDrop, onToast }) => {
  const { listing, error, loading, selected, setSelected, open } = pane;
  const anchorRef = useRef<number | null>(null);
  const [newFolder, setNewFolder] = useState<string | null>(null);
  const [editPath, setEditPath] = useState<string | null>(null);
  const [showHidden, setShowHidden] = useState(false);
  const [dragOver, setDragOver] = useState(false);
  // Dot files (settings folders on Linux) clutter the list: hidden unless asked
  const entries = (listing?.entries ?? []).filter(en => showHidden || !en.name.startsWith('.'));

  const pathOf = (name: string) => joinPath(listing!.path, name);

  const select = (e: MouseEvent, index: number) => {
    const path = pathOf(entries[index].name);
    if (IS_TOUCH) {
      // Touch: folders open with a tap, files toggle
      if (entries[index].dir) void open(path);
      else setSelected(s => (s.includes(path) ? s.filter(p => p !== path) : [...s, path]));
      return;
    }
    if (e.shiftKey && anchorRef.current !== null) {
      const [a, b] = [anchorRef.current, index].sort((x, y) => x - y);
      setSelected(entries.slice(a, b + 1).map(en => pathOf(en.name)));
      return;
    }
    anchorRef.current = index;
    if (e.ctrlKey || e.metaKey) {
      setSelected(s => (s.includes(path) ? s.filter(p => p !== path) : [...s, path]));
    } else {
      setSelected([path]);
    }
  };

  const createFolder = async (e: KeyboardEvent<HTMLInputElement>) => {
    if (e.key === 'Escape') setNewFolder(null);
    if (e.key !== 'Enter' || !listing) return;
    const name = (newFolder ?? '').trim();
    setNewFolder(null);
    if (!name) return;
    try {
      await pane.backend.mkdir(pathOf(name));
      await open(listing.path);
    } catch (err) {
      onToast(err instanceof Error ? err.message : String(err), 'warning');
    }
  };

  return (
    <section className="fm-pane">
      <div className="fm-pane-head">
        {icon}
        <strong>{title}</strong>
        {loading && <LoaderCircle size={14} className="spin" />}
      </div>

      <div className="fm-toolbar">
        <select
          className="fm-places"
          value=""
          aria-label="Vai a"
          onChange={(e: ChangeEvent<HTMLSelectElement>) => e.target.value && void open(e.target.value)}
        >
          <option value="" disabled>Vai a…</option>
          {listing?.places.map(p => <option key={p.path} value={p.path}>{p.name}</option>)}
        </select>
        <button className="icon-btn" title="Cartella superiore" disabled={!listing?.parent} onClick={() => listing?.parent && void open(listing.parent)}>
          <ArrowUp size={16} />
        </button>
        <button className="icon-btn" title="Aggiorna" onClick={() => void open(listing?.path ?? null)}>
          <RefreshCw size={16} />
        </button>
        <button className="icon-btn" title="Nuova cartella" disabled={!listing} onClick={() => setNewFolder('')}>
          <FolderPlus size={16} />
        </button>
        <button
          className={`icon-btn${showHidden ? ' active' : ''}`}
          title={showHidden ? 'Nascondi i file nascosti' : 'Mostra i file nascosti'}
          onClick={() => setShowHidden(v => !v)}
        >
          {showHidden ? <Eye size={16} /> : <EyeOff size={16} />}
        </button>
      </div>

      {editPath !== null ? (
        <input
          className="fm-path-input mono"
          autoFocus
          value={editPath}
          onChange={e => setEditPath(e.target.value)}
          onKeyDown={e => {
            if (e.key === 'Escape') setEditPath(null);
            if (e.key === 'Enter') {
              const path = editPath.trim();
              setEditPath(null);
              if (path) void open(path);
            }
          }}
          onBlur={() => setEditPath(null)}
        />
      ) : (
        // Right to left: a long path is cut at the start, the current folder stays visible
        <div className="fm-path mono" title="Clic per scrivere un percorso" onClick={() => listing && setEditPath(listing.path)}>
          <bdi>{listing?.path ?? '…'}</bdi>
        </div>
      )}

      <div
        className={`fm-list${dragOver ? ' drag-over' : ''}`}
        onDragOver={onDrop ? (e) => { e.preventDefault(); setDragOver(true); } : undefined}
        onDragLeave={onDrop ? () => setDragOver(false) : undefined}
        onDrop={onDrop ? (e) => { e.preventDefault(); setDragOver(false); onDrop(e); } : undefined}
        onClick={(e) => { if (e.target === e.currentTarget) setSelected([]); }}
      >
        {newFolder !== null && (
          <div className="fm-row editing">
            <Folder size={16} />
            <input
              className="fm-rename"
              autoFocus
              placeholder="Nome della cartella, poi Invio"
              value={newFolder}
              onChange={e => setNewFolder(e.target.value)}
              onKeyDown={createFolder}
              onBlur={() => setNewFolder(null)}
            />
          </div>
        )}
        {error ? (
          <div className="fm-empty">{error}</div>
        ) : entries.length === 0 && listing ? (
          <div className="fm-empty">Cartella vuota</div>
        ) : (
          entries.map((en, i) => {
            const path = listing ? pathOf(en.name) : en.name;
            return (
              <div
                key={en.name}
                className={`fm-row${selected.includes(path) ? ' selected' : ''}`}
                onClick={(e) => select(e, i)}
                onDoubleClick={() => en.dir && void open(path)}
                title={en.name}
              >
                {en.dir ? <Folder size={16} className="fm-icon dir" /> : <FileIcon size={16} className="fm-icon" />}
                <span className="fm-name">{en.name}</span>
                <span className="fm-size">{en.dir ? '' : formatSize(en.size)}</span>
                <span className="fm-date">{formatDate(en.modified)}</span>
              </div>
            );
          })
        )}
      </div>
    </section>
  );
};

const TransferRow: FC<{ t: Transfer; onCancel(): void }> = ({ t, onCancel }) => {
  const pct = t.total > 0 ? Math.min(100, (t.done / t.total) * 100) : t.status === 'done' ? 100 : 0;
  const secs = (Date.now() - t.started) / 1000;
  const status = {
    running: secs > 1 ? `${formatSize(t.done / secs)}/s` : '',
    done: 'Completato',
    error: 'Errore',
    cancelled: 'Annullato',
  }[t.status];
  return (
    <div className={`fm-transfer ${t.status}`} title={t.error}>
      {t.direction === 'up' ? <ArrowUp size={14} /> : <ArrowDown size={14} />}
      <span className="fm-transfer-name">{t.label}</span>
      <div className="fm-progress"><div style={{ width: `${pct}%` }} /></div>
      <span className="fm-transfer-size">{formatSize(t.done)} / {formatSize(t.total)}</span>
      <span className="fm-transfer-status">{status}</span>
      {t.status === 'running' ? (
        <button className="icon-btn" title="Annulla" onClick={onCancel}><X size={14} /></button>
      ) : <span className="fm-transfer-spacer" />}
    </div>
  );
};

interface FileManagerProps {
  client: TransferClient;
  /** Desktop app: this PC's side and its disk. */
  hasLocal: boolean;
  onClose(): void;
  onToast: (msg: string, type?: 'info' | 'success' | 'warning') => void;
  /** Current remote folder: files dropped on the window go there. */
  onRemoteDir(path: string | null): void;
  /** Connection for files only: the header names the PC and closing disconnects. */
  remoteLabel?: string;
}

export const FileManager: FC<FileManagerProps> = ({ client, hasLocal, onClose, onToast, onRemoteDir, remoteLabel }) => {
  const remoteBackend = useMemo<Backend>(() => ({ list: p => client.list(p), mkdir: p => client.mkdir(p) }), [client]);
  const localBackend = useMemo<Backend>(() => ({ list: localList, mkdir: localMkdir }), []);
  const remote = usePane(remoteBackend);
  const local = usePane(localBackend);
  const [transfers, setTransfers] = useState<Transfer[]>([]);
  const fileInputRef = useRef<HTMLInputElement | null>(null);

  useEffect(() => client.subscribe(setTransfers), [client]);
  useEffect(() => {
    void remote.open(null);
    if (hasLocal) void local.open(null);
    // Only on opening
  }, []);
  useEffect(() => {
    onRemoteDir(remote.listing?.path ?? null);
    return () => onRemoteDir(null);
  }, [remote.listing?.path, onRemoteDir]);

  const report = (t: Transfer, what: string) => {
    if (t.status === 'error') onToast(t.error ?? 'Trasferimento non riuscito', 'warning');
    else if (t.status === 'done') onToast(what, 'success');
  };

  const send = async () => {
    const dir = remote.listing?.path;
    if (!dir || local.selected.length === 0) return;
    const paths = local.selected;
    try {
      const t = await client.upload(describe(paths), await localSource(paths), dir);
      report(t, 'Invio completato');
    } catch (e) {
      onToast(e instanceof Error ? e.message : String(e), 'warning');
    }
    remote.reload(dir);
  };

  const receive = async () => {
    const paths = remote.selected;
    if (paths.length === 0) return;
    if (hasLocal) {
      const dir = local.listing?.path;
      if (!dir) return;
      report(await client.download(describe(paths), paths, localSink(dir)), 'Ricezione completata');
      local.reload(dir);
    } else {
      report(await client.download(describe(paths), paths, browserSink()), 'Download completato');
    }
  };

  const uploadFiles = async (label: string, files: { file: File; rel: string }[], dirs: string[] = []) => {
    const dir = remote.listing?.path;
    if (!dir || files.length + dirs.length === 0) return;
    report(await client.upload(label, filesSource(files, dirs), dir), 'Caricamento completato');
    remote.reload(dir);
  };

  const pick = (e: ChangeEvent<HTMLInputElement>) => {
    const files = Array.from(e.target.files ?? []);
    e.target.value = '';
    void uploadFiles(files.length === 1 ? files[0].name : `${files.length} file`, files.map(file => ({ file, rel: file.name })));
  };

  const dropOnRemote = async (e: DragEvent<HTMLDivElement>) => {
    const { files, dirs } = await droppedFiles(e.dataTransfer.items);
    void uploadFiles(files.length === 1 && !dirs.length ? files[0].rel : `${files.length} file`, files, dirs);
  };

  const finished = transfers.some(t => t.status !== 'running');

  return (
    <div className="fm">
      <header className="fm-head">
        <h2>Trasferimento file{remoteLabel && <span className="fm-head-host mono"><i> · </i>{remoteLabel}</span>}</h2>
        {remoteLabel ? (
          <button className="btn btn-secondary btn-sm" onClick={onClose}>Disconnetti</button>
        ) : (
          <button className="icon-btn" title="Chiudi" aria-label="Chiudi" onClick={onClose}><X size={18} /></button>
        )}
      </header>

      <div className={`fm-body${hasLocal ? '' : ' single'}`}>
        {hasLocal && (
          <Pane title="Questo PC" icon={<Laptop size={16} />} pane={local} onToast={onToast} />
        )}

        {hasLocal ? (
          <div className="fm-actions">
            <button className="btn btn-primary btn-sm" disabled={!local.selected.length || !remote.listing} onClick={send} title="Invia la selezione al PC remoto">
              <span>Invia</span><ArrowRight size={15} />
            </button>
            <button className="btn btn-secondary btn-sm" disabled={!remote.selected.length || !local.listing} onClick={receive} title="Ricevi la selezione in questo PC">
              <ArrowLeft size={15} /><span>Ricevi</span>
            </button>
          </div>
        ) : (
          <div className="fm-actions row">
            <input ref={fileInputRef} type="file" multiple hidden onChange={pick} />
            <button className="btn btn-primary btn-sm" disabled={!remote.listing} onClick={() => fileInputRef.current?.click()}>
              <Upload size={15} /><span>Carica</span>
            </button>
            {ANDROID_APP ? (
              // The webview drops downloads made by the page: it said "completato" and saved nothing
              <span className="fm-note">Dal telefono per ora si possono solo inviare file.</span>
            ) : (
              <button className="btn btn-secondary btn-sm" disabled={!remote.selected.length} onClick={receive}>
                <Download size={15} /><span>Scarica</span>
              </button>
            )}
          </div>
        )}

        <Pane title="PC remoto" icon={<Monitor size={16} />} pane={remote} onToast={onToast} onDrop={hasLocal ? undefined : dropOnRemote} />
      </div>

      {transfers.length > 0 && (
        <footer className="fm-transfers">
          <div className="fm-transfers-head">
            <span>Trasferimenti</span>
            {finished && <button className="web-link" onClick={() => client.clearFinished()}>Pulisci</button>}
          </div>
          {transfers.slice().reverse().map(t => <TransferRow key={t.id} t={t} onCancel={() => client.cancel(t.id)} />)}
        </footer>
      )}
    </div>
  );
};
