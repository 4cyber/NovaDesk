import type { FC } from 'react';
import { Settings as SettingsIcon } from 'lucide-react';
import { BETA } from '../channel';

interface HeaderProps {
  /** Omitted on devices that cannot be controlled (mobile app). */
  hostActive?: boolean;
  /** Viewers controlling this PC right now. */
  controlledBy?: number;
  /** Shown only inside the desktop app, where settings exist. */
  onOpenSettings?: () => void;
}

export const Header: FC<HeaderProps> = ({ hostActive, controlledBy = 0, onOpenSettings }) => (
  <header className="topbar">
    <div className="brand">
      <img className="brand-logo" src="/logo.png" alt="" width={30} height={30} />
      <span>{BETA ? 'NovaDesk Beta' : 'NovaDesk'}</span>
    </div>

    <div className="topbar-actions">
      {hostActive !== undefined && (
        <div className="status-pill">
          <span className={`status-dot${hostActive ? ' on' : ''}`} />
          <span>
            {!hostActive ? 'Host non attivo'
              : controlledBy > 0 ? (controlledBy > 1 ? `Controllato da remoto (${controlledBy})` : 'Controllato da remoto')
              : 'Pronto a ricevere connessioni'}
          </span>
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
