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

/** WebSocket address of the app's local proxy to an Internet host (internet.rs). */
export async function internetSocketUrl(id: string): Promise<string> {
  const proxy = await invoke<{ port: number; token: string }>('internet_proxy');
  return `ws://127.0.0.1:${proxy.port}/iroh/${id}?t=${proxy.token}`;
}
