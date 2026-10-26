import type { SavedDevice } from './types';
import type { SavedCredential } from './secure/channel';

const DEVICES_KEY = 'novadesk_devices';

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
    localStorage.setItem(DEVICES_KEY, JSON.stringify(devices.slice(0, 12)));
  } catch {
    // Storage unavailable: the list only lives for this session
  }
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
