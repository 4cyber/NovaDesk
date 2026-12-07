/** Internet IDs (iroh endpoint IDs): 64 hex characters. A device reached over
 *  the Internet is stored with `host` = its ID and `port` = 0. */
import { invoke } from '@tauri-apps/api/core';

export const INTERNET_PORT = 0;

/** The ID in `raw` (pasted with spaces, line breaks or a `novadesk:` prefix), or null. */
export function parseInternetId(raw: string): string | null {
  const cleaned = raw.trim().replace(/^novadesk:\/*/i, '').replace(/\s+/g, '').toLowerCase();
  return /^[0-9a-f]{64}$/.test(cleaned) ? cleaned : null;
}

export const isInternetDevice = (d: { port: number }) => d.port === INTERNET_PORT;

/** Short form for lists: first and last characters. */
export const shortInternetId = (id: string) => `${id.slice(0, 8)}…${id.slice(-6)}`;

/** What a PC's QR code holds (`internet::connect_link` in internet.rs). */
export interface ConnectLink {
  /** NovaDesk ID, `213-483-503`. */
  deviceId: string;
  /** LAN address, tried first. */
  address: { host: string; port: number } | null;
  /** Its Internet ID, when Internet access is on there. */
  internetId: string | null;
  password: string;
}

/** `novadesk:<9 digits>?a=<ip:port>&i=<Internet ID>&p=<password>`, or null. */
export function parseConnectLink(raw: string): ConnectLink | null {
  const m = /^novadesk:\/*(\d{9})\?(.*)$/i.exec(raw.trim());
  if (!m) return null;
  const q = new URLSearchParams(m[2]);
  const digits = m[1];
  const a = /^([^:\s]+):(\d{1,5})$/.exec(q.get('a') ?? '');
  const port = a ? Number(a[2]) : 0;
  return {
    deviceId: `${digits.slice(0, 3)}-${digits.slice(3, 6)}-${digits.slice(6)}`,
    address: a && port > 0 && port < 65536 ? { host: a[1], port } : null,
    internetId: parseInternetId(q.get('i') ?? ''),
    password: q.get('p') ?? '',
  };
}

/** WebSocket address of the app's local proxy to an Internet host (internet.rs). */
export async function internetSocketUrl(id: string): Promise<string> {
  const proxy = await invoke<{ port: number; token: string }>('internet_proxy');
  return `ws://127.0.0.1:${proxy.port}/iroh/${id}?t=${proxy.token}`;
}
