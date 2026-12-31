import { useCallback, useEffect, useRef, useState } from 'react';
import { listen } from '@tauri-apps/api/event';
import './App.css';
import { Dashboard } from './components/Dashboard';
import { RemoteViewer } from './components/RemoteViewer';
import { Toast, ToastProps } from './components/Toast';
import { AccessRequestDialog } from './components/AccessRequestDialog';
import type { SavedCredential } from './secure/channel';
import { loadDevices, moveDevice, rememberCredential, rememberDeviceId, rememberInternetId } from './devices';
import { INTERNET_PORT, internetSocketUrl } from './internetId';

const IN_TAURI = typeof window !== 'undefined' && '__TAURI_INTERNALS__' in window;
/** Desktop app: it is also a host (the mobile app is a viewer only). */
const DESKTOP_APP = IN_TAURI && !/Android|iPhone|iPad/i.test(navigator.userAgent);

interface ActiveSession {
  host: string;
  port: number;
  password?: string;
  credential?: SavedCredential;
  /** Internet hosts: the local proxy's address (internet.rs). */
  socketUrl?: string;
  /** The saved device this session belongs to, when it is reached by another route
   *  (a LAN device reached through its Internet ID). */
  record?: { host: string; port: number };
  /** File transfer only, no screen. */
  filesOnly?: boolean;
  /** The Internet route was tried and is not available here: only the address is left. */
  lanOnly?: boolean;
  /** A saved PC tried at the address where discovery saw it (`record` is its card):
   *  the host must prove this identity key, then the card moves here. */
  expectedIdentity?: string;
}

export function App() {
  const [activeSession, setActiveSession] = useState<ActiveSession | null>(null);
  const [toast, setToast] = useState<ToastProps | null>(null);

  const showToast = useCallback((message: string, type: 'info' | 'success' | 'warning' = 'info') => {
    setToast({ message, type });
    setTimeout(() => {
      setToast(current => (current?.message === message ? null : current));
    }, 3500);
  }, []);

  /** Grows with every connection started or closed: a slow one that answers afterwards
   *  must not replace the session opened meanwhile. */
  const attemptRef = useRef(0);

  const handleStartConnect = async (
    host: string,
    port: number,
    password: string,
    credential?: SavedCredential,
    record?: { host: string; port: number },
    filesOnly = false,
    /** The address was already tried and did not answer. */
    addressFailed = false,
    /** See `ActiveSession.expectedIdentity`. */
    expectedIdentity?: string,
  ) => {
    // On phones the keyboard is still up after typing the password: closed before the
    // remote screen opens, so the page is not resized under it while it starts
    (document.activeElement as HTMLElement | null)?.blur?.();
    const attempt = ++attemptRef.current;
    let socketUrl: string | undefined;
    if (port === INTERNET_PORT) {
      try {
        socketUrl = await internetSocketUrl(host);
        if (attempt !== attemptRef.current) return;
      } catch {
        if (attempt !== attemptRef.current) return;
        if (record && addressFailed) {
          setActiveSession(null);
          showToast(`Impossibile connettersi a ${record.host}. Verifica l'indirizzo e che NovaDesk sia aperto.`, 'warning');
          return;
        }
        // A saved LAN PC that was being reached through its Internet ID: try its address
        if (record && record.port !== INTERNET_PORT) {
          setActiveSession({ host: record.host, port: record.port, password, credential, filesOnly, lanOnly: true });
          return;
        }
        showToast('La connessione via Internet non è disponibile su questo dispositivo', 'warning');
        return;
      }
    }
    setActiveSession({ host, port, password, credential, socketUrl, record, filesOnly, expectedIdentity });
  };

  /** PC whose saved password no longer works: asked again on the dashboard. */
  const [askPassword, setAskPassword] = useState<{ host: string; port: number; filesOnly: boolean } | null>(null);
  const handleDisconnect = useCallback(() => {
    attemptRef.current++;
    setActiveSession(null);
  }, []);

  // Closing the window keeps the app in the tray (desktop.rs): the remote session ends
  // with it, so the other PC is not left connected to a window nobody sees
  useEffect(() => {
    if (!DESKTOP_APP) return;
    const unlisten = listen('hidden-to-tray', handleDisconnect);
    return () => void unlisten.then(f => f());
  }, [handleDisconnect]);

  return (
    <>
      {!activeSession && (
        <Dashboard
          onConnect={(...args) => {
            setAskPassword(null);
            void handleStartConnect(...args);
          }}
          onToast={showToast}
          askPassword={askPassword}
        />
      )}

      {/* When connected, display high-performance RemoteViewer */}
      {activeSession && (
        <RemoteViewer
          host={activeSession.host}
          port={activeSession.port}
          socketUrl={activeSession.socketUrl}
          password={activeSession.password}
          credential={activeSession.credential}
          onCredential={c => {
            const r = activeSession.record ?? activeSession;
            rememberCredential(r.host, r.port, c);
          }}
          onStaleCredential={() => {
            const { record, host, port, filesOnly } = activeSession;
            setAskPassword({ host: (record ?? { host }).host, port: (record ?? { port }).port, filesOnly: !!filesOnly });
          }}
          onInternetId={(id, identityKey, verified) => {
            // Only a LAN connection tells which ID to use from outside
            if (activeSession.port !== INTERNET_PORT && rememberInternetId(activeSession.host, activeSession.port, id, identityKey, verified)) {
              showToast('ID Internet di questo PC salvato: fuori dalla rete locale NovaDesk si collegherà da solo via Internet', 'info');
            }
          }}
          expectedIdentity={activeSession.expectedIdentity}
          onDeviceId={(id, identityKey, verified) => {
            const { record, expectedIdentity, host, port } = activeSession;
            // The saved PC proved it is the one at its new address: the card moves there
            if (record && expectedIdentity && identityKey === expectedIdentity && port !== INTERNET_PORT) {
              if (moveDevice(`${record.host}:${record.port}`, host, port, identityKey)) {
                rememberDeviceId(host, port, id, identityKey);
                showToast(`Il PC ha un nuovo indirizzo nella rete (${host}): rubrica aggiornata`, 'info');
                return;
              }
            }
            // Kept with the saved PC: found again on the LAN when its IP changes
            const r = record ?? activeSession;
            rememberDeviceId(r.host, r.port, id, identityKey, verified);
          }}
          onUnreachable={() => {
            // A saved PC that does not answer at its address: through its Internet ID, if
            // it announced one
            const { host, port, password, credential, filesOnly, lanOnly } = activeSession;
            const internetId = IN_TAURI && !lanOnly && port !== INTERNET_PORT
              ? loadDevices().find(d => d.id === `${host}:${port}`)?.internetId
              : undefined;
            if (!internetId) return false;
            showToast('Non risponde nella rete locale: collegamento via Internet', 'info');
            void handleStartConnect(internetId, INTERNET_PORT, password ?? '', credential, { host, port }, filesOnly, true);
            return true;
          }}
          onDisconnect={handleDisconnect}
          onToast={showToast}
          filesOnly={activeSession.filesOnly}
        />
      )}

      {/* Someone with the temporary password wants to control this PC */}
      {DESKTOP_APP && <AccessRequestDialog onToast={showToast} />}

      {/* Toast notifications */}
      {toast && <Toast message={toast.message} type={toast.type} />}
    </>
  );
}

export default App;
