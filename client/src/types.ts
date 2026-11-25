import type { SavedCredential } from './secure/channel';

export interface SavedDevice {
  id: string;
  name: string;
  host: string;
  port: number;
  lastConnected?: number;
  /** In the address book: kept with its name, never dropped from the list. */
  favorite?: boolean;
  /** Name chosen by the user: not replaced by the one announced on the network. */
  named?: boolean;
  /** Fixed password of the host, stored derived (see SavedCredential). */
  credential?: SavedCredential;
  /** Internet ID the host announced on a LAN connection: used when it is not on the LAN. */
  internetId?: string;
  /** NovaDesk ID (`213-483-503`): finds the PC again on the LAN when its IP changes. */
  deviceId?: string;
  /** Identity key the host proved after authentication (64 hex characters, the same as
   *  its Internet ID): the only thing that tells this PC from one claiming its NovaDesk ID. */
  identityKey?: string;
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
