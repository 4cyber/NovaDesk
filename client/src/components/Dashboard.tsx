import { useState, useEffect } from 'react';
import type { FC, FormEvent, MouseEvent } from 'react';
import { invoke } from '@tauri-apps/api/core';
import { 
  Laptop, Shield, Copy, ArrowRight, 
  Trash2, Wifi, RefreshCw
} from 'lucide-react';
import { SavedDevice, LocalHostConfig } from '../types';

interface DashboardProps {
  onConnect: (host: string, port: number, password?: string) => void;
  onToast: (msg: string, type?: 'info' | 'success' | 'warning') => void;
}

export const Dashboard: FC<DashboardProps> = ({ onConnect, onToast }) => {
  // Remote connection form
  const [targetHost, setTargetHost] = useState('');
  const [targetPassword, setTargetPassword] = useState('');

  // Local host configuration
  const [localConfig, setLocalConfig] = useState<LocalHostConfig>({
    device_id: '--- --- ---',
    password: '------',
    host_ip: '127.0.0.1',
    port: 7860,
    allow_mouse_keyboard: true,
    allow_clipboard: true,
    allow_file_transfer: true,
  });
  const [isServerRunning, setIsServerRunning] = useState(false);

  // Address book / recent devices
  const [recentDevices, setRecentDevices] = useState<SavedDevice[]>(() => {
    try {
      const saved = localStorage.getItem('novadesk_devices');
      return saved ? JSON.parse(saved) : [];
    } catch {
      return [];
    }
  });

  // Check if local host server is running (via Tauri invoke or HTTP)
  const fetchLocalServerConfig = async () => {
    try {
      const cfg = await invoke<LocalHostConfig>('get_host_config');
      if (cfg && cfg.device_id) {
        setLocalConfig(cfg);
        setIsServerRunning(true);
        return;
      }
    } catch {
      // Fallback to HTTP API
    }

    try {
      const res = await fetch('http://127.0.0.1:7860/api/config');
      if (res.ok) {
        const data = await res.json();
        setLocalConfig(data);
        setIsServerRunning(true);
      } else {
        setIsServerRunning(false);
      }
    } catch {
      setIsServerRunning(false);
    }
  };

  const handleRegenPassword = async () => {
    try {
      const newPass = await invoke<string>('regenerate_password');
      setLocalConfig(c => ({ ...c, password: newPass }));
      onToast("Nuova password generata!", 'success');
      return;
    } catch {}

    try {
      const res = await fetch('http://127.0.0.1:7860/api/regenerate_password', { method: 'POST' });
      if (res.ok) {
        const data = await res.json();
        setLocalConfig(c => ({ ...c, password: data.password }));
        onToast("Nuova password generata!", 'success');
      }
    } catch {}
  };

  useEffect(() => {
    fetchLocalServerConfig();
    const timer = setInterval(fetchLocalServerConfig, 5000);
    return () => clearInterval(timer);
  }, []);

  // Save address book to localStorage
  const saveDevice = (host: string, port: number, name?: string) => {
    const updated = [...recentDevices];
    const existingIndex = updated.findIndex(d => d.host === host && d.port === port);
    const newDevice: SavedDevice = {
      id: `${host}:${port}`,
      name: name || `PC ${host}`,
      host,
      port,
      lastConnected: Date.now()
    };

    if (existingIndex >= 0) {
      updated[existingIndex] = { ...updated[existingIndex], lastConnected: Date.now() };
    } else {
      updated.unshift(newDevice);
    }

    setRecentDevices(updated);
    try {
      localStorage.setItem('novadesk_devices', JSON.stringify(updated.slice(0, 10)));
    } catch {}
  };

  const removeDevice = (id: string, e: MouseEvent) => {
    e.stopPropagation();
    const updated = recentDevices.filter(d => d.id !== id);
    setRecentDevices(updated);
    try {
      localStorage.setItem('novadesk_devices', JSON.stringify(updated));
    } catch {}
    onToast("Dispositivo rimosso dalla rubrica", 'info');
  };

  // Handle Connect
  const handleSubmitConnect = (e: FormEvent) => {
    e.preventDefault();
    let raw = targetHost.trim();
    if (!raw) {
      onToast("Inserisci un IP valido (es. 192.168.1.50)", 'warning');
      return;
    }

    // Check if user entered an ID like 123-456-789
    const idPattern = /^\d{3}[-\s]?\d{3}[-\s]?\d{3}$/;
    if (idPattern.test(raw)) {
      onToast("Per il controllo diretto usa l'indirizzo IP locale (es. 192.168.1.X:7860). La connessione via ID è prevista tramite relay.", 'warning');
      return;
    }

    // Strip http://, ws://, trailing slashes
    let cleaned = raw
      .replace(/^(http|https|ws|wss):\/\//i, '')
      .replace(/\/.*$/, '');

    let host = cleaned;
    let port = 7860;

    if (cleaned.includes(':')) {
      const parts = cleaned.split(':');
      host = parts[0];
      port = parseInt(parts[1], 10) || 7860;
    }

    saveDevice(host, port);
    onConnect(host, port, targetPassword);
  };

  const copyToClipboard = (text: string, label: string) => {
    navigator.clipboard.writeText(text);
    onToast(`${label} copiato negli appunti!`, 'success');
  };

  return (
    <main className="main-dashboard">
      <div className="grid-cards">
        {/* Left Card: This Device (Host) */}
        <div className="glass-card">
          <div className="card-header">
            <div className="card-title-group">
              <div className="card-icon cyan">
                <Laptop size={20} />
              </div>
              <div>
                <h2 className="card-title">Questo Host</h2>
                <p className="card-subtitle">
                  {isServerRunning ? "Server NovaDesk attivo su questo PC" : "Server locale in attesa o spento"}
                </p>
              </div>
            </div>
            {isServerRunning ? (
              <span className="logo-badge" style={{ margin: 0 }}>ATTIVO</span>
            ) : (
              <span style={{ fontSize: '0.75rem', color: 'var(--text-muted)' }}>STANDBY</span>
            )}
          </div>

          <div className="id-display-box">
            <div>
              <div className="id-label">ID NovaDesk</div>
              <div className="id-number">{localConfig.device_id}</div>
            </div>
            <button 
              className="btn-copy" 
              onClick={() => copyToClipboard(localConfig.device_id, "ID")}
            >
              <Copy size={14} />
              <span>Copia</span>
            </button>
          </div>

          <div className="password-box">
            <div>
              <div className="id-label">Password Sessione</div>
              <div className="password-value">{localConfig.password}</div>
            </div>
            <div style={{ display: 'flex', gap: '6px' }}>
              <button 
                className="btn-copy" 
                title="Genera nuova password"
                onClick={handleRegenPassword}
              >
                <RefreshCw size={14} />
              </button>
              <button 
                className="btn-copy" 
                title="Copia password"
                onClick={() => copyToClipboard(localConfig.password || '', "Password")}
              >
                <Copy size={14} />
              </button>
            </div>
          </div>

          <div style={{ display: 'flex', alignItems: 'center', gap: '8px', fontSize: '0.82rem', color: 'var(--text-muted)' }}>
            <Wifi size={14} />
            <span>IP Locale: <strong style={{ color: '#fff' }}>{localConfig.host_ip}:{localConfig.port || 7860}</strong></span>
          </div>
        </div>

        {/* Right Card: Connect to Remote */}
        <div className="glass-card">
          <div className="card-header">
            <div className="card-title-group">
              <div className="card-icon violet">
                <Shield size={20} />
              </div>
              <div>
                <h2 className="card-title">Controllo Remoto</h2>
                <p className="card-subtitle">Accedi a un altro computer o server</p>
              </div>
            </div>
          </div>

          <form onSubmit={handleSubmitConnect} style={{ display: 'flex', flexDirection: 'column', gap: '1.1rem' }}>
            <div className="input-group">
              <label className="input-label">Indirizzo IP o ID Host Remoto</label>
              <input
                type="text"
                className="input-field"
                placeholder="es. 192.168.1.50 oppure ID"
                value={targetHost}
                onChange={(e) => setTargetHost(e.target.value)}
              />
            </div>

            <div className="input-group">
              <label className="input-label">Password di Accesso</label>
              <input
                type="password"
                className="input-field"
                placeholder="Inserisci password del computer remoto"
                value={targetPassword}
                onChange={(e) => setTargetPassword(e.target.value)}
              />
            </div>

            <button type="submit" className="btn-primary" style={{ marginTop: '0.5rem' }}>
              <span>CONNETTI ORA</span>
              <ArrowRight size={18} />
            </button>
          </form>
        </div>
      </div>

      {/* Address Book / Recent Devices */}
      <div className="glass-card recent-devices-card">
        <div className="card-header">
          <div className="card-title-group">
            <h3 style={{ fontSize: '1.05rem', fontWeight: 700 }}>Dispositivi Recenti</h3>
            <span style={{ fontSize: '0.8rem', color: 'var(--text-muted)' }}>({recentDevices.length})</span>
          </div>
        </div>

        {recentDevices.length === 0 ? (
          <div style={{ padding: '1.5rem', textAlign: 'center', color: 'var(--text-muted)', fontSize: '0.85rem' }}>
            Nessun dispositivo recente. Connettiti a un PC per salvarlo qui automaticamente.
          </div>
        ) : (
          <div className="recent-devices-list">
            {recentDevices.map(device => (
              <div 
                key={device.id} 
                className="device-item"
                onClick={() => {
                  setTargetHost(`${device.host}:${device.port}`);
                  onToast(`Selezionato ${device.name}`, 'info');
                }}
                style={{ cursor: 'pointer' }}
              >
                <div className="device-info">
                  <div className="device-name">{device.name}</div>
                  <div className="device-host">{device.host}:{device.port}</div>
                </div>

                <div className="device-actions">
                  <button 
                    className="btn-icon" 
                    title="Rimuovi"
                    onClick={(e) => removeDevice(device.id, e)}
                  >
                    <Trash2 size={14} color="#f43f5e" />
                  </button>
                  <button 
                    className="btn-copy" 
                    style={{ padding: '5px 10px' }}
                    onClick={(e) => {
                      e.stopPropagation();
                      onConnect(device.host, device.port, targetPassword);
                    }}
                  >
                    Connetti
                  </button>
                </div>
              </div>
            ))}
          </div>
        )}
      </div>
    </main>
  );
};
