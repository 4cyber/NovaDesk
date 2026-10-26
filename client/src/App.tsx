import { useCallback, useState } from 'react';
import './App.css';
import { Dashboard } from './components/Dashboard';
import { RemoteViewer } from './components/RemoteViewer';
import { Toast, ToastProps } from './components/Toast';
import type { SavedCredential } from './secure/channel';
import { rememberCredential } from './devices';

interface ActiveSession {
  host: string;
  port: number;
  password?: string;
  credential?: SavedCredential;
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

  const handleStartConnect = (host: string, port: number, password: string, credential?: SavedCredential) => {
    setActiveSession({ host, port, password, credential });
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
          password={activeSession.password}
          credential={activeSession.credential}
          onCredential={c => rememberCredential(activeSession.host, activeSession.port, c)}
          onDisconnect={handleDisconnect}
          onToast={showToast}
        />
      )}

      {/* Toast notifications */}
      {toast && <Toast message={toast.message} type={toast.type} />}
    </>
  );
}

export default App;
