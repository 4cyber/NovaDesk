/** Access log of this host (src-tauri/src/accesslog.rs), desktop app only. */
import { invoke } from '@tauri-apps/api/core';

export interface AccessEntry {
  id: number;
  ip: string;
  /** Unix time in seconds. */
  time: number;
  outcome: 'connected' | 'wrong_password' | 'locked_out' | 'rejected' | 'unanswered';
  credential: 'temporary' | 'fixed' | 'request' | null;
  end: number | null;
  /** File transfer only (hosts before 1.0.8 do not send it). */
  files_only?: boolean;
  count: number;
  active: boolean;
}

export const getAccessLog = () => invoke<AccessEntry[]>('get_access_log');
export const clearAccessLog = () => invoke<void>('clear_access_log');
export const disconnectSession = (id: number) => invoke<boolean>('disconnect_session', { id });

export const credentialLabel = (c: AccessEntry['credential']) =>
  c === 'fixed' ? 'password fissa' : c === 'temporary' ? 'password temporanea' : c === 'request' ? 'richiesta accettata' : '';

export function formatDuration(seconds: number): string {
  if (seconds < 60) return `${Math.max(0, Math.round(seconds))} s`;
  const minutes = Math.round(seconds / 60);
  if (minutes < 60) return `${minutes} min`;
  return `${Math.floor(minutes / 60)} h ${minutes % 60} min`;
}

export function formatTime(seconds: number): string {
  return new Date(seconds * 1000).toLocaleString('it-IT', {
    day: '2-digit', month: '2-digit', hour: '2-digit', minute: '2-digit',
  });
}

/** One line describing an entry (used by the settings list). */
export function describeEntry(e: AccessEntry): string {
  if (e.outcome === 'wrong_password') return e.count > 1 ? `${e.count} password errate` : 'Password errata';
  if (e.outcome === 'rejected') return e.count > 1 ? `Richiesta rifiutata (${e.count} volte)` : 'Richiesta di accesso rifiutata';
  if (e.outcome === 'unanswered') return e.count > 1 ? `Richiesta senza risposta (${e.count} volte)` : 'Richiesta di accesso senza risposta';
  if (e.outcome === 'locked_out') return e.count > 1 ? `Bloccato ${e.count} volte (troppi tentativi)` : 'Bloccato (troppi tentativi)';
  const how = credentialLabel(e.credential);
  const kind = e.files_only ? 'Solo file' : 'Sessione';
  if (e.active) return e.files_only ? `Collegato ora per i file, con ${how}` : `Collegato ora, con ${how}`;
  return e.end ? `${kind} di ${formatDuration(e.end - e.time)}, con ${how}` : `${kind} con ${how}`;
}
