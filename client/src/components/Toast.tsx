import type { FC } from 'react';
import { Info, CheckCircle, AlertTriangle } from 'lucide-react';

export interface ToastProps {
  message: string;
  type?: 'info' | 'success' | 'warning';
}

export const Toast: FC<ToastProps> = ({ message, type = 'info' }) => {
  return (
    <div className="toast-container">
      {type === 'success' && <CheckCircle size={16} color="#10b981" />}
      {type === 'warning' && <AlertTriangle size={16} color="#f43f5e" />}
      {type === 'info' && <Info size={16} color="#06b6d4" />}
      <span>{message}</span>
    </div>
  );
};
