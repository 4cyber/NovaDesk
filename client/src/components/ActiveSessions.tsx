import { useEffect, useState } from 'react';
import type { FC } from 'react';
import { MonitorDot } from 'lucide-react';
import { AccessEntry, credentialLabel, disconnectSession, formatDuration, getAccessLog } from '../accessLog';

const POLL_MS = 2000;

/** Who is controlling this PC right now, with a way to cut them off. */
interface ActiveSessionsProps {
  onToast: (msg: string, type?: 'info' | 'success' | 'warning') => void;
  /** Number of sessions in progress, whenever it changes. */
  onCount?: (count: number) => void;
}

export const ActiveSessions: FC<ActiveSessionsProps> = ({ onToast, onCount }) => {
  const [sessions, setSessions] = useState<AccessEntry[]>([]);
  const [now, setNow] = useState(() => Date.now() / 1000);

  useEffect(() => {
    let alive = true;
    const poll = () => {
      getAccessLog()
        .then(entries => {
          if (!alive) return;
          setSessions(entries.filter(e => e.active));
          setNow(Date.now() / 1000);
        })
        .catch(() => {});
    };
    poll();
    const timer = setInterval(poll, POLL_MS);
    return () => {
      alive = false;
      clearInterval(timer);
    };
  }, []);

  useEffect(() => {
    onCount?.(sessions.length);
  }, [sessions.length, onCount]);

  if (sessions.length === 0) return null;

  const disconnect = async (s: AccessEntry) => {
    try {
      await disconnectSession(s.id);
      setSessions(list => list.filter(x => x.id !== s.id));
      onToast(`Sessione di ${s.ip} chiusa`, 'info');
    } catch (e) {
      onToast(String(e), 'warning');
    }
  };

  return (
    <>
      {sessions.map(s => (
        <div key={s.id} className="update-banner session-banner" role="status">
          <MonitorDot size={18} />
          <div className="update-text">
            <strong>{s.files_only ? `${s.ip} sta usando i file di questo PC` : `${s.ip} sta controllando questo PC`}</strong>
            <span>Da {formatDuration(now - s.time)}, con {credentialLabel(s.credential)}.</span>
          </div>
          <button className="btn btn-danger btn-sm" onClick={() => disconnect(s)}>Disconnetti</button>
        </div>
      ))}
    </>
  );
};
