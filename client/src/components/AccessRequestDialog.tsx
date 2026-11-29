import { useEffect, useState } from 'react';
import type { FC } from 'react';
import { invoke } from '@tauri-apps/api/core';
import { listen } from '@tauri-apps/api/event';
import { ShieldQuestionMark } from 'lucide-react';

/** A viewer with the temporary password, waiting (src-tauri/src/approval.rs). */
interface AccessRequest {
  id: number;
  peer: string;
  /** Unix time in seconds. */
  time: number;
  /** Seconds to answer. */
  timeout: number;
  /** Verification code of a request without password; null: the viewer has the password. */
  code: string | null;
}

const POLL_MS = 2000;
const ACCEPT_DELAY_S = 2;

/** "Accetta / Rifiuta" for whoever sits at this PC (desktop app only). */
export const AccessRequestDialog: FC<{ onToast: (msg: string, type?: 'info' | 'success' | 'warning') => void }> = ({ onToast }) => {
  const [request, setRequest] = useState<AccessRequest | null>(null);
  const [now, setNow] = useState(() => Date.now() / 1000);
  const [openedId, setOpenedId] = useState<number | null>(null);
  const [waitLeft, setWaitLeft] = useState(ACCEPT_DELAY_S);

  useEffect(() => {
    let alive = true;
    // The event shows it at once; polling catches one sent before the page was ready
    const unlisten = listen<AccessRequest>('access-request', e => setRequest(e.payload));
    const poll = () => {
      invoke<AccessRequest[]>('get_access_requests')
        .then(list => {
          if (alive) setRequest(current => list.find(r => r.id === current?.id) ?? list[0] ?? null);
        })
        .catch(() => {});
    };
    poll();
    const timer = setInterval(poll, POLL_MS);
    return () => {
      alive = false;
      clearInterval(timer);
      void unlisten.then(f => f());
    };
  }, []);

  useEffect(() => {
    if (!request) return;
    setOpenedId(request.id);
    setWaitLeft(ACCEPT_DELAY_S);
    setNow(Date.now() / 1000);
    const openedAt = Date.now();
    const tick = setInterval(() => {
      const elapsed = (Date.now() - openedAt) / 1000;
      setWaitLeft(Math.max(0, Math.ceil(ACCEPT_DELAY_S - elapsed)));
      setNow(Date.now() / 1000);
    }, 250);
    return () => clearInterval(tick);
  }, [request?.id]);

  if (!request) return null;
  const left = Math.max(0, Math.ceil(request.time + request.timeout - now));
  const acceptWait = openedId === request.id ? waitLeft : ACCEPT_DELAY_S;

  const answer = async (accept: boolean) => {
    const current = request;
    setRequest(null);
    try {
      const ok = await invoke<boolean>('answer_access_request', { id: current.id, accept });
      if (!ok) onToast('La richiesta non è più valida (tempo scaduto o collegamento annullato)', 'info');
      else if (accept) onToast(`${current.peer} ora controlla questo PC`, 'info');
    } catch (e) {
      onToast(String(e), 'warning');
    }
  };

  return (
    <div className="modal-backdrop access-request-backdrop">
      <div key={request.id} className="modal access-request" role="alertdialog" aria-modal="true" aria-labelledby="access-request-title">
        <div className="access-request-icon">
          <ShieldQuestionMark size={28} />
        </div>
        <h2 id="access-request-title">Richiesta di accesso</h2>
        <p>
          <strong className="mono">{request.peer}</strong>
          {request.code ? ' chiede di controllare questo PC, senza password.' : ' vuole controllare questo PC.'}
        </p>
        {request.code && (
          <div className="access-request-code">
            <span>Codice di verifica</span>
            <strong className="mono">{request.code}</strong>
            <small>Deve essere uguale a quello sullo schermo di chi si collega.</small>
          </div>
        )}
        <p className="form-hint">Accetta solo se sai chi è. Senza risposta, tra {left} s la richiesta viene rifiutata.</p>
        <div className="form-actions">
          <button className="btn btn-danger" autoFocus onClick={() => answer(false)}>Rifiuta</button>
          <button className="btn btn-primary" disabled={acceptWait > 0} onClick={() => answer(true)}>
            {acceptWait > 0 ? `Accetta (${acceptWait} s)` : 'Accetta'}
          </button>
        </div>
      </div>
    </div>
  );
};
