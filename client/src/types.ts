import type { SavedCredential } from './secure/channel';

export interface SavedDevice {
  id: string;
  name: string;
  host: string;
  port: number;
  lastConnected?: number;
  favorite?: boolean;
  /** Fixed password of the host, stored derived (see SavedCredential). */
  credential?: SavedCredential;
}

export type TouchMode = 'direct' | 'trackpad';

export interface StreamStats {
  fps: number;
  latencyMs: number;
  bytesReceived: number;
  width: number;
  height: number;
}

export interface LocalHostConfig {
  device_id: string;
  password?: string;
  host_ip?: string;
  port?: number;
  allow_mouse_keyboard?: boolean;
  allow_clipboard?: boolean;
  allow_file_transfer?: boolean;
}
