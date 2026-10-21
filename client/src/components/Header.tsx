import type { FC } from 'react';
import { Settings as SettingsIcon } from 'lucide-react';

interface HeaderProps {
  /** Omitted on devices that cannot be controlled (mobile app). */
  hostActive?: boolean;
  /** Shown only inside the desktop app, where settings exist. */
  onOpenSettings?: () => void;
}

export const Header: FC<HeaderProps> = ({ hostActive, onOpenSettings }) => (
  <header className="topbar">
    <div className="brand">
      <img className="brand-logo" src="/logo.png" alt="" width={30} height={30} />
      <span>NovaDesk</span>
    </div>

    <div className="topbar-actions">
      {hostActive !== undefined && (
        <div className="status-pill">
          <span className={`status-dot${hostActive ? ' on' : ''}`} />
          <span>{hostActive ? 'Pronto a ricevere connessioni' : 'Host non attivo'}</span>
        </div>
      )}
      {onOpenSettings && (
        <button className="icon-btn" title="Impostazioni" aria-label="Impostazioni" onClick={onOpenSettings}>
          <SettingsIcon size={18} />
        </button>
      )}
    </div>
  </header>
);
