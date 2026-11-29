import { useCallback, useState } from 'react';
import type { FormEvent } from 'react';
import { ArrowRight, LockKeyhole } from 'lucide-react';
import { RemoteViewer } from './components/RemoteViewer';
import { Toast, ToastProps } from './components/Toast';
import type { SavedCredential } from './secure/channel';
import { loadDevices, rememberCredential, storeDevices } from './devices';

/**
 * Browser client, served by the host itself (http://<pc>:7860): it controls
 * that PC, so the only thing to ask is its password. Phones and tablets use it
 * without installing anything.
 */
const HOST = window.location.hostname;
const PORT = Number(window.location.port) || 80;
const DEVICE_ID = `${HOST}:${PORT}`;

interface Session {
  password: string;
  credential?: SavedCredential;
}

/** The fixed password is remembered only on a secure origin. Over plain http the
 *  origin is just an address (http://192.168.1.20:7860): on another network the same
 *  address can be another computer, whose page would read what this one saved, and
 *  with it log into this PC without the password. */
const KEEP_CREDENTIAL = window.isSecureContext;
if (!KEEP_CREDENTIAL && loadDevices().some(d => d.id === DEVICE_ID && d.credential)) {
  // Saved by an older version
  rememberCredential(HOST, PORT, null);
}

const savedCredential = () => (KEEP_CREDENTIAL ? loadDevices().find(d => d.id === DEVICE_ID)?.credential : undefined);

export function WebApp() {
  const [password, setPassword] = useState('');
  const [credential, setCredential] = useState(savedCredential);
  const [session, setSession] = useState<Session | null>(null);
  const [toast, setToast] = useState<ToastProps | null>(null);

  const showToast = useCallback((message: string, type: ToastProps['type'] = 'info') => {
    setToast({ message, type });
    setTimeout(() => setToast(current => (current?.message === message ? null : current)), 3500);
  }, []);

  const connect = (e: FormEvent) => {
    e.preventDefault();
    if (!password && !credential) {
      showToast('Inserisci la password mostrata su NovaDesk nel PC', 'info');
      return;
    }
    // Kept in the recents list, which is where a remembered fixed password lives
    const others = loadDevices().filter(d => d.id !== DEVICE_ID);
    storeDevices([{ id: DEVICE_ID, name: HOST, host: HOST, port: PORT, lastConnected: Date.now(), credential }, ...others]);
    setSession({ password, credential });
  };

  const onCredential = useCallback((c: SavedCredential | null) => {
    if (!KEEP_CREDENTIAL) return;
    rememberCredential(HOST, PORT, c);
    setCredential(c ?? undefined);
  }, []);

  const forget = () => {
    onCredential(null);
    showToast('Password dimenticata su questo dispositivo', 'info');
  };

  const disconnect = useCallback(() => {
    setSession(null);
    setPassword('');
  }, []);

  return (
    <>
      {session ? (
        <RemoteViewer
          host={HOST}
          port={PORT}
          password={session.password}
          credential={session.credential}
          onCredential={onCredential}
          onDisconnect={disconnect}
          onToast={showToast}
        />
      ) : (
        <main className="web-shell">
          <div className="web-card">
            <div className="brand">
              <img className="brand-logo" src="/logo.png" alt="" width={30} height={30} />
              <span>NovaDesk</span>
            </div>

            <div>
              <h1 className="page-title">Collegati a questo PC</h1>
              <p className="page-subtitle">
                Inserisci la password mostrata su NovaDesk in <span className="mono">{HOST}</span>.
              </p>
            </div>

            <form className="web-form" onSubmit={connect}>
              <div className="input-group">
                <label htmlFor="web-password">Password</label>
                <input
                  id="web-password"
                  type="password"
                  className="input"
                  autoComplete="current-password"
                  placeholder={credential ? 'Password fissa salvata' : 'Password del PC'}
                  value={password}
                  onChange={e => setPassword(e.target.value)}
                />
              </div>
              <button type="submit" className="btn btn-primary">
                <span>Connetti</span>
                <ArrowRight size={16} />
              </button>
            </form>

            {credential && (
              <p className="web-saved">
                <LockKeyhole size={13} />
                <span>Password fissa salvata: puoi collegarti senza scriverla.</span>
                <button type="button" className="web-link" onClick={forget}>Dimentica</button>
              </p>
            )}

            <p className="connect-note">
              La password temporanea cambia a ogni avvio di NovaDesk; quella fissa, se impostata, resta valida.
            </p>
          </div>
        </main>
      )}

      {toast && <Toast message={toast.message} type={toast.type} />}
    </>
  );
}
