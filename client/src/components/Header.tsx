import type { FC } from 'react';
import { MonitorSmartphone, Settings as SettingsIcon } from 'lucide-react';

interface HeaderProps {
  hostActive: boolean;
  /** Shown only inside the desktop app, where settings exist. */
  onOpenSettings?: () => void;
}

export const Header: FC<HeaderProps> = ({ hostActive, onOpenSettings }) => (
  <header className="topbar">
    <div className="brand">
      <div className="brand-mark">
        <MonitorSmartphone size={16} />
      </div>
      <span>NovaDesk</span>
    </div>

    <div className="topbar-actions">
      <div className="status-pill">
        <span className={`status-dot${hostActive ? ' on' : ''}`} />
        <span>{hostActive ? 'Pronto a ricevere connessioni' : 'Host non attivo'}</span>
      </div>
      {onOpenSettings && (
        <button className="icon-btn" title="Impostazioni" aria-label="Impostazioni" onClick={onOpenSettings}>
          <SettingsIcon size={18} />
        </button>
      )}
    </div>
  </header>
);
