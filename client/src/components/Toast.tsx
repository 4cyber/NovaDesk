import type { FC } from 'react';
import { Info, CircleCheck, TriangleAlert } from 'lucide-react';

export interface ToastProps {
  message: string;
  type?: 'info' | 'success' | 'warning';
}

export const Toast: FC<ToastProps> = ({ message, type = 'info' }) => (
  <div className={`toast ${type}`} role="status">
    {type === 'success' && <CircleCheck size={16} />}
    {type === 'warning' && <TriangleAlert size={16} />}
    {type === 'info' && <Info size={16} />}
    <span>{message}</span>
  </div>
);
