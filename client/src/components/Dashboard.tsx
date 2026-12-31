import { useState, useEffect, useRef } from 'react';
import { onBack } from '../androidApp';
import type { FC, FormEvent, MouseEvent } from 'react';
import { invoke } from '@tauri-apps/api/core';
import { getVersion } from '@tauri-apps/api/app';
import { compareVersions } from '../changelog';
import {
  Copy, Check, RefreshCw, Globe, ArrowRight, Trash2, Monitor, Smartphone, Clock, Plug, LockKeyhole,
  Download, LoaderCircle, Wifi, Star, Pencil, Plus, BookUser, FolderOpen, Sparkles, X, ScanQrCode
} from 'lucide-react';
import { SavedDevice, LocalHostConfig } from '../types';
import type { SavedCredential } from '../secure/channel';
import { lanAddressOf, lanReachable, loadDevices, storeDevices } from '../devices';
import { Header } from './Header';
import { Settings } from './Settings';
import { ActiveSessions } from './ActiveSessions';
import { INTERNET_PORT, parseConnectLink, parseInternetId, shortInternetId } from '../internetId';
import { LOCAL_PORT } from '../channel';

const IN_TAURI = typeof window !== 'undefined' && '__TAURI_INTERNALS__' in window;
/** The mobile app is a viewer only: no host server, settings, updates or mDNS there. */
const MOBILE_APP = IN_TAURI && /Android|iPhone|iPad/i.test(navigator.userAgent);
const DESKTOP_APP = IN_TAURI && !MOBILE_APP;
/** Last version this app ran as: a newer one means it was just updated. */
const SEEN_VERSION_KEY = 'novadesk-seen-version';
const UPDATE_CHECK_INTERVAL = 6 * 60 * 60 * 1000;

const LAN_POLL_INTERVAL = 3000;

interface PasswordPromptTarget {
  host: string;
  port: number;
  filesOnly: boolean;
  name?: string;
  /** How the PC is called in the dialog. */
  label: string;
}

/** Password of the PC about to be reached; an empty one sends an access request instead. */
const PasswordPrompt: FC<{ target: PasswordPromptTarget; onCancel(): void; onConnect(password: string): void }> = ({ target, onCancel, onConnect }) => {
  const [password, setPassword] = useState('');
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => { if (e.key === 'Escape') onCancel(); };
    window.addEventListener('keydown', onKey);
    const offBack = onBack(onCancel);
    return () => {
      window.removeEventListener('keydown', onKey);
      offBack();
    };
  }, []);
  const submit = (e: FormEvent) => {
    e.preventDefault();
    if (password) onConnect(password);
  };
  return (
    <div className="modal-backdrop" onMouseDown={(e) => { if (e.target === e.currentTarget) onCancel(); }}>
      <form className="modal password-prompt" role="dialog" aria-modal="true" aria-labelledby="password-prompt-title" onSubmit={submit}>
        <div className="modal-head">
          <h2 id="password-prompt-title">{target.filesOnly ? 'File di ' : 'Connetti a '}{target.label}</h2>
          <button type="button" className="icon-btn" aria-label="Chiudi" onClick={onCancel}>
            <X size={18} />
          </button>
        </div>
        <div className="modal-body">
          <div className="input-group">
            <label htmlFor="prompt-password">Password</label>
            <input
              id="prompt-password"
              type="password"
              className="input"
              placeholder="Temporanea o fissa"
              enterKeyHint="go"
              autoFocus
              autoComplete="off"
              value={password}
              onChange={(e) => setPassword(e.target.value)}
            />
            <p className="password-prompt-hint">È la password mostrata da NovaDesk su quel PC.</p>
          </div>
          <div className="password-prompt-actions">
            <button
              type="button"
              className="btn btn-secondary"
              title="Senza password: chi è davanti a quel PC deve accettare"
              onClick={() => onConnect('')}
            >
              Chiedi di accettare
            </button>
            <button type="submit" className="btn btn-primary" disabled={!password}>
              <span>Connetti</span>
              <ArrowRight size={16} />
            </button>
          </div>
        </div>
      </form>
    </div>
  );
};

/** A NovaDesk host announced on the local network (mDNS). */
interface LanDevice {
  id: string;
  name: string;
  host: string;
  port: number;
  os: string;
}

const OS_LABEL: Record<string, string> = { linux: 'Linux', windows: 'Windows', macos: 'macOS' };

interface UpdateInfo {
  version: string;
  current_version: string;
  notes?: string | null;
}

interface DashboardProps {
  /** `record`: the saved device, when it is reached by another route (its Internet ID). */
  onConnect: (
    host: string,
    port: number,
    password: string,
    credential?: SavedCredential,
    record?: { host: string; port: number },
    filesOnly?: boolean,
    addressFailed?: boolean,
    /** The host must prove this identity key (the saved PC `record`, seen elsewhere). */
    expectedIdentity?: string,
  ) => void;
  /** Opens asking the password of this saved PC (the remembered one no longer works). */
  askPassword?: { host: string; port: number; filesOnly: boolean } | null;
  onToast: (msg: string, type?: 'info' | 'success' | 'warning') => void;
}

