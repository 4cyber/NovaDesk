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

const isInternet = (d: { port: number }) => d.port === 0;

/** Folds the saved entries `others` of the same PC into `into`: name, address book
 *  star, fixed password and Internet ID survive an IP change. */
function merge(into: SavedDevice, others: SavedDevice[]): SavedDevice {
  let device = { ...into };
  for (const old of others) {
    if (old.named && !device.named) device = { ...device, name: old.name, named: true };
    if (old.favorite) device.favorite = true;
    if (old.credential && !device.credential) device.credential = old.credential;
    if (old.internetId && !device.internetId) device.internetId = old.internetId;
    if ((old.lastConnected ?? 0) > (device.lastConnected ?? 0)) device.lastConnected = old.lastConnected;
  }
  return device;
}

/** Remembers the NovaDesk ID a host told after authentication. Other entries of
 *  the same PC reached the same way (the old IP of a LAN PC) are folded into this one. */
export function rememberDeviceId(host: string, port: number, deviceId: string) {
  const id = `${host}:${port}`;
  const devices = loadDevices();
  const current = devices.find(d => d.id === id);
  if (!current) return;
  const same = devices.filter(d => d.id !== id && d.deviceId === deviceId && isInternet(d) === isInternet(current));
  const updated = merge({ ...current, deviceId }, same);
  storeDevices(devices.filter(d => !same.includes(d)).map(d => (d.id === id ? updated : d)));
}

/** Saved LAN PCs found by discovery at another address: moved there, keeping
 *  everything else. Entries without a NovaDesk ID learn it from discovery when the
 *  address matches. Returns the new list, or `null` if nothing changed. */
export function followLanDevices(devices: SavedDevice[], lan: { id: string; host: string; port: number }[]): SavedDevice[] | null {
  let changed = false;
  let list = devices.map(d => {
    if (isInternet(d) || d.deviceId) return d;
    const found = lan.find(l => l.host === d.host && l.port === d.port);
    if (!found) return d;
    changed = true;
    return { ...d, deviceId: found.id };
  });
  for (const l of lan) {
    const id = `${l.host}:${l.port}`;
    const moved = list.filter(d => !isInternet(d) && d.deviceId === l.id && d.id !== id);
    if (!moved.length) continue;
    const here = list.find(d => d.id === id);
    // That address belonged to another PC, still saved there: leave both alone
    if (here?.deviceId && here.deviceId !== l.id) continue;
    const base: SavedDevice = here ?? { ...moved[0], id, host: l.host, port: l.port };
    const updated = merge({ ...base, deviceId: l.id }, here ? moved : moved.slice(1));
    changed = true;
    const at = list.indexOf(here ?? moved[0]);
    list = list.filter(d => d !== here && !moved.includes(d));
    list.splice(Math.min(at, list.length), 0, updated);
  }
  return changed ? list : null;
}
