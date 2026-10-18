import type { FC } from 'react';
import { Monitor } from 'lucide-react';

interface HeaderProps {
  statusText?: string;
  isConnected?: boolean;
}

export const Header: FC<HeaderProps> = ({ 
  statusText = 'Pronto', 
  isConnected = false 
}) => {
  return (
    <header>
      <div className="logo-box">
        <div className="logo-icon">
          <Monitor size={20} />
        </div>
        <div>
          <span className="logo-title">NovaDesk</span>
          <span className="logo-badge">Ultra</span>
        </div>
      </div>

      <div className="header-status">
        <div 
          className="status-dot" 
          style={{ background: isConnected ? '#06b6d4' : '#10b981' }} 
        />
        <span>{statusText}</span>
      </div>
    </header>
  );
};
