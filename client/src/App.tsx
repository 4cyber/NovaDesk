import { useState } from 'react';
import './App.css';
import { Header } from './components/Header';
import { Dashboard } from './components/Dashboard';
import { RemoteViewer } from './components/RemoteViewer';
import { Toast, ToastProps } from './components/Toast';

interface ActiveSession {
  host: string;
  port: number;
  password?: string;
}

export function App() {
  const [activeSession, setActiveSession] = useState<ActiveSession | null>(null);
  const [toast, setToast] = useState<ToastProps | null>(null);

  const showToast = (message: string, type: 'info' | 'success' | 'warning' = 'info') => {
    setToast({ message, type });
    setTimeout(() => {
      setToast(current => (current?.message === message ? null : current));
    }, 3500);
  };

  const handleStartConnect = (host: string, port: number, password?: string) => {
    setActiveSession({ host, port, password });
  };

  const handleDisconnect = () => {
    setActiveSession(null);
    showToast("Disconnesso", 'info');
  };

  return (
    <div id="app-container">
      <div className="ambient-glow" />

      {/* When no remote session is active, show standard header & dashboard */}
      {!activeSession && (
        <>
          <Header statusText="Pronto" isConnected={false} />
          <Dashboard onConnect={handleStartConnect} onToast={showToast} />
        </>
      )}

      {/* When connected, display high-performance RemoteViewer */}
      {activeSession && (
        <RemoteViewer
          host={activeSession.host}
          port={activeSession.port}
          password={activeSession.password}
          onDisconnect={handleDisconnect}
          onToast={showToast}
        />
      )}

      {/* Toast notifications */}
      {toast && <Toast message={toast.message} type={toast.type} />}
    </div>
  );
}

export default App;
