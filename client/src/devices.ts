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

/** Whether what a host says about itself may change its card. `identityKey`: the key it
 *  proved in this session, if any; `verified`: it also proved it knows the password.
 *  A card with a key listens only to hosts that prove one, and a host let in without a
 *  password (access request) cannot take over the card of another PC. */
function mayTeach(d: SavedDevice, identityKey: string | null, verified: boolean): boolean {
  if (d.identityKey && !identityKey) return false;
  if (verified) return true;
  return d.identityKey ? d.identityKey === identityKey : !d.credential && !d.internetId;
}

/** Remembers the Internet ID a LAN host announced (`null`: it has Internet access off).
 *  True if the device had no ID, or another one, until now. */
export function rememberInternetId(host: string, port: number, internetId: string | null, identityKey: string | null, verified: boolean): boolean {
  const id = `${host}:${port}`;
  let learned = false;
  storeDevices(loadDevices().map(d => {
    if (d.id !== id || !mayTeach(d, identityKey, verified)) return d;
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

/** Remembers who answered at a saved address after authentication: its NovaDesk ID
 *  and, from hosts that prove it (`SecureChannel.verifyIdentity`), its identity key.
 *  Other entries of the same PC (its old IP) are folded into this one only when they
 *  were saved with that same key: a NovaDesk ID is just a claim, any host can send
 *  another PC's, and folding takes that PC's name, star, password and Internet ID. */
export function rememberDeviceId(host: string, port: number, deviceId: string, identityKey: string | null, verified = true) {
  const id = `${host}:${port}`;
  const devices = loadDevices();
  const current = devices.find(d => d.id === id);
  if (!current || !mayTeach(current, identityKey, verified)) return;
  let base: SavedDevice = current;
  if (identityKey && current.identityKey && current.identityKey !== identityKey) {
    // Another PC now has this address (the router gave it away): what the card
    // knew belongs to the old one, whose name would now lead here
    base = { id, host, port, name: `PC ${host}`, lastConnected: current.lastConnected };
  }
  const same = identityKey
    ? devices.filter(d => d.id !== id && d.identityKey === identityKey && isInternet(d) === isInternet(current))
    : [];
  const updated = merge({ ...base, deviceId, ...(identityKey ? { identityKey } : {}) }, same);
  storeDevices(devices.filter(d => !same.includes(d)).map(d => (d.id === id ? updated : d)));
}

/** A saved LAN PC that discovery sees at another address (the router gave it a new
 *  IP): that address, to try when its own does not answer. Only for PCs saved with
 *  their identity key, so the card moves (`moveDevice`) only after the host there
 *  proves the key: discovery itself is unauthenticated, anyone can announce any ID. */
export function lanAddressOf(
  device: SavedDevice,
  lan: { id: string; host: string; port: number }[],
): { host: string; port: number } | null {
  if (isInternet(device) || !device.deviceId || !device.identityKey) return null;
  // Still announced where it was saved: nothing moved
  if (lan.some(l => l.host === device.host && l.port === device.port && l.id === device.deviceId)) return null;
  const found = lan.find(l => l.id === device.deviceId);
  return found ? { host: found.host, port: found.port } : null;
}

/** Moves the saved PC `fromId` to `host:port`, where it just proved its identity key
 *  `identityKey`, keeping its name, star, password and Internet ID. An entry already
 *  at the new address is folded in. False if the key is not the saved one. */
export function moveDevice(fromId: string, host: string, port: number, identityKey: string): boolean {
  const devices = loadDevices();
  const from = devices.find(d => d.id === fromId);
  if (!from || isInternet(from) || from.identityKey !== identityKey) return false;
  const id = `${host}:${port}`;
  if (id === fromId) return true;
  const here = devices.find(d => d.id === id);
  // An entry for another PC at the new address keeps nothing of its own
  const others = here && (!here.identityKey || here.identityKey === identityKey) ? [here] : [];
  const moved = merge({ ...from, id, host, port }, others);
  const at = devices.indexOf(from);
  const rest = devices.filter(d => d !== from && d !== here);
  rest.splice(Math.min(at, rest.length), 0, moved);
  storeDevices(rest);
  return true;
}
