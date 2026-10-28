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

/** Remembers the Internet ID a LAN host announced (`null`: it has Internet access off). */
export function rememberInternetId(host: string, port: number, internetId: string | null) {
  const id = `${host}:${port}`;
  storeDevices(loadDevices().map(d => {
    if (d.id !== id) return d;
    const { internetId: _old, ...rest } = d;
    return internetId ? { ...rest, internetId } : rest;
  }));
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
