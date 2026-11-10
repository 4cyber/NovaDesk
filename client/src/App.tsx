import { useCallback, useState } from 'react';
import './App.css';
import { Dashboard } from './components/Dashboard';
import { RemoteViewer } from './components/RemoteViewer';
import { Toast, ToastProps } from './components/Toast';
import { AccessRequestDialog } from './components/AccessRequestDialog';
import type { SavedCredential } from './secure/channel';
import { rememberCredential, rememberInternetId } from './devices';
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

  const handleStartConnect = async (
    host: string,
    port: number,
    password: string,
    credential?: SavedCredential,
    record?: { host: string; port: number },
    filesOnly = false,
  ) => {
    let socketUrl: string | undefined;
    if (port === INTERNET_PORT) {
      try {
        socketUrl = await internetSocketUrl(host);
      } catch {
        // A saved LAN PC that was being reached through its Internet ID: try its address
        if (record && record.port !== INTERNET_PORT) {
          setActiveSession({ host: record.host, port: record.port, password, credential, filesOnly });
          return;
        }
        showToast('La connessione via Internet non è disponibile su questo dispositivo', 'warning');
        return;
      }
    }
    setActiveSession({ host, port, password, credential, socketUrl, record, filesOnly });
  };

  const handleDisconnect = useCallback(() => {
    setActiveSession(null);
  }, []);

  return (
    <>
      {!activeSession && (
        <Dashboard onConnect={handleStartConnect} onToast={showToast} />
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
          onInternetId={id => {
            // Only a LAN connection tells which ID to use from outside
            if (activeSession.port !== INTERNET_PORT && rememberInternetId(activeSession.host, activeSession.port, id)) {
              showToast('ID Internet di questo PC salvato: fuori dalla rete locale NovaDesk si collegherà da solo via Internet', 'info');
            }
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