function formatId(id: string): string {
  return /\d/.test(id) ? id.replace(/-/g, ' ') : '··· ··· ···';
}

/** "host", "host:port" or a pasted URL; the port defaults to 7860. */
function parseAddress(raw: string): { host: string; port: number } | null {
  const internetId = parseInternetId(raw);
  if (internetId) return { host: internetId, port: INTERNET_PORT };
  const cleaned = raw.trim().replace(/^(http|https|ws|wss):\/\//i, '').replace(/\/.*$/, '');
  if (!cleaned) return null;
  const [host, p] = cleaned.split(':');
  if (!host) return null;
  return { host, port: p ? parseInt(p, 10) || 7860 : 7860 };
}

function timeAgo(ts?: number): string {
  if (!ts) return 'mai collegato';
  const s = Math.round((Date.now() - ts) / 1000);
  if (s < 60) return 'adesso';
  const m = Math.round(s / 60);
  if (m < 60) return `${m} min fa`;
  const h = Math.round(m / 60);
  if (h < 24) return `${h} h fa`;
  const d = Math.round(h / 24);
  return d === 1 ? 'ieri' : `${d} giorni fa`;
}

/** Copy button that briefly turns into a check mark. */
const CopyButton: FC<{ text: string; label: string; onToast: DashboardProps['onToast'] }> = ({ text, label, onToast }) => {
  const [done, setDone] = useState(false);
  return (
    <button
      className={`icon-btn${done ? ' done' : ''}`}
      title={`Copia ${label.toLowerCase()}`}
      onClick={() => {
        navigator.clipboard.writeText(text).then(
          () => {
            setDone(true);
            setTimeout(() => setDone(false), 1400);
          },
          () => onToast('Impossibile accedere agli appunti', 'warning')
        );
      }}
    >
      {done ? <Check size={16} /> : <Copy size={16} />}
    </button>
  );
};

export const Dashboard: FC<DashboardProps> = ({ onConnect, onToast, askPassword }) => {
  const [targetHost, setTargetHost] = useState('');
  const [targetPassword, setTargetPassword] = useState('');
  const passwordRef = useRef<HTMLInputElement | null>(null);

  const [localConfig, setLocalConfig] = useState<LocalHostConfig>({
    device_id: '--- --- ---',
    password: '------',
    host_ip: '127.0.0.1',
    port: 7860,
  });
  const [isServerRunning, setIsServerRunning] = useState(false);
  const [recentDevices, setRecentDevices] = useState<SavedDevice[]>(loadDevices);
  const [controlledBy, setControlledBy] = useState(0);
  const [settingsOpen, setSettingsOpen] = useState(false);
  /** The browser client is on (Settings): only then the sidebar points to it. */
  const [webClient, setWebClient] = useState(false);
  /** QR code of this PC for the phone app (SVG made by the app itself, see `connect_qr`). */
  const [connectQr, setConnectQr] = useState<string | null>(null);
  /** "Connetti" with no password typed nor saved: asked before connecting. */
  const [prompt, setPrompt] = useState<PasswordPromptTarget | null>(() => {
    if (!askPassword) return null;
    const saved = recentDevices.find(d => d.id === `${askPassword.host}:${askPassword.port}`);
    return { ...askPassword, label: saved?.name ?? askPassword.host };
  });
  const [settingsNews, setSettingsNews] = useState(false);
  // Shown once after an update: the version is new compared to the last one seen
  const [updatedTo, setUpdatedTo] = useState<string | null>(null);
  useEffect(() => {
    if (!DESKTOP_APP) return;
    getVersion().then(current => {
      let seen: string | null = null;
      try {
        seen = localStorage.getItem(SEEN_VERSION_KEY);
        localStorage.setItem(SEEN_VERSION_KEY, current);
      } catch {}
      if (seen && compareVersions(current, seen) > 0) setUpdatedTo(current);
    }, () => {});
  }, []);
  const [unattended, setUnattended] = useState(false);

  const [lanDevices, setLanDevices] = useState<LanDevice[]>([]);

  useEffect(() => {
    if (!IN_TAURI) return;
    const poll = () => invoke<LanDevice[]>('list_lan_devices').then(setLanDevices).catch(() => {});
    poll();
    const timer = setInterval(poll, LAN_POLL_INTERVAL);
    // The phone app misses the PCs' announcements while in the background: look again
    const onVisible = () => {
      if (document.visibilityState !== 'visible') return;
      invoke('refresh_lan_devices').then(poll, () => {});
    };
    if (MOBILE_APP) document.addEventListener('visibilitychange', onVisible);
    return () => {
      clearInterval(timer);
      document.removeEventListener('visibilitychange', onVisible);
    };
  }, []);

  const [update, setUpdate] = useState<UpdateInfo | null>(null);
  const [installing, setInstalling] = useState(false);

  // Updates are only offered, never installed by themselves
  useEffect(() => {
    if (!DESKTOP_APP) return;
    const check = () => invoke<UpdateInfo | null>('check_update').then(setUpdate).catch(() => {});
    check();
    const timer = setInterval(check, UPDATE_CHECK_INTERVAL);
    return () => clearInterval(timer);
  }, []);

  const installUpdate = async () => {
    setInstalling(true);
    try {
      await invoke('install_update');
    } catch (e) {
      setInstalling(false);
      onToast(String(e), 'warning');
    }
  };

  useEffect(() => {
    if (!DESKTOP_APP) return;
    invoke<{ unattended_enabled: boolean; web_client: boolean }>('get_settings')
      .then(s => {
        setUnattended(s.unattended_enabled);
        setWebClient(s.web_client);
      })
      .catch(() => {});
  }, [settingsOpen]);

  // Host config from the Tauri backend, or from the local HTTP API in a browser
  const fetchLocalServerConfig = async () => {
    try {
      const cfg = await invoke<LocalHostConfig>('get_host_config');
      if (cfg && cfg.device_id) {
        setLocalConfig(cfg);
        // Rebuilt every time: the password may have changed, the Internet ID come online
        invoke<string>('connect_qr').then(setConnectQr, () => setConnectQr(null));
        setIsServerRunning(true);
        return;
      }
    } catch {
      // Not running inside Tauri
    }

    try {
      const res = await fetch(`http://127.0.0.1:${LOCAL_PORT}/api/config`);
      if (res.ok) {
        setLocalConfig(await res.json());
        setIsServerRunning(true);
      } else {
        setIsServerRunning(false);
      }
    } catch {
      setIsServerRunning(false);
    }
  };

  const handleRegenPassword = async () => {
    try {
      const newPass = await invoke<string>('regenerate_password');
      setLocalConfig(c => ({ ...c, password: newPass }));
      onToast('Nuova password generata', 'success');
      return;
    } catch {
      // Not running inside Tauri
    }

    try {
      const res = await fetch(`http://127.0.0.1:${LOCAL_PORT}/api/regenerate_password`, { method: 'POST' });
      if (res.ok) {
        const data = await res.json();
        setLocalConfig(c => ({ ...c, password: data.password }));
        onToast('Nuova password generata', 'success');
      }
    } catch {
      onToast('Impossibile rigenerare la password', 'warning');
    }
  };

  useEffect(() => {
    if (MOBILE_APP) return;
    fetchLocalServerConfig();
    const timer = setInterval(fetchLocalServerConfig, 5000);
    return () => clearInterval(timer);
  }, []);

  const updateDevices = (updated: SavedDevice[]) => {
    setRecentDevices(updated);
    storeDevices(updated);
  };

  const saveDevice = (host: string, port: number, name?: string) => {
    const id = `${host}:${port}`;
    const existing = recentDevices.find(d => d.id === id);
    const device: SavedDevice = existing
      ? { ...existing, name: existing.named ? existing.name : name ?? existing.name, lastConnected: Date.now() }
      : { id, name: name ?? (port === INTERNET_PORT ? `PC ${shortInternetId(host)}` : `PC ${host}`), host, port, lastConnected: Date.now() };
    updateDevices([device, ...recentDevices.filter(d => d.id !== id)]);
  };

  const removeDevice = (device: SavedDevice, e: MouseEvent) => {
    e.stopPropagation();
    updateDevices(recentDevices.filter(d => d.id !== device.id));
    onToast(`${device.name} rimosso`, 'info');
  };

  const toggleFavorite = (device: SavedDevice, e: MouseEvent) => {
    e.stopPropagation();
    const favorite = !device.favorite;
    updateDevices(recentDevices.map(d => (d.id === device.id ? { ...d, favorite } : d)));
    onToast(favorite ? `${device.name} salvato in rubrica` : `${device.name} tolto dalla rubrica`, 'info');
  };

  // Address book: renaming in place, adding by hand
  const [editingId, setEditingId] = useState<string | null>(null);
  const [adding, setAdding] = useState(false);
  const [newName, setNewName] = useState('');
  const [newAddress, setNewAddress] = useState('');

  const renameDevice = (id: string, name: string) => {
    setEditingId(null);
    const trimmed = name.trim();
    if (!trimmed) return;
    updateDevices(recentDevices.map(d => (d.id === id ? { ...d, name: trimmed, named: true } : d)));
  };

  const addDevice = async (e: FormEvent) => {
    e.preventDefault();
    const raw = newAddress.trim();
    // By NovaDesk ID: the PC on this network, or the Internet ID it points to
    let deviceId: string | undefined;
    let addr: { host: string; port: number } | null;
    if (/^\d{3}[-\s]?\d{3}[-\s]?\d{3}$/.test(raw)) {
      deviceId = raw.replace(/\D/g, '').replace(/^(\d{3})(\d{3})(\d{3})$/, '$1-$2-$3');
      const lan = lanDevices.find(d => d.id === deviceId);
      if (lan) {
        addr = { host: lan.host, port: lan.port };
      } else if (IN_TAURI) {
        try {
          addr = { host: await invoke<string>('resolve_short_id', { id: deviceId }), port: INTERNET_PORT };
          if (!trustedPointer(deviceId, addr.host)) return;
        } catch (err) {
          onToast(String(err), 'warning');
          return;
        }
      } else {
        onToast(`Nessun PC con ID ${raw} in questa rete: da qui si aggiunge per ID solo un PC nella stessa rete`, 'warning');
        return;
      }
    } else {
      addr = parseAddress(raw);
    }
    if (!addr) {
      onToast('Scrivi l\'ID o l\'indirizzo IP del PC (es. 192.168.1.50)', 'warning');
      return;
    }
    const id = `${addr.host}:${addr.port}`;
    const name = newName.trim() || (deviceId ? `PC ${deviceId.replace(/-/g, ' ')}` : `PC ${addr.host}`);
    const existing = recentDevices.find(d => d.id === id);
    const device: SavedDevice = {
      ...(existing ?? { id, ...addr }),
      ...(deviceId ? { deviceId } : {}),
      name,
      named: !!newName.trim(),
      favorite: true,
    };
    updateDevices([device, ...recentDevices.filter(d => d.id !== id)]);
    setAdding(false);
    setNewName('');
    setNewAddress('');
    onToast(`${name} salvato in rubrica`, 'success');
  };

  /** The last PC chosen: a search that ends after another one was picked, or after a
   *  session opened, connects to nothing. */
  const attemptRef = useRef(0);
  useEffect(() => () => {
    attemptRef.current++;
  }, []);

  /** Uses the typed password, or the fixed one remembered for this device. With neither,
   *  the password is asked first: "Chiedi accesso" (someone over there accepts) is a choice
   *  in that dialog, no longer what an empty field silently meant. */
  const connectTo = async (host: string, port: number, filesOnly = false, name?: string, password: string | null = null) => {
    const attempt = ++attemptRef.current;
    const lan = lanDevices.find(d => d.host === host && d.port === port);
    const saved = recentDevices.find(d => d.id === `${host}:${port}`);
    // A password written by hand, or none on purpose ("Chiedi di accettare"), wins
    const credential = password === null ? saved?.credential : undefined;
    if (password === null) {
      if (!targetPassword && !credential) {
        const label = lan?.name ?? saved?.name ?? name ?? (port === INTERNET_PORT ? `PC ${shortInternetId(host)}` : host);
        setPrompt({ host, port, filesOnly, name, label });
        return;
      }
      password = targetPassword;
    }
    // A saved PC that discovery sees at another address (new IP from the router): tried
    // there, and the card moves only once the host proves the identity key saved with it
    // (App.tsx). Discovery alone proves nothing: anyone on the LAN can announce any ID
    const moved = saved && lanAddressOf(saved, lanDevices);
    if (saved && moved) {
      saveDevice(host, port, name);
      onConnect(moved.host, moved.port, password, credential, { host, port }, filesOnly, false, saved.identityKey);
      return;
    }
    // Without a password the viewer asks whoever sits at that PC to accept
    saveDevice(host, port, lan?.name ?? name);
    // Its Internet ID (announced over the LAN) is only for when the address does not
    // answer: discovery alone missed PCs that were there, and they went the slow way.
    if (IN_TAURI && (saved?.internetId || saved?.deviceId) && port !== INTERNET_PORT && !lan && !(await lanReachable(host, port))) {
      if (attempt !== attemptRef.current) return;
      // Its NovaDesk ID leads to its current Internet ID even if it was never saved
      const internetId = saved.internetId ?? await invoke<string>('resolve_short_id', { id: saved.deviceId }).catch(() => null);
      if (attempt !== attemptRef.current) return;
      if (internetId && (saved.internetId || trustedPointer(saved.deviceId!, internetId))) {
        onToast('Non risponde nella rete locale: collegamento via Internet', 'info');
        onConnect(internetId, INTERNET_PORT, password, credential, { host, port }, filesOnly);
        return;
      }
    }
    if (attempt !== attemptRef.current) return;
    onConnect(host, port, password, credential, undefined, filesOnly);
  };

  /** Phone app: reads a PC's QR code (sidebar of the computer app) and connects with
   *  its password: on the same Wi-Fi by address, otherwise by its Internet ID. */
  const scanQr = async () => {
    let text: string;
    try {
      const scanner = await import('@tauri-apps/plugin-barcode-scanner');
      if ((await scanner.checkPermissions()) !== 'granted' && (await scanner.requestPermissions()) !== 'granted') {
        onToast('Serve il permesso della fotocamera per leggere il QR', 'warning');
        return;
      }
      text = (await scanner.scan({ formats: [scanner.Format.QRCode], windowed: false })).content;
    } catch (e) {
      // Closed with the back button: nothing to say
      if (!/cancel/i.test(String(e))) onToast(`QR non letto: ${String(e)}`, 'warning');
      return;
    }
    const link = parseConnectLink(text);
    if (!link) {
      onToast('Non è un QR di NovaDesk: inquadra quello nella colonna a sinistra del PC', 'warning');
      return;
    }
    const name = `PC ${link.deviceId.replace(/-/g, ' ')}`;
    setTargetHost(link.deviceId.replace(/-/g, ' '));
    // The address in the QR first: anyone on the LAN can announce someone else's ID
    if (link.address && await lanReachable(link.address.host, link.address.port)) {
      const lan = lanDevices.find(d => d.host === link.address!.host && d.port === link.address!.port);
      void connectTo(link.address.host, link.address.port, false, lan?.name ?? name, link.password);
      return;
    }
    const lan = lanDevices.find(d => d.id === link.deviceId);
    if (lan) {
      void connectTo(lan.host, lan.port, false, lan.name, link.password);
      return;
    }
    if (link.internetId) {
      onToast('Non è nella tua rete: collegamento via Internet', 'info');
      void connectTo(link.internetId, INTERNET_PORT, false, name, link.password);
      return;
    }
    try {
      const internetId = await invoke<string>('resolve_short_id', { id: link.deviceId });
      if (trustedPointer(link.deviceId, internetId)) void connectTo(internetId, INTERNET_PORT, false, name, link.password);
    } catch (e) {
      onToast(String(e), 'warning');
    }
  };

  const handleSubmitConnect = (e: FormEvent) => {
    e.preventDefault();
    submitConnect(false);
  };

  const resolvingRef = useRef(false);

  /** The 9-digit NovaDesk ID: the PC on this network that announces it, otherwise
   *  the Internet ID it points to (published by the host, see internet.rs). */
  const connectById = async (id: string, filesOnly: boolean) => {
    const lan = lanDevices.find(d => d.id === id);
    if (lan) {
      connectTo(lan.host, lan.port, filesOnly);
      return;
    }
    // Already in the address book: its saved Internet ID. Anyone who knows the 9 digits
    // can point them elsewhere (internet.rs), the key saved here cannot be faked
    const claims = recentDevices.filter(d => d.deviceId === id && (d.port === INTERNET_PORT || d.internetId));
    // Two saved PCs that claim these digits with different keys: the pointer decides
    const known = IN_TAURI && new Set(claims.map(d => d.identityKey ?? d.internetId ?? d.host)).size === 1 ? claims[0] : undefined;
    if (known) {
      connectTo(known.host, known.port, filesOnly);
      return;
    }
    if (!IN_TAURI) {
      onToast(`Nessun PC con ID ${id} in questa rete. Da qui l'ID funziona solo nella stessa rete: per gli altri usa l'indirizzo IP`, 'warning');
      return;
    }
    if (resolvingRef.current) return;
    resolvingRef.current = true;
    const attempt = ++attemptRef.current;
    onToast(`Cerco ${id.replace(/-/g, ' ')} via Internet…`, 'info');
    try {
      const internetId = await invoke<string>('resolve_short_id', { id });
      if (attempt !== attemptRef.current || !trustedPointer(id, internetId)) return;
      connectTo(internetId, INTERNET_PORT, filesOnly, `PC ${id.replace(/-/g, ' ')}`);
    } catch (e) {
      onToast(String(e), 'warning');
    } finally {
      resolvingRef.current = false;
    }
  };

  /** False (and says why) if the NovaDesk ID `id` now leads to a key other than the
   *  one a saved PC proved for it: someone pointed the 9 digits elsewhere. */
  const trustedPointer = (id: string, internetId: string): boolean => {
    const proven = recentDevices.filter(d => d.deviceId === id && d.identityKey);
    const saved = proven[0];
    if (!saved || proven.some(d => d.identityKey === internetId)) return true;
    onToast(`L'ID ${id.replace(/-/g, ' ')} ora porta a un PC diverso da "${saved.name}" in rubrica: per sicurezza non mi collego. Usa l'ID Internet lungo di quel PC.`, 'warning');
    return false;
  };

  const submitConnect = (filesOnly: boolean) => {
    const raw = targetHost.trim();
    if (!raw) {
      onToast('Inserisci l\'ID o l\'indirizzo IP del computer remoto (es. 192.168.1.50)', 'warning');
      return;
    }

    if (/^\d{3}[-\s]?\d{3}[-\s]?\d{3}$/.test(raw)) {
      void connectById(raw.replace(/\D/g, '').replace(/^(\d{3})(\d{3})(\d{3})$/, '$1-$2-$3'), filesOnly);
      return;
    }

    const addr = parseAddress(raw);
    if (addr) connectTo(addr.host, addr.port, filesOnly);
  };

  /** Next to "Connetti" on a card: file transfer only, no screen. */
  const filesButton = (host: string, port: number) => (
    <button
      className="icon-btn"
      title="Solo trasferimento file (senza schermo)"
      aria-label="Solo trasferimento file"
      onClick={(e) => {
        e.stopPropagation();
        connectTo(host, port, true);
      }}
    >
      <FolderOpen size={15} />
    </button>
  );

  const addressOf = (d: { host: string; port: number }) =>
    d.port === INTERNET_PORT ? `Internet · ${shortInternetId(d.host)}` : d.port === 7860 ? d.host : `${d.host}:${d.port}`;

  const selectDevice = (device: SavedDevice) => {
    setTargetHost(device.port === 7860 || device.port === INTERNET_PORT ? device.host : `${device.host}:${device.port}`);
    passwordRef.current?.focus();
  };

  const address = `${localConfig.host_ip}:${localConfig.port || 7860}`;
  const selectedId = (() => {
    const t = targetHost.trim();
    return t.includes(':') ? t : `${t}:7860`;
  })();

  const savedDevices = recentDevices.filter(d => d.favorite).sort((a, b) => a.name.localeCompare(b.name));
  const otherDevices = recentDevices.filter(d => !d.favorite);

  const deviceCard = (device: SavedDevice) => (
    <div
      key={device.id}
      className={`device-card${selectedId === device.id ? ' selected' : ''}`}
      onClick={() => selectDevice(device)}
    >
      <div className="device-actions" onClick={(e) => e.stopPropagation()}>
        <button
          className={`icon-btn${device.favorite ? ' starred' : ''}`}
          title={device.favorite ? 'Togli dalla rubrica' : 'Salva in rubrica'}
          aria-label={device.favorite ? 'Togli dalla rubrica' : 'Salva in rubrica'}
          onClick={(e) => toggleFavorite(device, e)}
        >
          <Star size={15} />
        </button>
        <button className="icon-btn" title="Rinomina" aria-label="Rinomina" onClick={() => setEditingId(device.id)}>
          <Pencil size={15} />
        </button>
        <button className="icon-btn danger" title="Rimuovi" aria-label="Rimuovi" onClick={(e) => removeDevice(device, e)}>
          <Trash2 size={15} />
        </button>
      </div>

      <div className="device-top">
        <div className="device-thumb">
          <Monitor size={20} />
        </div>
        <div className="device-text">
          {editingId === device.id ? (
            <input
              className="input device-rename"
              defaultValue={device.name}
              autoFocus
              onFocus={(e) => e.target.select()}
              onClick={(e) => e.stopPropagation()}
              onBlur={(e) => renameDevice(device.id, e.target.value)}
              onKeyDown={(e) => {
                if (e.key === 'Enter') e.currentTarget.blur();
                if (e.key === 'Escape') setEditingId(null);
              }}
            />
          ) : device.deviceId ? (
            <>
              <div className="device-id">{formatId(device.deviceId)}</div>
              <div className="device-subname">{device.name}</div>
            </>
          ) : (
            <div className="device-name">{device.name}</div>
          )}
          <div className="device-addr">{addressOf(device)}</div>
        </div>
      </div>

      <div className="device-bottom">
        <span className="device-meta">
          <Clock size={13} />
          {timeAgo(device.lastConnected)}
          {device.internetId && (
            <span
              className="device-saved"
              title="Raggiungibile anche via Internet: se non è nella tua rete, NovaDesk si collega con il suo ID Internet"
            >
              <Globe size={13} />
            </span>
          )}
          {device.credential && (
            <span className="device-saved" title="Password fissa salvata: ti colleghi senza scriverla">
              <LockKeyhole size={13} />
            </span>
          )}
        </span>
        <div className="device-connect">
          {filesButton(device.host, device.port)}
          <button
            className="btn btn-secondary btn-sm"
            onClick={(e) => {
              e.stopPropagation();
              connectTo(device.host, device.port);
            }}
          >
            Connetti
          </button>
        </div>
      </div>
    </div>
  );

  return (
    <div className="app-shell">
      <Header
        hostActive={MOBILE_APP ? undefined : isServerRunning}
        controlledBy={controlledBy}
        onOpenSettings={DESKTOP_APP ? () => setSettingsOpen(true) : undefined}
      />

      <div className={`layout${MOBILE_APP ? ' viewer-only' : ''}`}>
        {!MOBILE_APP && <aside className="sidebar">
          <div className="sidebar-intro">
            <span className="section-label">Questo dispositivo</span>
            <p>Comunica ID, indirizzo e password a chi deve collegarsi a questo PC.</p>
          </div>

          <div className="field-block">
            <span className="field-name">ID NovaDesk</span>
            <div className="value-row hero">
              <span className="value">{formatId(localConfig.device_id)}</span>
              <CopyButton text={localConfig.device_id} label="ID" onToast={onToast} />
            </div>
          </div>

          <div className="field-block">
            <span className="field-name">Indirizzo</span>
            <div className="value-row">
              <span className="value">{address}</span>
              <CopyButton text={address} label="Indirizzo" onToast={onToast} />
            </div>
          </div>

          <div className="field-block">
            <span className="field-name">Password temporanea</span>
            <div className="value-row">
              <span className="value">{localConfig.password}</span>
              <button className="icon-btn" title="Genera una nuova password" onClick={handleRegenPassword}>
                <RefreshCw size={16} />
              </button>
              <CopyButton text={localConfig.password || ''} label="Password" onToast={onToast} />
            </div>
            {DESKTOP_APP && (
              <button className="unattended-link" onClick={() => setSettingsOpen(true)}>
                <LockKeyhole size={13} />
                {unattended ? 'Accesso non presidiato attivo' : 'Imposta un accesso non presidiato'}
              </button>
            )}
          </div>

          {DESKTOP_APP && connectQr && (
            <div className="field-block">
              <span className="field-name">Dal telefono</span>
              <div className="sidebar-qr">
                {/* Generated by the app (internet.rs), not by the network */}
                <div className="sidebar-qr-code" dangerouslySetInnerHTML={{ __html: connectQr }} />
                <span>Inquadralo con "Scansiona QR" nell'app NovaDesk per Android: ID e password si compilano da soli.</span>
              </div>
            </div>
          )}

          {(webClient || !DESKTOP_APP) && <div className="hint-card">
            <Smartphone size={16} />
            <span>
              Da smartphone o tablet apri <strong className="mono">http://{address}</strong> nel browser,
              senza installare nulla.
            </span>
          </div>}
        </aside>}

        <main className="main">
          <div className={`main-inner${MOBILE_APP && savedDevices.length > 0 ? ' saved-first' : ''}`}>
            {DESKTOP_APP && <ActiveSessions onToast={onToast} onCount={setControlledBy} />}
            {updatedTo && (
              <div className="update-banner" role="status">
                <Sparkles size={18} />
                <div className="update-text">
                  <strong>NovaDesk è stato aggiornato alla versione {updatedTo}</strong>
                  <span>Guarda cosa c'è di nuovo.</span>
                </div>
                <button
                  className="btn btn-secondary btn-sm"
                  onClick={() => {
                    setUpdatedTo(null);
                    setSettingsNews(true);
                    setSettingsOpen(true);
                  }}
                >
                  Novità
                </button>
                <button className="icon-btn" title="Chiudi" aria-label="Chiudi" onClick={() => setUpdatedTo(null)}><X size={15} /></button>
              </div>
            )}
            {update && (
              <div className="update-banner" role="status">
                <Download size={18} />
                <div className="update-text">
                  <strong>È disponibile NovaDesk {update.version}</strong>
                  <span>Hai la versione {update.current_version}. L'aggiornamento chiude NovaDesk e lo riapre.</span>
                </div>
                <button className="btn btn-primary btn-sm" onClick={installUpdate} disabled={installing}>
                  {installing ? <><LoaderCircle size={14} className="spin" /> Aggiornamento…</> : 'Aggiorna e riavvia'}
                </button>
              </div>
            )}

            <section>
              <h1 className="page-title">Connetti a un computer</h1>
              <p className="page-subtitle">{MOBILE_APP
                ? 'Inquadra il QR sul PC, oppure scrivi ID e password.'
                : "Inserisci l'ID (o l'indirizzo) e la password mostrati su NovaDesk nell'altro PC."}</p>

              <div className="connect-card">
                <form className="connect-form" onSubmit={handleSubmitConnect}>
                  <div className="input-group">
                    <label htmlFor="target-host">ID o indirizzo</label>
                    <input
                      id="target-host"
                      className="input mono"
                      placeholder={IN_TAURI ? '213 483 503 o 192.168.1.50' : '192.168.1.50'}
                      autoComplete="off"
                      autoCapitalize="off"
                      enterKeyHint="next"
                      spellCheck={false}
                      value={targetHost}
                      onChange={(e) => setTargetHost(e.target.value)}
                    />
                  </div>

                  <div className="input-group">
                    <label htmlFor="target-password">Password</label>
                    <input
                      id="target-password"
                      ref={passwordRef}
                      type="password"
                      className="input"
                      placeholder="Temporanea o fissa"
                      enterKeyHint="go"
                      value={targetPassword}
                      onChange={(e) => setTargetPassword(e.target.value)}
                    />
                  </div>

                  <div className="connect-buttons">
                    {MOBILE_APP && (
                      <button
                        type="button"
                        className="btn btn-secondary"
                        title="Inquadra il QR code mostrato da NovaDesk sul PC"
                        onClick={() => void scanQr()}
                      >
                        <ScanQrCode size={16} />
                        <span>QR</span>
                      </button>
                    )}
                    <button
                      type="button"
                      className="btn btn-secondary"
                      title="Solo trasferimento file: niente schermo, mouse e tastiera"
                      onClick={() => submitConnect(true)}
                    >
                      <FolderOpen size={16} />
                      <span>File</span>
                    </button>
                    <button type="submit" className="btn btn-primary">
                      <span>Connetti</span>
                      <ArrowRight size={16} />
                    </button>
                  </div>
                </form>
                {!MOBILE_APP && <p className="connect-note">La porta predefinita è 7860: scrivi <span className="mono">indirizzo:porta</span> solo se è diversa.</p>}
              </div>
            </section>

            {IN_TAURI && (
              <section>
                <div className="section-head">
                  <h2 className="section-title">
                    Nella tua rete
                    {lanDevices.length > 0 && <span className="section-count">{lanDevices.length}</span>}
                  </h2>
                </div>

                {lanDevices.length === 0 ? (
                  <div className="lan-empty">
                    <Wifi size={15} />
                    <span>{MOBILE_APP
                      ? 'Nessun PC con NovaDesk trovato in questa rete Wi-Fi. Compaiono qui da soli quando li apri.'
                      : 'Nessun altro PC con NovaDesk trovato in questa rete. Compaiono qui da soli quando li apri.'}</span>
                  </div>
                ) : (
                  <div className="device-grid">
                    {lanDevices.map(device => (
                      <div
                        key={device.id}
                        className={`device-card${selectedId === `${device.host}:${device.port}` ? ' selected' : ''}`}
                        onClick={() => {
                          setTargetHost(addressOf(device));
                          passwordRef.current?.focus();
                        }}
                      >
                        <div className="device-top">
                          <div className="device-thumb lan">
                            <Monitor size={20} />
                          </div>
                          <div className="device-text">
                            <div className="device-id">{formatId(device.id)}</div>
                            <div className="device-subname">{device.name}</div>
                            <div className="device-addr">{device.host}:{device.port}</div>
                          </div>
                        </div>
                        <div className="device-bottom">
                          <span className="device-meta">
                            <span className="status-dot on" />
                            {OS_LABEL[device.os] ?? 'Online'}
                          </span>
                          <div className="device-connect">
                            {filesButton(device.host, device.port)}
                            <button
                              className="btn btn-secondary btn-sm"
                              onClick={(e) => {
                                e.stopPropagation();
                                connectTo(device.host, device.port);
                              }}
                            >
                              Connetti
                            </button>
                          </div>
                        </div>
                      </div>
                    ))}
                  </div>
                )}
              </section>
            )}

            <section className="saved-section">
              <div className="section-head">
                <h2 className="section-title">
                  Rubrica
                  {savedDevices.length > 0 && <span className="section-count">{savedDevices.length}</span>}
                </h2>
                {!adding && (
                  <button className="btn btn-secondary btn-sm" onClick={() => setAdding(true)}>
                    <Plus size={14} />
                    <span>Aggiungi</span>
                  </button>
                )}
              </div>

              {adding && (
                <form className="device-add" onSubmit={addDevice}>
                  <input
                    className="input"
                    placeholder="Nome (es. PC ufficio)"
                    value={newName}
                    onChange={(e) => setNewName(e.target.value)}
                    autoFocus
                  />
                  <input
                    className="input mono"
                    placeholder="ID o indirizzo (es. 213 483 503)"
                    value={newAddress}
                    onChange={(e) => setNewAddress(e.target.value)}
                  />
                  <div className="device-add-actions">
                    <button type="button" className="btn btn-secondary btn-sm" onClick={() => setAdding(false)}>Annulla</button>
                    <button type="submit" className="btn btn-primary btn-sm">Salva</button>
                  </div>
                </form>
              )}

              {savedDevices.length === 0 ? (
                !adding && (
                  <div className="lan-empty">
                    <BookUser size={15} />
                    <span>Tocca la stella su un PC recente, o "Aggiungi", per tenerlo qui con un nome a tua scelta.</span>
                  </div>
                )
              ) : (
                <div className="device-grid">{savedDevices.map(deviceCard)}</div>
              )}
            </section>

            <section>
              <div className="section-head">
                <h2 className="section-title">
                  Recenti
                  {otherDevices.length > 0 && <span className="section-count">{otherDevices.length}</span>}
                </h2>
              </div>

              {otherDevices.length === 0 ? (
                <div className="empty-state">
                  <Plug size={22} />
                  <strong>Nessun dispositivo recente</strong>
                  <span>I computer a cui ti colleghi compariranno qui.</span>
                </div>
              ) : (
                <div className="device-grid">{otherDevices.map(deviceCard)}</div>
              )}
            </section>
          </div>
        </main>
      </div>

      {prompt && (
        <PasswordPrompt
          target={prompt}
          onCancel={() => setPrompt(null)}
          onConnect={password => {
            setPrompt(null);
            void connectTo(prompt.host, prompt.port, prompt.filesOnly, prompt.name, password);
          }}
        />
      )}

      {settingsOpen && (
        <Settings
          onClose={() => {
            setSettingsOpen(false);
            setSettingsNews(false);
          }}
          onToast={onToast}
          onUnattendedChange={setUnattended}
          focusNews={settingsNews}
        />
      )}
    </div>
  );
};
