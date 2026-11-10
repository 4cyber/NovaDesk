import type { SavedDevice } from './types';
import type { SavedCredential } from './secure/channel';

const DEVICES_KEY = 'novadesk_devices';
/** Recent devices kept besides the address book. */
const MAX_RECENT = 12;

export function loadDevices(): SavedDevice[] {
  try {
    const saved = localStorage.getItem(DEVICES_KEY);
    return saved ? JSON.parse(saved) : [];
  } catch {
    return [];
  }
}

export function storeDevices(devices: SavedDevice[]) {
  try {
    let recent = 0;
    const kept = devices.filter(d => d.favorite || recent++ < MAX_RECENT);
    localStorage.setItem(DEVICES_KEY, JSON.stringify(kept));
  } catch {
    // Storage unavailable: the list only lives for this session
  }
}

/** Remembers the Internet ID a LAN host announced (`null`: it has Internet access off).
 *  True if the device had no ID, or another one, until now. */
export function rememberInternetId(host: string, port: number, internetId: string | null): boolean {
  const id = `${host}:${port}`;
  let learned = false;
  storeDevices(loadDevices().map(d => {
    if (d.id !== id) return d;
    const { internetId: old, ...rest } = d;
    learned = !!internetId && old !== internetId;
    return internetId ? { ...rest, internetId } : rest;
  }));
  return learned;
}

/** True if a NovaDesk host answers at this LAN address within `timeoutMs`. */
export function lanReachable(host: string, port: number, timeoutMs = 2000): Promise<boolean> {
  return new Promise(resolve => {
    let ws: WebSocket;
    try {
      ws = new WebSocket(`ws://${host}:${port}/ws`);
    } catch {
      resolve(false);
      return;
    }
    const done = (ok: boolean) => {
      clearTimeout(timer);
      ws.onopen = ws.onerror = ws.onclose = null;
      try {
        ws.close();
      } catch {}
      resolve(ok);
    };
    const timer = setTimeout(() => done(false), timeoutMs);
    ws.onopen = () => done(true);
    ws.onerror = ws.onclose = () => done(false);
  });
}

/** Remembers (or with `null` forgets) the fixed password of a recent device. */
export function rememberCredential(host: string, port: number, credential: SavedCredential | null) {
  const id = `${host}:${port}`;
  storeDevices(loadDevices().map(d => {
    if (d.id !== id) return d;
    const { credential: _old, ...rest } = d;
    return credential ? { ...rest, credential } : rest;
  }));
}
